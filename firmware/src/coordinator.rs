//! Thread-mode owner of the pure state machines. No ticker: each turn waits
//! for input, a transport change, an RPC, or the earliest outstanding deadline.
use crate::{
    board::corne::{self, enter_bootloader},
    bus::{self, *},
    diag,
    storage::SharedStore,
};
use embassy_futures::select::{Either3, Either4, select3, select4};
use embassy_time::{Instant, Timer};
use heapless::Vec;
use wren_core::{
    ActiveTransport, CorneMatrixMap as Map, DynamicConfig, EngineOutputs, HidReport, KeymapEngine,
    PowerCommand, PowerCommands, PowerManager, PowerResidency, RpcRuntimeState, RpcSideEffect,
    ScanMode, SplitHalf, SystemEvent,
};
use wren_protocol::{
    Component, Components, MAX_BT_PROFILES, PowerPolicy, PowerState, RpcRequest, RpcResponse,
    SplitCentralCommand as Command, SplitKeyEdge, SplitPeripheralEvent as Remote, pressed_bit,
};

/// Edges per split batch, as `SplitPeripheralEvent::KeyBatch` carries them.
const BATCH: usize = 8;
type Edges = Vec<SplitKeyEdge, BATCH>;

/// A batch of edges and the held keys once they have applied. The link
/// stamps the sequence number when it sends the batch, so it counts what
/// went on air, after any merging.
fn key_batch(edges: Edges, held: &[[bool; 6]; 4]) -> Remote {
    Remote::KeyBatch {
        seq: 0,
        pressed_mask: held_mask(held),
        edges,
    }
}

fn held_mask(held: &[[bool; 6]; 4]) -> u32 {
    let mut mask = 0;
    for (r, row) in held.iter().enumerate() {
        for (c, down) in row.iter().enumerate() {
            if *down {
                mask |= pressed_bit(r as u8, c as u8);
            }
        }
    }
    mask
}

/// How long after the last key of a burst comes up the peripheral confirms
/// that nothing is held, unless another key changes first.
const RELEASE_CONFIRM_MS: u64 = 25;

/// How long the peripheral waits for its `SleepAck` to be reported sent
/// before sleeping anyway. Covers the link's own drain bound.
const PERIPHERAL_ACK_TIMEOUT_MS: u64 = 2_000;

