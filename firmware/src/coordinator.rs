//! Thread-mode owner of the pure state machines. No ticker: each turn waits
//! for input, a transport change, an RPC, or the earliest outstanding deadline.
use crate::{
    board::corne::{self, enter_bootloader},
    bus::{self, *},
    diag,
    storage::SharedStore,
};
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
use embassy_time::{Instant, Timer};
use heapless::Vec;
use wren_core::{
    ActiveTransport, CorneMatrixMap as Map, DynamicConfig, EngineOutputs, HidReport, KeyTarget,
    KeymapEngine, PowerCommand, PowerCommands, PowerManager, PowerResidency, ProfileChoice,
    RpcRuntimeState, RpcSideEffect, SatellitePower, Search, SplitHalf, SplitPace, SystemEvent,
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
    // Replace stale policy hints atomically. A sleep command lost here is
    // sent again by `SatellitePower::tick`, or not waited for by a central
    // that turns off.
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
/// Starts a sleep handshake: acknowledgements of any earlier one no
/// longer count.
fn sleep_halves(links: [bool; 2], ack: &mut [bool; 2]) {
    *ack = [false; 2];
    for (slot, up) in links.into_iter().enumerate() {
        if up {
            command(slot, Command::EnterSleep)
        }
    }
}
fn apply(commands: PowerCommands, links: [bool; 2], ack: &mut [bool; 2]) -> bool {
    for cmd in commands {
        match cmd {
            // A dongle sets both of these once a turn, in `Central::radio`.
            PowerCommand::SetSplitSubrate(_) | PowerCommand::SetScanDuty(_)
                if cfg!(feature = "dongle") => {}
            PowerCommand::SetSplitSubrate(n) => PACE.sender().send(SplitPace::shared(n)),
            PowerCommand::SetSplitTxPower(dbm) => SPLIT_TX.sender().send(dbm),
            PowerCommand::SetHostTxPower(dbm) => HOST_TX.sender().send(dbm),
            PowerCommand::SetScanDuty(mode) => SCAN.sender().send(Search::both(mode)),
            PowerCommand::SetAdvDuty(mode) => ADV.sender().send(mode),
            PowerCommand::SendSplitSleep => sleep_halves(links, ack),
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
    target: KeyTarget,
    /// The profile that gets the keys; `rpc.status.active_bt_profile`
    /// follows it.
    profile: ProfileChoice,
    host_links: [bool; MAX_BT_PROFILES],
    manual_disconnect: [bool; MAX_BT_PROFILES],
    // In dongle mode the main manager tracks whether ANY split link is up
    // for subrating/sleep. A second manager tracks whether ALL are found so
    // scanning for the other half still backs off independently.
    discovery: PowerManager,
    /// On a dongle, the tiers of its halves: `power` is only the dongle.
    halves: SatellitePower,
    #[cfg(feature = "screen")]
    screen: Screen,
}

/// What the coordinator keeps for the screen.
#[cfg(feature = "screen")]
#[derive(Default)]
struct Screen {
    /// The status last published.
    shown: Option<wren_ui::Status>,
    /// The look last published.
    look: Option<bus::screen::Look>,
    /// `look` and `layers` follow the configuration as it is now; cleared
    /// wherever it may change.
    config_seen: bool,
    /// Layers the keymap uses, as of `config_seen`.
    layers: u8,
    /// Host slots with a bond, as `host_hid` last published them.
    bonds: u8,
    pairing: wren_core::PairingWindow,
    /// The pairing window `host_hid` was last told about.
    pairing_sent: Option<wren_core::OpenWindow>,
    /// Each split slot has been linked since boot.
    seen: [bool; 2],
    /// Each split slot dropped after acknowledging a sleep command.
    asleep: [bool; 2],
}

/// What the screen asked for, or a change in the bonded hosts.
#[cfg(feature = "screen")]
type ScreenInput = embassy_futures::select::Either<wren_ui::Command, u8>;
#[cfg(not(feature = "screen"))]
type ScreenInput = core::convert::Infallible;

async fn screen_input() -> ScreenInput {
    #[cfg(feature = "screen")]
    return embassy_futures::select::select(
        bus::screen::COMMANDS.receive(),
        bus::screen::BONDS.wait(),
    )
    .await;
    #[cfg(not(feature = "screen"))]
    core::future::pending().await
}
impl Central<'_> {
    /// What this board's own power follows. `config.power_policy` is for the
    /// halves of a dongle.
    fn policy(&self) -> PowerPolicy {
        let policy = &self.config.power_policy;
        if cfg!(feature = "dongle") {
            self.config.dongle_power.over(policy)
        } else {
            *policy
        }
    }
    fn linked(&self) -> bool {
        self.links.contains(&true)
    }
    /// The tier to report: that of the halves, which is what drains
    /// batteries and tells whether someone is typing.
    fn state(&self) -> PowerState {
        if cfg!(feature = "dongle") && !self.power.is_sleeping() {
            self.halves.state()
        } else {
            self.power.state()
        }
    }
    /// Runs the idle timers. Returns `true` to turn off.
    fn tick(&mut self, t: u64) -> bool {
        if cfg!(feature = "dongle")
            && self
                .halves
                .tick(t, &self.config.power_policy, self.linked())
        {
            sleep_halves(self.links, &mut self.ack);
        }
        apply(
            self.power.tick(t, &self.policy()),
            self.links,
            &mut self.ack,
        )
    }
    /// Sets how a dongle uses its radio towards the halves.
    fn radio(&mut self, t: u64) {
        let own = self.policy();
        // This manager only times the search. Keep its other deadlines
        // current; USB presence suppresses unrelated system-off.
        let _ = self.discovery.on_host_connected(true, true, t, &own);
        let state = self.power.state();
        let search = Search::dongle(state, self.discovery.scan_mode());
        if SCAN.try_get() != Some(search) {
            SCAN.sender().send(search);
        }
        let pace = self.halves.pace(state, &own, &self.config.power_policy);
        if PACE.try_get() != Some(pace) {
            PACE.sender().send(pace);
        }
    }
    /// Sends the keys to the computer now chosen. This is the only place
    /// that lets go of held keys for a change of computer.
    fn sync_route(&mut self) {
        if let Some(report) = self.target.follow(
            &mut self.engine,
            self.power.output_mode(),
            self.power.usb_connected(),
            self.power.ble_connected(),
            self.rpc.status.active_bt_profile,
        ) {
            send_report(self.route, report);
        }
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
    /// The computer a dongle types to: 0 for USB, 1 to 4 for the Bluetooth
    /// profiles.
    fn computer(&self) -> u8 {
        match self.power.output_mode() {
            wren_protocol::OutputMode::Ble => self.rpc.status.active_bt_profile + 1,
            _ => 0,
        }
    }
    /// Makes a dongle type to computer `host` (see [`Central::computer`])
    /// and to no other, even while it is away.
    fn select_computer(&mut self, host: u8, t: u64) -> bool {
        if usize::from(host) > MAX_BT_PROFILES {
            return false;
        }
        #[cfg(feature = "screen")]
        self.screen.pairing.select(host.checked_sub(1));
        self.power.set_output_mode(if host == 0 {
            wren_protocol::OutputMode::Usb
        } else {
            wren_protocol::OutputMode::Ble
        });
        self.sync_route();
        host > 0 && self.select_host(host - 1, t)
    }
    fn select_host(&mut self, slot: u8, t: u64) -> bool {
        self.manual_disconnect[usize::from(slot)] = false;
        // Selecting a profile asks for its host now: burst, as after a wake.
        if !self.profile.select(slot) {
            let policy = &self.policy();
            return apply(
                self.power.burst_advertising(t, policy),
                self.links,
                &mut self.ack,
            );
        }
        let policy = &self.policy();
        self.rpc.status.active_bt_profile = slot;
        BLE_HID.clear();
        PROFILE.sender().send(self.profile);
        let ble = self.active_ble_connected();
        let usb = self.power.usb_connected();
        if apply(
            self.power.on_host_connected(usb, ble, t, policy),
            self.links,
            &mut self.ack,
        ) {
            return true;
        }
        let cmds = if ble {
            self.power.set_adv_suppressed(false, t, policy)
        } else {
            self.power.burst_advertising(t, policy)
        };
        if apply(cmds, self.links, &mut self.ack) {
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
            #[cfg(feature = "screen")]
            self.screen.pairing.connected(slot);
        }
        if slot != self.rpc.status.active_bt_profile {
            return false;
        }
        if !up {
            BLE_HID.clear();
        }
        let cmds = self
            .power
            .on_host_connected(self.power.usb_connected(), up, t, &self.policy());
        self.sync_route();
        if apply(cmds, self.links, &mut self.ack) {
            return true;
        }
        // A trusted reconnection ends the manual disconnect. Lift suppression
        // only after recording the link as up, so we don't start advertising.
        up && self.power.adv_suppressed()
            && apply(
                self.power.set_adv_suppressed(false, t, &self.policy()),
                self.links,
                &mut self.ack,
            )
    }
    fn emit(&mut self, out: EngineOutputs, t: u64) -> bool {
        for r in out.reports {
            send_report(self.route, r);
        }
        for e in out.system_events {
            match e {
                SystemEvent::BtSelect(n) => {
                    let sleep = if cfg!(feature = "dongle") {
                        self.select_computer(n.saturating_add(1), t)
                    } else {
                        usize::from(n) < MAX_BT_PROFILES && self.select_host(n, t)
                    };
                    if sleep {
                        return true;
                    }
                }
                SystemEvent::BtDisconnect(n) => {
                    let i = usize::from(n);
                    if i >= MAX_BT_PROFILES {
                        continue;
                    }
                    send_host_cmd(HostCmd::Disconnect(n));
                    if n == self.rpc.status.active_bt_profile {
                        self.manual_disconnect[i] = true;
                        BLE_HID.clear();
                        let cmds = self.power.set_adv_suppressed(
                            self.manual_disconnect[i],
                            t,
                            &self.policy(),
                        );
                        if apply(cmds, self.links, &mut self.ack) {
                            return true;
                        }
                    }
                }
                SystemEvent::BtClear => {
                    let slot = self.rpc.status.active_bt_profile;
                    self.manual_disconnect[usize::from(slot)] = false;
                    BLE_HID.clear();
                    send_host_cmd(HostCmd::Clear(slot));
                    if apply(
                        self.power.rearm_advertising(t, &self.policy()),
                        self.links,
                        &mut self.ack,
                    ) {
                        return true;
                    }
                }
                SystemEvent::OutputToggle => {
                    if cfg!(feature = "dongle") {
                        let next = if self.computer() == 0 {
                            self.rpc.status.active_bt_profile + 1
                        } else {
                            0
                        };
                        if self.select_computer(next, t) {
                            return true;
                        }
                    } else {
                        self.power.toggle_output_mode();
                        self.sync_route();
                    }
                }
                SystemEvent::Bootloader(target) => {
                    reboot_to_bootloader(target.unwrap_or(LOCAL), self.links);
                }
                // Only the halves of a dongle that stays on. Like its idle
                // timer, the key leaves one with a USB computer on.
                SystemEvent::SleepNow
                    if cfg!(feature = "dongle")
                        && (!self.policy().sleep_enabled() || self.power.usb_connected()) =>
                {
                    self.halves.slept(t);
                    sleep_halves(self.links, &mut self.ack);
                }
                SystemEvent::SleepNow => {
                    if apply(self.power.request_sleep_now(t), self.links, &mut self.ack) {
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
        let policy = &self.policy();
        if cfg!(feature = "dongle") {
            let _ = self.discovery.on_activity(t, policy);
            self.halves.on_activity(t);
        }
        if apply(self.power.on_activity(t, policy), self.links, &mut self.ack) {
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
        #[cfg(feature = "screen")]
        {
            self.screen.seen[i] |= up;
            self.screen.asleep[i] = !up && self.ack[i];
        }
        self.ack[i] = false;
        if up {
            self.halves.on_link(t, &self.config.power_policy);
            sync_peer(i, &self.config.power_policy);
        } else {
            // BLE hosts stop showing a stale level, as with ZMK.
            if cfg!(feature = "dongle") && slot == 1 {
                // The left satellite stands in for the central half.
                self.rpc.status.central_battery_pct = 255;
                self.rpc.central_battery_mv = 0;
                if was_up {
                    BATTERY.sender().send(0);
                }
            } else if slot == 0 {
                self.rpc.status.peripheral_battery_pct = 255;
                self.rpc.peripheral_battery_mv = 0;
                if was_up {
                    PERIPHERAL_BATTERY.sender().send(0);
                }
            }
            SPLIT_CMD[i].clear();
            let held = self.engine.pressed_keys() & Map::half_mask(half(slot));
            for key in 0..Map::KEY_COUNT {
                if held & (1u64 << key) != 0 {
                    let out = self.engine.drop_key(key, t, self.config);
                    if self.emit(out, t) {
                        return true;
                    }
                }
            }
        }
        let p = &self.policy();
        if cfg!(feature = "dongle") {
            let _ = self
                .discovery
                .on_split_connected(self.links.iter().all(|&b| b), t, p);
        }
        apply(
            self.power
                .on_split_connected(self.links.iter().any(|&b| b), t, p),
            self.links,
            &mut self.ack,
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
            && apply(self.power.on_sleep_ack(t), self.links, &mut self.ack)
    }
    async fn handle_rpc(&mut self, call: RpcCall) -> bool {
        self.power.fill_status(&mut self.rpc.status);
        self.rpc.status.power_state = self.state();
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
            // A dongle types to the computer chosen, never to whichever is
            // there.
            Ok(wren_protocol::RpcRequest::SetOutputMode(wren_protocol::OutputMode::Auto))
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
                if matches!(req, RpcRequest::GetReconnectDiagnostics) {
                    self.rpc.reconnect = Some(diag::reconnect_snapshot());
                }
                #[cfg(feature = "screen")]
                {
                    self.screen.config_seen = false;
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
            sleep = apply(
                self.power.apply_policy(now(), &self.policy()),
                self.links,
                &mut self.ack,
            );
        }
        if effect.persists_config() {
            let ok = self.store.lock().await.save_config(self.config).await;
            r = self.rpc.finish_persist(ok);
        }
        if let RpcSideEffect::SetOutputMode(mode) = effect {
            if cfg!(feature = "dongle") {
                let host = match mode {
                    wren_protocol::OutputMode::Ble => self.rpc.status.active_bt_profile + 1,
                    _ => 0,
                };
                sleep |= self.select_computer(host, now());
            } else {
                self.power.set_output_mode(mode);
                self.sync_route();
            }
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
    #[cfg(feature = "screen")]
    async fn screen_input(&mut self, input: ScreenInput, t: u64) -> bool {
        use wren_ui::Command as Touch;
        let cmd = match input {
            Either::First(cmd) => cmd,
            Either::Second(bonds) => {
                self.screen.bonds = bonds;
                return false;
            }
        };
        // Someone is at the dongle, so look for absent halves again even if
        // the search gave up: their keys cannot restart it.
        let _ = self.discovery.rearm_scan(t, &self.policy());
        // The dongle is in use, whether or not the halves are.
        if apply(
            self.power.on_activity(t, &self.policy()),
            self.links,
            &mut self.ack,
        ) {
            return true;
        }
        match cmd {
            Touch::Wake => false,
            Touch::SelectHost(host) => self.select_computer(host, t),
            Touch::Pair(host) => {
                let Some(slot) = host.checked_sub(1) else {
                    return false;
                };
                if usize::from(slot) >= MAX_BT_PROFILES {
                    return false;
                }
                // Nothing held reaches the computer that pairs, nor the one
                // it replaces once that one returns.
                self.target.replace(slot);
                if self.select_computer(host, t) {
                    return true;
                }
                self.screen.pairing.start(slot, t);
                // Advertise for the new computer even if this place was
                // disconnected by hand.
                self.manual_disconnect[usize::from(slot)] = false;
                let p = &self.policy();
                apply(
                    self.power.set_adv_suppressed(false, t, p),
                    self.links,
                    &mut self.ack,
                ) || apply(
                    self.power.rearm_advertising(t, p),
                    self.links,
                    &mut self.ack,
                )
            }
            Touch::StopPairing => {
                let open = self.screen.pairing.current();
                self.screen.pairing.stop();
                self.pairing_given_up(open);
                false
            }
            Touch::LockLayer(layer) => {
                self.engine.lock_layer(layer);
                false
            }
            Touch::SaveScreen(screen) => {
                if usize::from(screen) < wren_ui::SCREENS.len() {
                    self.config.display.screen = screen;
                    self.screen.config_seen = false;
                    // Only the screen choice: unsaved keymap edits stay
                    // unsaved. If it cannot be saved, it lasts until reset.
                    let _ = self.store.lock().await.save_screen(screen).await;
                }
                false
            }
        }
    }
    /// If the window `open` has closed with no new computer, the keys held
    /// while waiting for one are not for the computer that was there.
    #[cfg(feature = "screen")]
    fn pairing_given_up(&mut self, open: Option<wren_core::OpenWindow>) {
        if let Some(window) = open
            && self.screen.pairing.current().is_none()
        {
            self.target.replace(window.slot);
            self.sync_route();
        }
    }
    /// Tells the screen and `host_hid` what changed since the last turn.
    #[cfg(feature = "screen")]
    fn publish(&mut self) {
        let window = self.screen.pairing.current();
        if window != self.screen.pairing_sent {
            self.screen.pairing_sent = window;
            bus::screen::PAIRING.signal(window);
        }
        // The keymap is scanned and the names copied only after a change.
        if !self.screen.config_seen {
            self.screen.config_seen = true;
            self.screen.layers = self.config.used_layers();
            let d = &self.config.display;
            let look = bus::screen::Look {
                screen: d.screen,
                brightness: d.brightness_pct,
                off_after_min: d.off_after_min,
                names: wren_ui::Names {
                    layers: d.layer_names.clone(),
                    hosts: d.host_names.clone(),
                },
            };
            if self.screen.look.as_ref() != Some(&look) {
                bus::screen::LOOK.signal(look.clone());
                self.screen.look = Some(look);
            }
        }
        let status = self.status();
        if self.screen.shown != Some(status) {
            bus::screen::MODEL.signal(status);
            self.screen.shown = Some(status);
        }
    }
    #[cfg(feature = "screen")]
    fn status(&self) -> wren_ui::Status {
        use wren_ui::{Half, HostLink, Mods};
        let mut model = wren_ui::Status {
            layer: self.engine.highest_active_layer(),
            locked: self.engine.locked_layer(),
            layer_count: self.screen.layers,
            links: Default::default(),
            host: self.computer(),
            halves: Default::default(),
            keys: self.engine.pressed_keys(),
            mods: Mods::default(),
            suspended: crate::usb::host_asleep(),
        };
        let active = self.rpc.status.active_bt_profile;
        for (i, link) in model.links.iter_mut().enumerate() {
            *link = match i.checked_sub(1) {
                None if self.power.usb_connected() => HostLink::Ready,
                None => HostLink::Away,
                Some(p) if self.screen.pairing.slot() == Some(p as u8) => HostLink::Pairing,
                Some(p) if self.host_links[p] => HostLink::Ready,
                Some(p) if self.screen.bonds & 1 << p == 0 => HostLink::Empty,
                Some(p)
                    if p == usize::from(active)
                        && self.power.adv_mode() != wren_core::AdvMode::Stopped =>
                {
                    HostLink::Connecting
                }
                Some(_) => HostLink::Away,
            };
        }
        // The screen lists the left half first; split slot 1 is the left.
        let battery = [
            self.rpc.status.central_battery_pct,
            self.rpc.status.peripheral_battery_pct,
        ];
        for (half, slot) in model.halves.iter_mut().zip([1, 0]) {
            *half = if self.links[slot] {
                let pct = battery[1 - slot];
                Half::Linked((pct <= 100).then_some(pct))
            } else if self.screen.asleep[slot] {
                Half::Asleep
            } else if self.screen.seen[slot] {
                Half::Lost
            } else {
                Half::Searching
            };
        }
        let m = self.engine.current_report().modifiers;
        model.mods = Mods {
            ctrl: m & 0x11 != 0,
            shift: m & 0x22 != 0,
            alt: m & 0x44 != 0,
            gui: m & 0x88 != 0,
        };
        model
    }
    /// Delivers every edge of a split batch in order, stopping if one of
    /// them ends in sleep. The keys the half then holds, `held`, tell which
    /// keys let go by [`KeymapEngine::leave_host`] are up, even if their
    /// release was lost.
    fn keys(&mut self, slot: u8, edges: &[SplitKeyEdge], held: u32, t: u64) -> bool {
        let half = half(slot);
        if edges
            .iter()
            .any(|e| self.key(half, e.row(), e.col(), e.pressed(), t))
        {
            return true;
        }
        self.engine
            .keys_up(Map::half_mask(half) & !Map::held_keys(half, held));
        false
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
        halves: SatellitePower::new(t),
        engine: KeymapEngine::new(),
        config,
        rpc: RpcRuntimeState::new(0, 1, 0, cfg!(feature = "rc-clock")),
        store,
        links: [false; 2],
        ack: [false; 2],
        route: ActiveTransport::None,
        target: KeyTarget::new(),
        profile: ProfileChoice::START,
        host_links: [false; MAX_BT_PROFILES],
        manual_disconnect: [false; MAX_BT_PROFILES],
        #[cfg(feature = "screen")]
        screen: Screen::default(),
    };
    #[cfg(feature = "screen")]
    {
        c.rpc.screens = wren_ui::SCREENS.len() as u8;
        if usize::from(c.config.display.screen) >= wren_ui::SCREENS.len() {
            c.config.display.screen = 0;
        }
    }
    timing(&c.config.power_policy);
    if cfg!(feature = "dongle") {
        c.power.set_output_mode(wren_protocol::OutputMode::Usb);
    }
    c.sync_route();
    // A key woke the keyboard from System OFF: someone is waiting, and the
    // host it was last used with is likely awake and looking for it.
    let boot = if crate::panic::woke_from_off() {
        c.power.burst_advertising(t, &c.policy())
    } else {
        c.power.start(t, &c.policy())
    };
    apply(boot, c.links, &mut c.ack);
    #[cfg(feature = "screen")]
    c.publish();
    loop {
        let t = now();
        if EVENTS.is_empty() && c.tick(t) {
            break;
        }
        c.tier.observe(c.state(), t);
        if cfg!(feature = "dongle") {
            c.radio(t);
        }
        let due = [
            c.engine.next_deadline_ms(),
            c.power.next_deadline_ms(&c.policy()),
            if cfg!(feature = "dongle") {
                c.discovery.next_deadline_ms(&c.policy())
            } else {
                None
            },
            if cfg!(feature = "dongle") {
                c.halves
                    .next_deadline_ms(&c.config.power_policy, c.linked())
            } else {
                None
            },
            #[cfg(feature = "screen")]
            c.screen.pairing.next_deadline_ms(),
        ]
        .into_iter()
        .flatten()
        .min();
        let event = select4(
            EVENTS.receive_timed(),
            USB_STATE.wait(),
            RPC.receive(),
            select(deadline(due), screen_input()),
        )
        .await;
        let t = now();
        let sleep = match event {
            Either4::Fourth(Either::First(())) => {
                #[cfg(feature = "screen")]
                {
                    let open = c.screen.pairing.current();
                    c.screen.pairing.tick(t);
                    c.pairing_given_up(open);
                }
                let out = c.engine.tick(t, c.config);
                c.emit(out, t)
            }
            #[cfg(feature = "screen")]
            Either4::Fourth(Either::Second(input)) => c.screen_input(input, t).await,
            #[cfg(not(feature = "screen"))]
            Either4::Fourth(Either::Second(input)) => match input {},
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
                    let _ = c.discovery.on_activity(t, &c.policy());
                }
                let cmds = c
                    .power
                    .on_host_connected(usb, c.power.ble_connected(), t, &c.policy());
                c.sync_route();
                apply(cmds, c.links, &mut c.ack)
            }
            Either4::Third(call) => c.handle_rpc(call).await,
            Either4::First((t, e)) => match e {
                Event::Local(k) => c.key(SplitHalf::Left, k.row, k.col, k.pressed, t),
                Event::Remote(slot, Remote::KeyEvent { row, col, pressed })
                    if c.links.get(slot as usize) == Some(&true) =>
                {
                    c.key(half(slot), row, col, pressed, t)
                }
                Event::Remote(
                    slot,
                    Remote::KeyBatch {
                        edges,
                        pressed_mask,
                        ..
                    },
                ) if c.links.get(slot as usize) == Some(&true) => {
                    c.keys(slot, &edges, pressed_mask, t)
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
                        BATTERY.sender().send(percent);
                    } else if slot == 0 {
                        c.rpc.status.peripheral_battery_pct = percent;
                        c.rpc.peripheral_battery_mv = millivolts;
                        PERIPHERAL_BATTERY.sender().send(percent);
                    }
                    false
                }
                // Only from a linked half: an answer queued before its link
                // dropped is not one to the handshake now under way.
                Event::Remote(slot, Remote::SleepAck)
                    if c.links.get(slot as usize) == Some(&true) =>
                {
                    c.ack_sleep(slot, t)
                }
                Event::Split(slot, up) => c.split(slot, up, t),
                Event::Host(slot, up) => c.host_link(slot, up, t),
                Event::Paired(slot) => {
                    c.target.replace(slot);
                    c.sync_route();
                    false
                }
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
        c.tier.observe(c.state(), now());
        if sleep {
            break;
        }
        // After the reports are out, so the screen never delays a key.
        #[cfg(feature = "screen")]
        c.publish();
    }
}

/// Why [`peripheral`] returned.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PeripheralExit {
    Sleep,
    Bootloader,
}

/// How long [`Map::recovery_chord`] must be held. A satellite has no
/// USB and no keymap, so without a central this is its only way into the
/// bootloader when the reset button cannot be reached.
const RECOVERY_HOLD_MS: u64 = 5_000;
const RECOVERY_CHORD: u32 = Map::recovery_chord(if cfg!(feature = "left-satellite") {
    SplitHalf::Left
} else {
    SplitHalf::Right
});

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
    let mut recover_at: Option<u64> = None;
    // A key woke this half: the central is on its slow scan if it has been
    // up a while, and a short burst lands in its scan window sooner.
    if crate::panic::woke_from_off() {
        let _ = apply(
            p.burst_advertising(now(), &policy),
            [false; 2],
            &mut [false; 2],
        );
    }
    loop {
        if apply(p.tick(now(), &policy), [false; 2], &mut [false; 2]) {
            break;
        }
        tier.observe(p.state(), now());
        recover_at = (!p.split_connected() && held_mask(&held) == RECOVERY_CHORD)
            .then(|| recover_at.unwrap_or(now() + RECOVERY_HOLD_MS));
        let e = if let Some(e) = deferred.take() {
            e
        } else {
            let due = [
                p.next_deadline_ms(&policy),
                ack_timeout,
                confirm_at,
                recover_at,
            ]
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
                    if recover_at.is_some_and(|t| t <= now()) {
                        return PeripheralExit::Bootloader;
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
        if apply(cmds, [false; 2], &mut [false; 2]) {
            break;
        }
    }
    PeripheralExit::Sleep
}
