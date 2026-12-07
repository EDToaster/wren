//! Thread-mode owner of the pure state machines. No ticker: each turn waits
//! for input, a transport change, an RPC, or the earliest outstanding deadline.
use crate::{
    board::corne::enter_bootloader,
    bus::{self, *},
    storage::SharedStore,
};
use embassy_futures::select::{Either3, Either4, select3, select4};
use embassy_time::{Instant, Timer};
use wren_core::{
    ActiveTransport, CorneMatrixMap as Map, DynamicConfig, EngineOutputs, HidReport, KeymapEngine,
    PowerCommand, PowerCommands, PowerManager, RpcRuntimeState, RpcSideEffect, ScanMode, SplitHalf,
    SystemEvent,
};
use wren_protocol::{
    MAX_BT_PROFILES, PowerPolicy, RpcResponse, SplitCentralCommand as Command,
    SplitPeripheralEvent as Remote,
};

fn now() -> u64 {
    Instant::now().as_millis()
}
async fn deadline(ms: Option<u64>) {
    if let Some(ms) = ms {
        // Absolute Instant::from_millis rounds down to the preceding RTC
        // tick. Round up to avoid re-waking with now_ms still < deadline_ms.
        Timer::at(Instant::from_ticks(
            embassy_time::Duration::from_millis(ms).as_ticks(),
        ))
        .await;
    } else {
        core::future::pending().await
    }
}

fn send_report(route: ActiveTransport, report: HidReport) {
    let queue = match route {
        ActiveTransport::Usb => &USB_HID,
        ActiveTransport::Ble => &BLE_HID,
        ActiveTransport::None => return,
    };
    if queue.try_send(report).is_err() {
        // A suspended host can stop consuming without a disconnect. Never
        // deadlock the power/RPC loop behind it or leave a stale key held.
        queue.clear();
        let _ = queue.try_send(report);
    }
}
fn command(slot: usize, cmd: Command) {
    let q = &SPLIT_CMD[slot];
    if q.try_send(cmd).is_err() && cmd == Command::EnterSleep {
        q.clear();
        let _ = q.try_send(cmd);
    }
}
fn send_host_cmd(cmd: HostCmd) {
    if HOST_CMD.try_send(cmd).is_err() {
        HOST_CMD.clear();
        let _ = HOST_CMD.try_send(cmd);
    }
}
fn sync_peer(slot: usize, policy: &PowerPolicy) {
    // Replace stale policy hints atomically; this is the only sender.
    SPLIT_CMD[slot].clear();
    command(
        slot,
        Command::SetDebounce {
            press_ms: policy.debounce_press_ms,
            release_ms: policy.debounce_release_ms,
        },
    );
    command(
        slot,
        Command::SetBatteryInterval(policy.battery_report_interval_s),
    );
    command(slot, Command::SetTxPower(policy.split_tx_power_dbm));
}
fn timing(p: &PowerPolicy) {
    DEBOUNCE
        .sender()
        .send((p.debounce_press_ms, p.debounce_release_ms));
}
fn apply(commands: PowerCommands, links: [bool; 2]) -> bool {
    for cmd in commands {
        match cmd {
            PowerCommand::SetSplitSubrate(n) => SUBRATE.sender().send(n),
            PowerCommand::SetSplitTxPower(dbm) => SPLIT_TX.sender().send(dbm),
            PowerCommand::SetHostTxPower(dbm) => HOST_TX.sender().send(dbm),
            PowerCommand::SetScanDuty(mode) => {
                if !cfg!(feature = "dongle") {
                    SCAN.sender().send(mode)
                }
            }
            PowerCommand::SetAdvDuty(mode) => ADV.sender().send(mode),
            PowerCommand::SendSplitSleep => {
                for (slot, up) in links.iter().enumerate() {
                    if *up {
                        command(slot, Command::EnterSleep)
                    }
                }
            }
            PowerCommand::SampleBattery => SAMPLE.signal(()),
            PowerCommand::EnterSystemOff => return true,
        }
    }
    false
}