/// Accounts power-tier residency and publishes tier changes. The stack
/// canary is checked here too: a tier change is frequent enough to catch an
/// overflow early and costs no wakeup of its own.
struct Tier {
    residency: PowerResidency,
    state: PowerState,
}
impl Tier {
    fn new(t: u64) -> Self {
        Self {
            residency: PowerResidency::new(PowerState::Active, t),
            state: PowerState::Active,
        }
    }
    fn observe(&mut self, state: PowerState, t: u64) {
        if state == self.state {
            return;
        }
        self.residency.on_state_change(state, t);
        self.state = state;
        POWER_STATE.sender().send(state);
        corne::check_stack();
    }
}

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
    // A suspended host can stop consuming without a disconnect. Never block
    // the power/RPC loop behind it; `push_report` drops one stale report.
    match route {
        ActiveTransport::Usb => push_report(&USB_HID, report),
        ActiveTransport::Ble => push_report(&BLE_HID, report),
        ActiveTransport::None => return,
    };
}
/// The board this image runs on.
const LOCAL: Component = if cfg!(feature = "dongle") {
    Component::Dongle
} else {
    Component::Left
};
/// Reboots `component` into the bootloader; a remote half does nothing if its
/// link is down.
fn reboot_to_bootloader(component: Component, links: [bool; 2]) {
    if component == LOCAL {
        enter_bootloader();
    }
    let slot = match component {
        Component::Right => 0,
        Component::Left => 1,
        Component::Dongle => return,
    };
    if links[slot] {
        command(slot, Command::EnterBootloader);
    }
}
fn command(slot: usize, cmd: Command) {
    let q = &SPLIT_CMD[slot];
    if q.try_send(cmd).is_err() && matches!(cmd, Command::EnterSleep | Command::EnterBootloader) {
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
    tier: Tier,
    engine: KeymapEngine,
    config: &'a mut DynamicConfig,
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
        // Selecting a profile asks for its host now: burst, as after a wake.
        if slot == self.rpc.status.active_bt_profile {
            return apply(self.power.burst_advertising(t, policy), self.links);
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
            self.power.burst_advertising(t, policy)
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
                SystemEvent::Bootloader(half) => {
                    let component = match half {
                        Some(SplitHalf::Left) => Component::Left,
                        Some(SplitHalf::Right) => Component::Right,
                        None => LOCAL,
                    };
                    reboot_to_bootloader(component, self.links);
                }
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
        let out = self.engine.handle_key_event(key, pressed, t, self.config);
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
                self.rpc.central_battery_mv = 0;
            } else if slot == 0 {
                self.rpc.status.peripheral_battery_pct = 255;
                self.rpc.peripheral_battery_mv = 0;
                if was_up && !cfg!(feature = "dongle") {
                    // BLE hosts stop showing a stale level, as with ZMK.
                    PERIPHERAL_BATTERY.sender().send(0);
                }
            }
            SPLIT_CMD[i].clear();
            let held = self.engine.pressed_keys() & Map::half_mask(half(slot));
            for key in 0..Map::KEY_COUNT {
                if held & (1u64 << key) != 0 {
                    let out = self.engine.handle_key_event(key, false, t, self.config);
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
        self.rpc.components = Components {
            local: LOCAL,
            left: LOCAL == Component::Left || self.links[1],
            right: self.links[0],
        };
        let (mut r, effect) = match call.request {
            Ok(wren_protocol::RpcRequest::SetOutputMode(wren_protocol::OutputMode::Ble))
                if cfg!(feature = "dongle") =>
            {
                (
                    RpcResponse::Error(wren_protocol::RpcError::Unsupported),
                    RpcSideEffect::None,
                )
            }
            Ok(req) => {
                if matches!(req, RpcRequest::GetDiagnostics) {
                    // A read: it must not count as activity or touch the
                    // power manager.
                    self.rpc.diagnostics = Some(self.diagnostics(now()));
                }
                if matches!(req, RpcRequest::GetReconnectDiagnostics) && !cfg!(feature = "dongle") {
                    // The dongle has no host radio, so it answers Unsupported.
                    self.rpc.reconnect = Some(diag::reconnect_snapshot());
                }
                wren_core::handle_rpc_request(req, self.config, &mut self.rpc)
            }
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
            let ok = self.store.lock().await.save_config(self.config).await;
            r = self.rpc.finish_persist(ok);
        }
        if let RpcSideEffect::SetOutputMode(mode) = effect {
            self.power.set_output_mode(mode);
            self.sync_route();
        }
        // The transport reboots this board once the reply is out.
        let reboot_local = effect == RpcSideEffect::EnterBootloader(LOCAL);
        if let RpcSideEffect::EnterBootloader(component) = effect
            && !reboot_local
        {
            reboot_to_bootloader(component, self.links);
        }
        bus::reply(call.transport, call.token, &r, reboot_local);
        sleep
    }
    fn diagnostics(&self, t: u64) -> wren_protocol::LinkDiagnostics {
        let mut d = diag::snapshot();
        d.active_slot = self.rpc.status.active_bt_profile;
        (d.active_ms, d.short_idle_ms, d.deep_idle_ms) = self.tier.residency.snapshot(t);
        d
    }
    /// Delivers every edge of a split batch in order, stopping if one of
    /// them ends in sleep.
    fn keys(&mut self, slot: u8, edges: &[SplitKeyEdge], t: u64) -> bool {
        edges
            .iter()
            .any(|e| self.key(half(slot), e.row(), e.col(), e.pressed(), t))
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
    config: &mut DynamicConfig,
    store: &SharedStore,
    stack: &crate::ble::BleStack<'static>,
) {
    let t = now();
    let mut c = Central {
        stack,
        power: PowerManager::central(t),
        tier: Tier::new(t),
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
    // A key woke the keyboard from System OFF: someone is waiting, and the
    // host it was last used with is likely awake and looking for it.
    let boot = if crate::panic::woke_from_off() {
        c.power.burst_advertising(t, &c.config.power_policy)
    } else {
        c.power.start(t, &c.config.power_policy)
    };
    apply(boot, c.links);
    loop {
        let t = now();
        if EVENTS.is_empty() && apply(c.power.tick(t, &c.config.power_policy), c.links) {
            break;
        }
        c.tier.observe(c.power.state(), t);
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
                let out = c.engine.tick(t, c.config);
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
                Event::Remote(slot, Remote::KeyBatch { edges, .. })
                    if c.links.get(slot as usize) == Some(&true) =>
                {
                    c.keys(slot, &edges, t)
                }
                Event::Remote(
                    slot,
                    Remote::BatteryLevel {
                        percent,
                        millivolts,
                    },
                ) if c.links.get(slot as usize) == Some(&true) => {
                    if cfg!(feature = "dongle") && slot == 1 {
                        c.rpc.status.central_battery_pct = percent;
                        c.rpc.central_battery_mv = millivolts;
                    } else if slot == 0 {
                        c.rpc.status.peripheral_battery_pct = percent;
                        c.rpc.peripheral_battery_mv = millivolts;
                        if !cfg!(feature = "dongle") {
                            PERIPHERAL_BATTERY.sender().send(percent);
                        }
                    }
                    false
                }
                Event::Remote(slot, Remote::SleepAck) => c.ack_sleep(slot, t),
                Event::Split(slot, up) => c.split(slot, up, t),
                Event::Host(slot, up) => c.host_link(slot, up, t),
                Event::Battery(pct, mv) => {
                    // A dongle has no battery of its own; its central level
                    // comes from the left satellite.
                    if !cfg!(feature = "dongle") {
                        c.rpc.status.central_battery_pct = pct;
                        c.rpc.central_battery_mv = mv;
                        BATTERY.sender().send(pct);
                    }
                    false
                }
                _ => false,
            },
        };
        c.tier.observe(c.power.state(), now());
        if sleep {
            break;
        }
    }
}

/// Why [`peripheral`] returned.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PeripheralExit {
    Sleep,
    Bootloader,
}

pub async fn peripheral() -> PeripheralExit {
    let mut p = PowerManager::peripheral(now());
    let mut tier = Tier::new(now());
    let mut policy = PowerPolicy::DEFAULT;
    let mut held = [[false; 6]; 4];
    let mut battery = (255, 0);
    let mut ack_timeout = None;
    let mut dirty_keys = 0u32;
    // An event taken off the queue while gathering a batch, handled next.
    let mut deferred: Option<Event> = None;
    // Presses since nothing was last held, and whether the transition FIFO
    // overflowed in that time: either makes the final release worth
    // confirming once.
    let mut burst_presses = 0u8;
    let mut overflowed = false;
    let mut confirm_at: Option<u64> = None;
    // A key woke this half: the central is on its slow scan if it has been
    // up a while, and a short burst lands in its scan window sooner.
    if crate::panic::woke_from_off() {
        let _ = apply(p.burst_advertising(now(), &policy), [false; 2]);
    }
    loop {
        if apply(p.tick(now(), &policy), [false; 2]) {
            break;
        }
        tier.observe(p.state(), now());
        let e = if let Some(e) = deferred.take() {
            e
        } else {
            let due = [p.next_deadline_ms(&policy), ack_timeout, confirm_at]
                .into_iter()
                .flatten()
                .min();
            let flush = async {
                if dirty_keys == 0 {
                    core::future::pending::<()>().await;
                }
                core::future::poll_fn(|cx| SPLIT_OUT.poll_ready_to_send(cx)).await;
            };
            match select3(deadline(due), flush, EVENTS.receive()).await {
                Either3::First(()) => {
                    if ack_timeout.is_some_and(|t| t <= now()) {
                        break;
                    }
                    if confirm_at.is_some_and(|t| t <= now()) {
                        confirm_at = None;
                        if p.split_connected() && dirty_keys == 0 && held_mask(&held) == 0 {
                            // Idempotent: a central that saw the last release
                            // changes nothing. Lost, it is not retried.
                            let _ = SPLIT_OUT.try_send(key_batch(Edges::new(), &held));
                        }
                    }
                    continue;
                }
                Either3::Second(()) => {
                    // The final state of every key whose transitions did not
                    // fit, oldest bit first.
                    let mut edges = Edges::new();
                    while dirty_keys != 0 && !edges.is_full() {
                        let i = dirty_keys.trailing_zeros() as u8;
                        let (row, col) = (i / 6, i % 6);
                        let pressed = held[usize::from(row)][usize::from(col)];
                        let _ = edges.push(SplitKeyEdge::new(row, col, pressed));
                        dirty_keys &= !(1 << i);
                    }
                    let _ = SPLIT_OUT.try_send(key_batch(edges, &held));
                    continue;
                }
                Either3::Third(e) => e,
            }
        };
        let t = now();
        let cmds = match e {
            Event::Local(first) => {
                // Every transition already queued (one matrix scan reports
                // all of its edges before yielding) goes into one batch; no
                // timer is added to wait for more.
                let mut edges = Edges::new();
                let mut next = Some(first);
                confirm_at = None;
                while let Some(k) = next.take() {
                    held[usize::from(k.row)][usize::from(k.col)] = k.pressed;
                    burst_presses = burst_presses.saturating_add(u8::from(k.pressed));
                    let _ = edges.push(SplitKeyEdge::new(k.row, k.col, k.pressed));
                    if edges.is_full() {
                        break;
                    }
                    match EVENTS.try_receive() {
                        Some(Event::Local(k)) => next = Some(k),
                        other => deferred = other,
                    }
                }
                if p.split_connected() {
                    // Bound latency and restore final switch states if an
                    // unusually slow peer stops draining the transition FIFO.
                    let bits = edges
                        .iter()
                        .fold(0u32, |bits, e| bits | 1 << (e.row() * 6 + e.col()));
                    if dirty_keys != 0 || SPLIT_OUT.try_send(key_batch(edges, &held)).is_err() {
                        dirty_keys |= bits;
                        overflowed = true;
                    }
                }
                if held_mask(&held) == 0 {
                    if burst_presses > 1 || overflowed {
                        confirm_at = Some(t + RELEASE_CONFIRM_MS);
                    }
                    burst_presses = 0;
                    overflowed = false;
                }
                p.on_activity(t, &policy)
            }
            Event::Split(_, up) => {
                SPLIT_OUT.clear();
                dirty_keys = 0;
                confirm_at = None;
                if up {
                    let mut edges = Edges::new();
                    for (r, row) in held.iter().enumerate() {
                        for (c, down) in row.iter().enumerate() {
                            if *down {
                                if edges.is_full() {
                                    let _ = SPLIT_OUT
                                        .try_send(key_batch(core::mem::take(&mut edges), &held));
                                }
                                let _ = edges.push(SplitKeyEdge::new(r as u8, c as u8, true));
                            }
                        }
                    }
                    // Sent even with nothing held: the central learns the
                    // state of the half at once.
                    let _ = SPLIT_OUT.try_send(key_batch(edges, &held));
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
                    confirm_at = None;
                    let _ = SPLIT_OUT.try_send(Remote::SleepAck);
                    ack_timeout = Some(t + PERIPHERAL_ACK_TIMEOUT_MS);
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
                Command::EnterBootloader => return PeripheralExit::Bootloader,
            },
            Event::SleepAckSent if ack_timeout.is_some() => p.request_sleep_now(t),
            _ => continue,
        };
        if apply(cmds, [false; 2]) {
            break;
        }
    }
    PeripheralExit::Sleep
}