struct Central<'a> {
    stack: &'a crate::ble::BleStack<'static>,
    power: PowerManager,
    engine: KeymapEngine,
    config: DynamicConfig,
    rpc: RpcRuntimeState,
    store: &'a SharedStore,
    links: [bool; 2],
    ack: [bool; 2],
    route: ActiveTransport,
    host_links: [bool; MAX_BT_PROFILES],
    manual_disconnect: [bool; MAX_BT_PROFILES],
    // In dongle mode the main manager tracks whether ANY split link is up
    // for subrating/sleep. A second manager tracks whether ALL are found so
    // scanning for the other half still backs off independently.
    discovery: PowerManager,
}
impl Central<'_> {
    fn sync_route(&mut self) {
        let next = self.power.active_transport();
        if self.route != next {
            send_report(self.route, HidReport::EMPTY);
            send_report(next, self.engine.current_report());
            self.route = next;
        }
    }
    fn active_ble_connected(&self) -> bool {
        self.host_links[usize::from(self.rpc.status.active_bt_profile)]
    }
    fn select_host(&mut self, slot: u8, t: u64) -> bool {
        let policy = &self.config.power_policy;
        self.manual_disconnect[usize::from(slot)] = false;
        if slot == self.rpc.status.active_bt_profile {
            return apply(self.power.rearm_advertising(t, policy), self.links);
        }
        self.rpc.status.active_bt_profile = slot;
        BLE_HID.clear();
        PROFILE.sender().send(slot);
        let ble = self.active_ble_connected();
        let usb = self.power.usb_connected();
        if apply(
            self.power.on_host_connected(usb, ble, t, policy),
            self.links,
        ) {
            return true;
        }
        let cmds = if ble {
            self.power.set_adv_suppressed(false, t, policy)
        } else {
            self.power.rearm_advertising(t, policy)
        };
        if apply(cmds, self.links) {
            return true;
        }
        // If the transport remains BLE, host_hid releases the outgoing
        // host. Do not replay its held keys into the newly selected host.
        self.sync_route();
        false
    }
    fn host_link(&mut self, slot: u8, up: bool, t: u64) -> bool {
        let i = usize::from(slot);
        if i >= MAX_BT_PROFILES {
            return false;
        }
        self.host_links[i] = up;
        if up {
            self.manual_disconnect[i] = false;
        }
        if slot != self.rpc.status.active_bt_profile {
            return false;
        }
        if !up {
            BLE_HID.clear();
        }
        let cmds = self.power.on_host_connected(
            self.power.usb_connected(),
            up,
            t,
            &self.config.power_policy,
        );
        self.sync_route();
        if apply(cmds, self.links) {
            return true;
        }
        // A trusted reconnection ends the manual disconnect. Lift suppression
        // only after recording the link as up, so we don't start advertising.
        up && self.power.adv_suppressed()
            && apply(
                self.power
                    .set_adv_suppressed(false, t, &self.config.power_policy),
                self.links,
            )
    }
    fn emit(&mut self, out: EngineOutputs, t: u64) -> bool {
        for r in out.reports {
            send_report(self.route, r);
        }
        for e in out.system_events {
            match e {
                SystemEvent::BtSelect(n) => {
                    if !cfg!(feature = "dongle")
                        && usize::from(n) < MAX_BT_PROFILES
                        && self.select_host(n, t)
                    {
                        return true;
                    }
                }
                SystemEvent::BtDisconnect(n) => {
                    let i = usize::from(n);
                    if cfg!(feature = "dongle") || i >= MAX_BT_PROFILES {
                        continue;
                    }
                    send_host_cmd(HostCmd::Disconnect(n));
                    if n == self.rpc.status.active_bt_profile {
                        self.manual_disconnect[i] = true;
                        BLE_HID.clear();
                        let cmds = self.power.set_adv_suppressed(
                            self.manual_disconnect[i],
                            t,
                            &self.config.power_policy,
                        );
                        if apply(cmds, self.links) {
                            return true;
                        }
                    }
                }
                SystemEvent::BtClear => {
                    if !cfg!(feature = "dongle") {
                        let slot = self.rpc.status.active_bt_profile;
                        self.manual_disconnect[usize::from(slot)] = false;
                        BLE_HID.clear();
                        send_host_cmd(HostCmd::Clear(slot));
                        if apply(
                            self.power.rearm_advertising(t, &self.config.power_policy),
                            self.links,
                        ) {
                            return true;
                        }
                    }
                }
                SystemEvent::OutputToggle => {
                    if !cfg!(feature = "dongle") {
                        self.power.toggle_output_mode();
                        self.sync_route();
                    }
                }
                SystemEvent::Bootloader => enter_bootloader(),
                SystemEvent::SleepNow => {
                    if apply(self.power.request_sleep_now(t), self.links) {
                        return true;
                    }
                }
            }
        }
        false
    }
    fn key(&mut self, half: SplitHalf, row: u8, col: u8, pressed: bool, t: u64) -> bool {
        let Some(key) = Map::key_index(half, row, col) else {
            return false;
        };
        if self.power.is_sleeping() {
            return false;
        }
        let policy = &self.config.power_policy;
        if cfg!(feature = "dongle") {
            let _ = self.discovery.on_activity(t, policy);
        }
        if apply(self.power.on_activity(t, policy), self.links) {
            return true;
        }
        let out = self.engine.handle_key_event(key, pressed, t, &self.config);
        self.emit(out, t)
    }
    fn split(&mut self, slot: u8, up: bool, t: u64) -> bool {
        let i = usize::from(slot);
        if i >= self.links.len() {
            return false;
        }
        let was_up = self.links[i];
        self.links[i] = up;
        self.ack[i] = false;
        if up {
            sync_peer(i, &self.config.power_policy);
        } else {
            if cfg!(feature = "dongle") && slot == 1 {
                // The left satellite stands in for the central half.
                self.rpc.status.central_battery_pct = 255;
            } else if slot == 0 {
                self.rpc.status.peripheral_battery_pct = 255;
                if was_up && !cfg!(feature = "dongle") {
                    // BLE hosts stop showing a stale level, as with ZMK.
                    PERIPHERAL_BATTERY.sender().send(0);
                }
            }
            SPLIT_CMD[i].clear();
            let held = self.engine.pressed_keys() & Map::half_mask(half(slot));
            for key in 0..Map::KEY_COUNT {
                if held & (1u64 << key) != 0 {
                    let out = self.engine.handle_key_event(key, false, t, &self.config);
                    if self.emit(out, t) {
                        return true;
                    }
                }
            }
        }
        let p = &self.config.power_policy;
        if cfg!(feature = "dongle") {
            let _ = self
                .discovery
                .on_split_connected(self.links.iter().all(|&b| b), t, p);
        }
        apply(
            self.power
                .on_split_connected(self.links.iter().any(|&b| b), t, p),
            self.links,
        )
    }
    fn ack_sleep(&mut self, slot: u8, t: u64) -> bool {
        if let Some(ack) = self.ack.get_mut(usize::from(slot)) {
            *ack = true;
        }
        self.links
            .iter()
            .zip(self.ack)
            .all(|(&linked, ack)| !linked || ack)
            && apply(self.power.on_sleep_ack(t), self.links)
    }
    async fn handle_rpc(&mut self, call: RpcCall) -> bool {
        self.power.fill_status(&mut self.rpc.status);
        // A requested subrate can be rejected or fall back to LL interval
        // updates. Report the actual controller-confirmed factor, not target.
        self.rpc.status.split_subrate_factor = self
            .stack
            .connections()
            .filter(|c| c.role() == trouble_host::prelude::Role::Central)
            .map(|c| c.subrating_params().map_or(1, |p| p.subrate_factor))
            .min()
            .unwrap_or(1);
        self.rpc.status.active_layer_mask = self.engine.active_layer_mask();
        let (mut r, effect) = match call.request {
            Ok(wren_protocol::RpcRequest::SetOutputMode(wren_protocol::OutputMode::Ble))
                if cfg!(feature = "dongle") =>
            {
                (
                    RpcResponse::Error(wren_protocol::RpcError::Unsupported),
                    RpcSideEffect::None,
                )
            }
            Ok(req) => wren_core::handle_rpc_request(req, &mut self.config, &mut self.rpc),
            Err(err) => (RpcResponse::Error(err), RpcSideEffect::None),
        };
        let mut sleep = false;
        if effect.applies_power_policy() {
            let p = &self.config.power_policy;
            timing(p);
            for (i, &up) in self.links.iter().enumerate() {
                if up {
                    sync_peer(i, p);
                }
            }
            sleep = apply(self.power.apply_policy(now(), p), self.links);
        }
        if effect.persists_config() {
            let ok = self.store.lock().await.save_config(&self.config).await;
            r = self.rpc.finish_persist(ok);
        }
        if let RpcSideEffect::SetOutputMode(mode) = effect {
            self.power.set_output_mode(mode);
            self.sync_route();
        }
        bus::reply(
            call.transport,
            call.token,
            &r,
            effect == RpcSideEffect::EnterBootloader,
        );
        sleep
    }
}
fn half(slot: u8) -> SplitHalf {
    if slot == 0 {
        SplitHalf::Right
    } else {
        SplitHalf::Left
    }
}

pub async fn central(
    config: DynamicConfig,
    store: &SharedStore,
    stack: &crate::ble::BleStack<'static>,
) {
    let t = now();
    let mut c = Central {
        stack,
        power: PowerManager::central(t),
        discovery: PowerManager::central(t),
        engine: KeymapEngine::new(),
        config,
        rpc: RpcRuntimeState::new(0, 1, 0, cfg!(feature = "rc-clock")),
        store,
        links: [false; 2],
        ack: [false; 2],
        route: ActiveTransport::None,
        host_links: [false; MAX_BT_PROFILES],
        manual_disconnect: [false; MAX_BT_PROFILES],
    };
    timing(&c.config.power_policy);
    if cfg!(feature = "dongle") {
        c.power.set_output_mode(wren_protocol::OutputMode::Usb);
    }
    apply(c.power.start(t, &c.config.power_policy), c.links);
    loop {
        let t = now();
        if EVENTS.is_empty() && apply(c.power.tick(t, &c.config.power_policy), c.links) {
            break;
        }
        if cfg!(feature = "dongle") {
            // This manager only drives scanner duty. Keep its non-discovery
            // deadlines current; USB presence suppresses unrelated system-off.
            let _ = c
                .discovery
                .on_host_connected(true, true, t, &c.config.power_policy);
            let m = if c.power.is_sleeping() {
                ScanMode::Stopped
            } else {
                c.discovery.scan_mode()
            };
            if SCAN.try_get() != Some(m) {
                SCAN.sender().send(m);
            }
        }
        let due = [
            c.engine.next_deadline_ms(),
            c.power.next_deadline_ms(&c.config.power_policy),
            if cfg!(feature = "dongle") {
                c.discovery.next_deadline_ms(&c.config.power_policy)
            } else {
                None
            },
        ]
        .into_iter()
        .flatten()
        .min();
        let event = select4(
            EVENTS.receive_timed(),
            USB_STATE.wait(),
            RPC.receive(),
            deadline(due),
        )
        .await;
        let t = now();
        let sleep = match event {
            Either4::Fourth(()) => {
                let out = c.engine.tick(t, &c.config);
                c.emit(out, t)
            }
            Either4::Second(usb) => {
                if !usb {
                    USB_HID.clear();
                }
                if !cfg!(feature = "dongle") && usb != c.power.usb_connected() {
                    // VBUS decides whether a reading is a state of charge.
                    // Re-sample now rather than at the next interval.
                    SAMPLE.signal(());
                }
                if cfg!(feature = "dongle") && usb != c.power.usb_connected() {
                    // A dongle has no matrix of its own to restart a stopped
                    // search when both satellites have been powered off.
                    let _ = c.discovery.on_activity(t, &c.config.power_policy);
                }
                let cmds = c.power.on_host_connected(
                    usb,
                    c.power.ble_connected(),
                    t,
                    &c.config.power_policy,
                );
                c.sync_route();
                apply(cmds, c.links)
            }
            Either4::Third(call) => c.handle_rpc(call).await,
            Either4::First((t, e)) => match e {
                Event::Local(k) => c.key(SplitHalf::Left, k.row, k.col, k.pressed, t),
                Event::Remote(slot, Remote::KeyEvent { row, col, pressed })
                    if c.links.get(slot as usize) == Some(&true) =>
                {
                    c.key(half(slot), row, col, pressed, t)
                }
                Event::Remote(slot, Remote::BatteryLevel { percent, .. })
                    if c.links.get(slot as usize) == Some(&true) =>
                {
                    if cfg!(feature = "dongle") && slot == 1 {
                        c.rpc.status.central_battery_pct = percent;
                    } else if slot == 0 {
                        c.rpc.status.peripheral_battery_pct = percent;
                        if !cfg!(feature = "dongle") {
                            PERIPHERAL_BATTERY.sender().send(percent);
                        }
                    }
                    false
                }
                Event::Remote(slot, Remote::SleepAck) => c.ack_sleep(slot, t),
                Event::Split(slot, up) => c.split(slot, up, t),
                Event::Host(slot, up) => c.host_link(slot, up, t),
                Event::Battery(pct, _) => {
                    // A dongle has no battery of its own; its central level
                    // comes from the left satellite.
                    if !cfg!(feature = "dongle") {
                        c.rpc.status.central_battery_pct = pct;
                        BATTERY.sender().send(pct);
                    }
                    false
                }
                _ => false,
            },
        };
        if sleep {
            break;
        }
    }
}

pub async fn peripheral() {
    let mut p = PowerManager::peripheral(now());
    let mut policy = PowerPolicy::DEFAULT;
    let mut held = [[false; 6]; 4];
    let mut battery = (255, 0);
    let mut ack_timeout = None;
    let mut dirty_keys = 0u32;
    loop {
        if apply(p.tick(now(), &policy), [false; 2]) {
            break;
        }
        let due = [p.next_deadline_ms(&policy), ack_timeout]
            .into_iter()
            .flatten()
            .min();
        let flush = async {
            if dirty_keys == 0 {
                core::future::pending::<()>().await;
            }
            core::future::poll_fn(|cx| SPLIT_OUT.poll_ready_to_send(cx)).await;
        };
        let e = match select3(deadline(due), flush, EVENTS.receive()).await {
            Either3::First(()) => {
                if ack_timeout.is_some_and(|t| t <= now()) {
                    break;
                }
                continue;
            }
            Either3::Second(()) => {
                let i = dirty_keys.trailing_zeros() as u8;
                let row = i / 6;
                let col = i % 6;
                let _ = SPLIT_OUT.try_send(Remote::KeyEvent {
                    row,
                    col,
                    pressed: held[row as usize][col as usize],
                });
                dirty_keys &= !(1 << i);
                continue;
            }
            Either3::Third(e) => e,
        };
        let t = now();
        let cmds = match e {
            Event::Local(k) => {
                held[k.row as usize][k.col as usize] = k.pressed;
                if p.split_connected() {
                    // Bound latency and restore final switch states if an
                    // unusually slow peer stops draining the transition FIFO.
                    if dirty_keys != 0
                        || SPLIT_OUT
                            .try_send(Remote::KeyEvent {
                                row: k.row,
                                col: k.col,
                                pressed: k.pressed,
                            })
                            .is_err()
                    {
                        dirty_keys |= 1 << (k.row * 6 + k.col);
                    }
                }
                p.on_activity(t, &policy)
            }
            Event::Split(_, up) => {
                SPLIT_OUT.clear();
                dirty_keys = 0;
                if up {
                    for (r, row) in held.iter().enumerate() {
                        for (c, down) in row.iter().enumerate() {
                            if *down {
                                let _ = SPLIT_OUT.try_send(Remote::KeyEvent {
                                    row: r as u8,
                                    col: c as u8,
                                    pressed: true,
                                });
                            }
                        }
                    }
                    let _ = SPLIT_OUT.try_send(Remote::BatteryLevel {
                        percent: battery.0,
                        millivolts: battery.1,
                    });
                } else if ack_timeout.is_some() {
                    break;
                }
                p.on_split_connected(up, t, &policy)
            }
            Event::Battery(percent, millivolts) => {
                battery = (percent, millivolts);
                if p.split_connected() {
                    let _ = SPLIT_OUT.try_send(Remote::BatteryLevel {
                        percent,
                        millivolts,
                    });
                }
                continue;
            }
            Event::Command(cmd) => match cmd {
                Command::EnterSleep => {
                    SPLIT_OUT.clear();
                    let _ = SPLIT_OUT.try_send(Remote::SleepAck);
                    ack_timeout = Some(t + 1000);
                    continue;
                }
                Command::SetTxPower(dbm) => {
                    policy.split_tx_power_dbm = dbm;
                    p.apply_policy(t, &policy)
                }
                Command::SetDebounce {
                    press_ms,
                    release_ms,
                } => {
                    DEBOUNCE.sender().send((press_ms, release_ms));
                    continue;
                }
                Command::SetBatteryInterval(s) => {
                    policy.battery_report_interval_s = s;
                    p.apply_policy(t, &policy)
                }
                Command::Ping(seq) => {
                    let _ = SPLIT_OUT.try_send(Remote::Pong(seq));
                    continue;
                }
            },
            Event::SleepAckSent if ack_timeout.is_some() => p.request_sleep_now(t),
            _ => continue,
        };
        if apply(cmds, [false; 2]) {
            break;
        }
    }
}
