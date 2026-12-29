//! [`PowerManager`]: the tiered power management state machine.
//!
//! The manager is pure and tickless. The firmware reports events to it
//! (key activity, link changes, the peripheral's sleep acknowledgement),
//! calls [`PowerManager::tick`] once the time returned by
//! [`PowerManager::next_deadline_ms`] is reached, and carries out the
//! [`PowerCommand`]s each call returns. Nothing needs to run in between.
//!
//! # Tiers
//!
//! The time since the last activity selects the [`PowerState`]:
//!
//! | State | Entered after | Split link subrate |
//! |---|---|---|
//! | `Active` | any activity | 1 |
//! | `ShortIdle` | `short_idle_ms` | `short_idle_subrate` |
//! | `DeepIdle` | `deep_idle_ms` | `deep_idle_subrate` |
//! | `CoordinatedSleep` | `sleep_timeout_ms` | link closed, System OFF |
//!
//! A time of 0 skips its tier. On a dongle these are the dongle's own tiers;
//! the halves' are tracked by [`SatellitePower`](crate::SatellitePower).
//!
//! Activity is a key event on either half, or USB being plugged or
//! unplugged. Only the central commands the subrate, and only while the
//! split link is up.
//!
//! # Coordinated sleep
//!
//! A central with the split link up emits [`PowerCommand::SendSplitSleep`]
//! and waits for [`PowerManager::on_sleep_ack`]. It emits
//! [`PowerCommand::EnterSystemOff`] when the acknowledgement arrives, when
//! the link drops, or after [`sleep_ack_grace_ms`], whichever is first.
//! Entering coordinated sleep also commands subrate 1, so the peripheral
//! hears the command and its acknowledgement goes out without waiting for
//! subrated events.
//! Without a split link `EnterSystemOff` follows immediately. Once
//! `EnterSystemOff` was emitted the manager is finished: it emits nothing
//! more and has no deadline. Waking from System OFF is a reset, so the
//! firmware starts over with a new manager.
//!
//! Sleep on the idle timer is not entered while USB is connected. A
//! peripheral only sleeps on its own timer while it has no split link and has
//! stopped advertising; while linked, it sleeps when the central tells it to,
//! which the firmware forwards as [`PowerManager::request_sleep_now`].
//!
//! # Scan and advertising backoff
//!
//! Looking for a missing peer is bounded: scanning and advertising start
//! [`Fast`](ScanMode::Fast), drop to [`Slow`](ScanMode::Slow) after
//! [`SCAN_FAST_WINDOW_MS`] / [`ADV_FAST_WINDOW_MS`], and stop after a further
//! [`SCAN_SLOW_WINDOW_MS`] / [`ADV_SLOW_WINDOW_MS`]. Activity re-arms
//! advertising from `Fast`. A missing split peer gets only a short low-duty
//! scan after a cooldown, so typing cannot sustain the high-duty scan.
//!
//! [`PowerManager::burst_advertising`] puts a [`Burst`](AdvMode::Burst) of
//! [`ADV_BURST_WINDOW_MS`] in front of `Fast`, for the moments a known peer
//! is most likely listening and someone is waiting: a boot that woke from
//! System OFF, and a host profile that was just selected. Only that call
//! starts a burst. Activity during one neither extends nor repeats it, and
//! activity later, a lost link and the end of a suppression re-arm `Fast`
//! as before, so typing cannot keep the radio at the burst interval.
//!
//! - The central scans while the split link is down, and advertises while
//!   no BLE host is connected.
//! - The peripheral advertises while the split link is down. It never scans
//!   and has no host link.
//!
//! # Several BLE hosts
//!
//! A central that keeps several BLE host profiles connected reports the
//! link of the *active* profile as `ble_connected`, so it only advertises
//! while the active profile is disconnected. Two calls let the firmware
//! steer that advertising:
//!
//! - [`PowerManager::set_adv_suppressed`] keeps advertising off, for a
//!   profile that was disconnected on purpose
//!   ([`SystemEvent::BtDisconnect`](crate::SystemEvent::BtDisconnect)).
//!   While suppressed, neither key activity nor a lost host link starts it.
//! - [`PowerManager::rearm_advertising`] lifts the suppression and starts a
//!   fresh `Fast` window, for a profile that was just selected
//!   ([`SystemEvent::BtSelect`](crate::SystemEvent::BtSelect)).
//!   [`PowerManager::burst_advertising`] does the same with a burst first.
//!
//! Suppression only concerns the central's host advertising. It does not
//! affect scanning for the peripheral, nor the peripheral's advertising.

use heapless::Vec;
use wren_protocol::{LiveStatus, OutputMode, PowerPolicy, PowerState};

/// Lazy time accounting. No wakeup or periodic sampling is needed.
#[derive(Clone, Copy, Debug)]
pub struct PowerResidency {
    active_ms: u32,
    short_idle_ms: u32,
    deep_idle_ms: u32,
    last_state: PowerState,
    last_ms: u64,
}

impl PowerResidency {
    /// Begin accounting at boot or after a reset.
    pub const fn new(state: PowerState, now_ms: u64) -> Self {
        Self {
            active_ms: 0,
            short_idle_ms: 0,
            deep_idle_ms: 0,
            last_state: state,
            last_ms: now_ms,
        }
    }

    /// Charge the elapsed interval to the previous state. Sleep is not an awake tier.
    pub fn on_state_change(&mut self, state: PowerState, now_ms: u64) {
        let delta = u32::try_from(now_ms.saturating_sub(self.last_ms)).unwrap_or(u32::MAX);
        let counter = match self.last_state {
            PowerState::Active => Some(&mut self.active_ms),
            PowerState::ShortIdle => Some(&mut self.short_idle_ms),
            PowerState::DeepIdle => Some(&mut self.deep_idle_ms),
            PowerState::CoordinatedSleep => None,
        };
        if let Some(counter) = counter {
            *counter = counter.saturating_add(delta);
        }
        self.last_state = state;
        self.last_ms = self.last_ms.max(now_ms);
    }

    /// Cumulative active, short-idle and deep-idle milliseconds as of `now_ms`.
    pub fn snapshot(&self, now_ms: u64) -> (u32, u32, u32) {
        let mut current = *self;
        current.on_state_change(self.last_state, now_ms);
        (
            current.active_ms,
            current.short_idle_ms,
            current.deep_idle_ms,
        )
    }
}

/// Shortest wait for the peripheral's sleep acknowledgement, in
/// milliseconds; see [`sleep_ack_grace_ms`].
pub const SLEEP_ACK_GRACE_MS: u64 = 2_500;
/// Longest wait for the peripheral's sleep acknowledgement, in milliseconds.
pub const MAX_SLEEP_ACK_GRACE_MS: u64 = 15_000;

/// How long the central waits for the peripheral's sleep acknowledgement
/// before entering System OFF anyway, in milliseconds.
///
/// A deep-idle split link is heard only every interval x
/// `deep_idle_subrate` x (latency 4 + 1): 1.2 s at a 15 ms interval and
/// subrate 16. The command may wait for such an event, and the subrate 1
/// sent with it takes a few of them to apply, so the grace allows three,
/// within [`SLEEP_ACK_GRACE_MS`]..=[`MAX_SLEEP_ACK_GRACE_MS`].
pub const fn sleep_ack_grace_ms(policy: &PowerPolicy) -> u64 {
    let windows = 3 * 15 * policy.deep_idle_subrate as u64 * 5;
    if windows < SLEEP_ACK_GRACE_MS {
        SLEEP_ACK_GRACE_MS
    } else if windows > MAX_SLEEP_ACK_GRACE_MS {
        MAX_SLEEP_ACK_GRACE_MS
    } else {
        windows
    }
}

/// How long scanning stays [`ScanMode::Fast`] before it drops to
/// [`ScanMode::Slow`], in milliseconds.
pub const SCAN_FAST_WINDOW_MS: u64 = 30_000;

/// How long scanning stays [`ScanMode::Slow`] before it stops, in
/// milliseconds.
pub const SCAN_SLOW_WINDOW_MS: u64 = 300_000;

/// Minimum time with scanning stopped before a keystroke can start a probe.
pub const SCAN_REARM_COOLDOWN_MS: u64 = 300_000;
/// Length of a low-duty probe for an absent split peer.
pub const SCAN_PROBE_WINDOW_MS: u64 = 30_000;

/// How long advertising stays [`AdvMode::Burst`] before it drops to
/// [`AdvMode::Fast`], in milliseconds. Apple's accessory guidelines suggest
/// a 20 ms interval for the first 30 s; a few seconds cover a host that is
/// awake and looking, and cost about 250 advertising events.
pub const ADV_BURST_WINDOW_MS: u64 = 5_000;

/// How long advertising stays [`AdvMode::Fast`] before it drops to
/// [`AdvMode::Slow`], in milliseconds.
pub const ADV_FAST_WINDOW_MS: u64 = 30_000;

/// How long advertising stays [`AdvMode::Slow`] before it stops, in
/// milliseconds.
pub const ADV_SLOW_WINDOW_MS: u64 = 300_000;

/// Most commands a single [`PowerManager`] call returns: every kind of
/// [`PowerCommand`] at most once.
pub const MAX_POWER_COMMANDS: usize = 8;

/// Commands returned by one [`PowerManager`] call, in the order to carry
/// them out.
pub type PowerCommands = Vec<PowerCommand, MAX_POWER_COMMANDS>;

/// How hard the central scans for the peripheral half.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScanMode {
    /// Scan at [`ScanMode::FAST_DUTY_PERCENT`] duty for quick reconnection.
    Fast,
    /// Scan at [`ScanMode::SLOW_DUTY_PERCENT`] duty.
    Slow,
    /// Do not scan.
    #[default]
    Stopped,
}

impl ScanMode {
    /// Suggested scan window as a percentage of the scan interval in
    /// [`ScanMode::Fast`].
    pub const FAST_DUTY_PERCENT: u8 = 20;

    /// Suggested scan window as a percentage of the scan interval in
    /// [`ScanMode::Slow`].
    pub const SLOW_DUTY_PERCENT: u8 = 5;

    /// Suggested scan window as a percentage of the scan interval; 0 when
    /// stopped.
    pub const fn duty_percent(self) -> u8 {
        match self {
            Self::Fast => Self::FAST_DUTY_PERCENT,
            Self::Slow => Self::SLOW_DUTY_PERCENT,
            Self::Stopped => 0,
        }
    }
}

/// How often an unconnected link advertises.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AdvMode {
    /// Advertise every [`AdvMode::BURST_INTERVAL_MS`], for a known peer
    /// that is expected to be listening; see
    /// [`PowerManager::burst_advertising`].
    Burst,
    /// Advertise every [`AdvMode::FAST_INTERVAL_MS`].
    Fast,
    /// Advertise every [`AdvMode::SLOW_INTERVAL_MS`].
    Slow,
    /// Do not advertise.
    #[default]
    Stopped,
}

impl AdvMode {
    /// Suggested advertising interval in [`AdvMode::Burst`], in
    /// milliseconds.
    pub const BURST_INTERVAL_MS: u16 = 20;

    /// Suggested advertising interval in [`AdvMode::Fast`], in milliseconds.
    pub const FAST_INTERVAL_MS: u16 = 100;

    /// Suggested advertising interval in [`AdvMode::Slow`], in milliseconds.
    pub const SLOW_INTERVAL_MS: u16 = 1_000;

    /// Suggested advertising interval in milliseconds, or `None` when
    /// stopped.
    pub const fn interval_ms(self) -> Option<u16> {
        match self {
            Self::Burst => Some(Self::BURST_INTERVAL_MS),
            Self::Fast => Some(Self::FAST_INTERVAL_MS),
            Self::Slow => Some(Self::SLOW_INTERVAL_MS),
            Self::Stopped => None,
        }
    }
}

/// An action for the firmware to carry out on the radio or the MCU.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PowerCommand {
    /// Request this BLE subrate factor on the split link. Central only, and
    /// only emitted while the split link is up.
    SetSplitSubrate(u16),
    /// Set the split link TX power, in dBm. Emitted at startup, on every
    /// split connection and when the policy changes.
    SetSplitTxPower(i8),
    /// Set the host link TX power, in dBm. Central only. Emitted at startup,
    /// on every BLE host connection and when the policy changes.
    SetHostTxPower(i8),
    /// Change how the central scans for the peripheral.
    SetScanDuty(ScanMode),
    /// Change how this half advertises: to BLE hosts on the central, to the
    /// central on the peripheral.
    SetAdvDuty(AdvMode),
    /// Send `SplitCentralCommand::EnterSleep` to the peripheral, then report
    /// its `SleepAck` with [`PowerManager::on_sleep_ack`].
    SendSplitSleep,
    /// Close the links, arm GPIO `SENSE` wake on the matrix and enter
    /// System OFF.
    EnterSystemOff,
    /// Sample the battery voltage and report it.
    SampleBattery,
}

/// The transport HID reports are sent on right now.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActiveTransport {
    /// No usable transport: reports are dropped.
    #[default]
    None,
    /// USB HID.
    Usb,
    /// BLE HID over GATT.
    Ble,
}

/// Picks the transport for HID reports.
///
/// - [`OutputMode::Auto`]: USB if connected, otherwise BLE if connected.
/// - [`OutputMode::Usb`] / [`OutputMode::Ble`]: only that transport, and
///   only if it is connected. There is no fallback to the other one.
pub const fn resolve_output_target(
    mode: OutputMode,
    usb_connected: bool,
    ble_connected: bool,
) -> ActiveTransport {
    match (mode, usb_connected, ble_connected) {
        (OutputMode::Auto | OutputMode::Usb, true, _) => ActiveTransport::Usb,
        (OutputMode::Auto | OutputMode::Ble, _, true) => ActiveTransport::Ble,
        _ => ActiveTransport::None,
    }
}

/// Which half of the split a [`PowerManager`] runs on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PowerRole {
    /// The half that talks to the host and owns the split link parameters.
    Central,
    /// The half that only talks to the central.
    Peripheral,
}

/// Stage of a scan or advertising backoff.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// Advertising only.
    Burst,
    Fast,
    Slow,
    Probe,
    Stopped,
}

impl From<Stage> for ScanMode {
    fn from(stage: Stage) -> Self {
        match stage {
            Stage::Burst | Stage::Fast => Self::Fast,
            Stage::Slow | Stage::Probe => Self::Slow,
            Stage::Stopped => Self::Stopped,
        }
    }
}

impl From<Stage> for AdvMode {
    fn from(stage: Stage) -> Self {
        match stage {
            Stage::Burst => Self::Burst,
            Stage::Fast => Self::Fast,
            Stage::Slow | Stage::Probe => Self::Slow,
            Stage::Stopped => Self::Stopped,
        }
    }
}

/// How long a backoff stays in each stage.
#[derive(Clone, Copy)]
struct Windows {
    burst_ms: u64,
    fast_ms: u64,
    slow_ms: u64,
}

const SCAN_WINDOWS: Windows = Windows {
    burst_ms: 0,
    fast_ms: SCAN_FAST_WINDOW_MS,
    slow_ms: SCAN_SLOW_WINDOW_MS,
};

const ADV_WINDOWS: Windows = Windows {
    burst_ms: ADV_BURST_WINDOW_MS,
    fast_ms: ADV_FAST_WINDOW_MS,
    slow_ms: ADV_SLOW_WINDOW_MS,
};

/// Bounded backoff for scanning or advertising: `Fast`, then `Slow`, then
/// `Stopped`, after an optional `Burst` (advertising only).
#[derive(Clone, Copy, Debug)]
struct Backoff {
    stage: Stage,
    /// When `stage` began.
    since_ms: u64,
    /// Stage the radio was last told to use.
    commanded: Stage,
}

impl Backoff {
    /// A backoff that starts `Fast` at `now_ms`. The radio is assumed idle,
    /// so the first [`Backoff::take_change`] reports `Fast`.
    const fn armed(now_ms: u64) -> Self {
        Self {
            stage: Stage::Fast,
            since_ms: now_ms,
            commanded: Stage::Stopped,
        }
    }

    const fn stopped() -> Self {
        Self {
            stage: Stage::Stopped,
            since_ms: 0,
            commanded: Stage::Stopped,
        }
    }

    /// Starts over from `Fast`.
    fn arm(&mut self, now_ms: u64) {
        self.stage = Stage::Fast;
        self.since_ms = now_ms;
    }

    /// Starts over from `Burst`, which only ever ends in `Fast`.
    fn burst(&mut self, now_ms: u64) {
        self.stage = Stage::Burst;
        self.since_ms = now_ms;
    }

    /// Starts over from `Fast` unless already there or still in `Burst`, so
    /// repeated activity extends neither window.
    fn rearm(&mut self, now_ms: u64) {
        if !matches!(self.stage, Stage::Burst | Stage::Fast) {
            self.arm(now_ms);
        }
    }

    fn stop(&mut self) {
        self.stage = Stage::Stopped;
    }

    /// When the current stage ends.
    fn deadline_ms(&self, windows: Windows) -> Option<u64> {
        let window_ms = match self.stage {
            Stage::Burst => windows.burst_ms,
            Stage::Fast => windows.fast_ms,
            Stage::Slow => windows.slow_ms,
            Stage::Probe => SCAN_PROBE_WINDOW_MS,
            Stage::Stopped => return None,
        };
        Some(self.since_ms.saturating_add(window_ms))
    }

    /// Moves through every stage that has ended by `now_ms`.
    fn advance(&mut self, now_ms: u64, windows: Windows) {
        while let Some(deadline_ms) = self.deadline_ms(windows)
            && deadline_ms <= now_ms
        {
            self.stage = match self.stage {
                Stage::Burst => Stage::Fast,
                Stage::Fast => Stage::Slow,
                Stage::Slow | Stage::Probe | Stage::Stopped => Stage::Stopped,
            };
            self.since_ms = deadline_ms;
        }
    }

    /// The stage to command, if it differs from the last one commanded.
    fn take_change(&mut self) -> Option<Stage> {
        (self.stage != self.commanded).then(|| {
            self.commanded = self.stage;
            self.stage
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Created, but the startup commands were not emitted yet.
    Starting,
    Running,
    /// `SendSplitSleep` was emitted; waiting for the acknowledgement.
    AwaitingSleepAck {
        deadline_ms: u64,
    },
    /// `EnterSystemOff` was emitted.
    Off,
}

/// The power management state machine of one keyboard half. See the
/// [module documentation](self).
#[derive(Clone, Debug)]
pub struct PowerManager {
    role: PowerRole,
    phase: Phase,
    state: PowerState,
    last_activity_ms: u64,
    split_connected: bool,
    usb_connected: bool,
    ble_connected: bool,
    output_mode: OutputMode,
    scan: Backoff,
    adv: Backoff,
    /// The firmware asked for host advertising to stay off; see
    /// [`PowerManager::set_adv_suppressed`].
    adv_suppressed: bool,
    /// Subrate last commanded on the current split connection.
    split_subrate: Option<u16>,
    /// TX powers last commanded.
    split_tx_power_dbm: Option<i8>,
    host_tx_power_dbm: Option<i8>,
    last_battery_ms: Option<u64>,
    /// [`sleep_ack_grace_ms`] for the policy last seen.
    ack_grace_ms: u64,
}

impl PowerManager {
    /// A manager for the given half, created at `now_ms` with no link up
    /// and [`OutputMode::Auto`].
    ///
    /// The first call of any method that returns [`PowerCommands`] also
    /// returns the startup commands: TX powers, scanning and advertising
    /// `Fast`, and a battery sample. [`PowerManager::next_deadline_ms`] asks
    /// for that call right away.
    pub const fn new(role: PowerRole, now_ms: u64) -> Self {
        Self {
            role,
            phase: Phase::Starting,
            state: PowerState::Active,
            last_activity_ms: now_ms,
            split_connected: false,
            usb_connected: false,
            ble_connected: false,
            output_mode: OutputMode::Auto,
            scan: match role {
                PowerRole::Central => Backoff::armed(now_ms),
                PowerRole::Peripheral => Backoff::stopped(),
            },
            adv: Backoff::armed(now_ms),
            adv_suppressed: false,
            split_subrate: None,
            split_tx_power_dbm: None,
            host_tx_power_dbm: None,
            last_battery_ms: None,
            ack_grace_ms: SLEEP_ACK_GRACE_MS,
        }
    }

    /// [`PowerManager::new`] for the central half.
    pub const fn central(now_ms: u64) -> Self {
        Self::new(PowerRole::Central, now_ms)
    }

    /// [`PowerManager::new`] for the peripheral half.
    pub const fn peripheral(now_ms: u64) -> Self {
        Self::new(PowerRole::Peripheral, now_ms)
    }

    /// Emits the startup commands. Identical to [`PowerManager::tick`]; it
    /// exists so the boot sequence reads naturally.
    pub fn start(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        self.tick(now_ms, policy)
    }

    /// Reports a key press or release on either half.
    ///
    /// Returns to [`PowerState::Active`] and resumes advertising. A
    /// stopped split scan can start a bounded probe after its cooldown; the central's host
    /// advertising stays off while it is
    /// [suppressed](PowerManager::set_adv_suppressed). Ignored once sleep
    /// has begun.
    pub fn on_activity(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.is_awake() {
            self.note_activity(now_ms);
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Reports that the split link came up or went down.
    pub fn on_split_connected(
        &mut self,
        connected: bool,
        now_ms: u64,
        policy: &PowerPolicy,
    ) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.phase != Phase::Off && connected != self.split_connected {
            self.split_connected = connected;
            // Parameters belong to a connection; a new one starts over.
            self.split_subrate = None;
            if connected {
                self.split_tx_power_dbm = None;
            }
            if self.is_awake() {
                let peer_search = match self.role {
                    PowerRole::Central => &mut self.scan,
                    PowerRole::Peripheral => &mut self.adv,
                };
                if connected {
                    peer_search.stop();
                } else {
                    peer_search.arm(now_ms);
                }
            } else if !connected {
                // Waiting for the sleep acknowledgement of a peripheral that
                // is gone; nothing left to wait for.
                self.enter_system_off(&mut out);
            }
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Reports the host links: `usb_connected` is `true` while USB is
    /// configured, `ble_connected` while a BLE host is connected.
    ///
    /// On a multi-host central, `ble_connected` reflects whether the
    /// currently selected (active) BLE host profile is connected; other
    /// profiles that stay connected in the background do not count.
    ///
    /// When `ble_connected` becomes `false` the central starts advertising
    /// `Fast`, unless advertising is
    /// [suppressed](PowerManager::set_adv_suppressed). A change of
    /// `usb_connected` counts as activity. On the peripheral this only
    /// records the values.
    pub fn on_host_connected(
        &mut self,
        usb_connected: bool,
        ble_connected: bool,
        now_ms: u64,
        policy: &PowerPolicy,
    ) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.phase != Phase::Off {
            let usb_changed = usb_connected != self.usb_connected;
            let ble_changed = ble_connected != self.ble_connected;
            self.usb_connected = usb_connected;
            self.ble_connected = ble_connected;
            if ble_changed && self.role == PowerRole::Central && self.is_awake() {
                if ble_connected {
                    self.adv.stop();
                    self.host_tx_power_dbm = None;
                } else if !self.adv_suppressed {
                    self.adv.arm(now_ms);
                }
            }
            if usb_changed && self.is_awake() {
                if usb_connected && self.role == PowerRole::Central && !self.split_connected {
                    self.scan.arm(now_ms);
                }
                self.note_activity(now_ms);
            }
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Keeps the central's host advertising off (`suppressed == true`) or
    /// allows it again (`false`).
    ///
    /// Use it on a multi-host central when the active BLE host profile was
    /// disconnected on purpose
    /// ([`SystemEvent::BtDisconnect`](crate::SystemEvent::BtDisconnect)):
    ///
    /// - `true` stops advertising at once. While suppressed, neither
    ///   [`PowerManager::on_activity`] nor a lost host link
    ///   ([`PowerManager::on_host_connected`]) starts it again.
    /// - `false` starts a fresh `Fast` window if no BLE host is connected.
    ///   This happens on every such call, also when advertising was not
    ///   suppressed before, so only call it when something changed.
    ///
    /// The flag is recorded on either half but only acts on the central:
    /// the peripheral's advertising for the central, and the central's scan
    /// for the peripheral, are never suppressed. Nothing is recorded once
    /// [`PowerCommand::EnterSystemOff`] was emitted.
    pub fn set_adv_suppressed(
        &mut self,
        suppressed: bool,
        now_ms: u64,
        policy: &PowerPolicy,
    ) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.phase != Phase::Off {
            self.adv_suppressed = suppressed;
        }
        if self.role == PowerRole::Central && self.is_awake() {
            if suppressed {
                self.adv.stop();
            } else if !self.ble_connected {
                self.adv.arm(now_ms);
            }
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Lifts the [suppression](PowerManager::set_adv_suppressed) and, if no
    /// BLE host is connected, starts the central's host advertising over
    /// with a fresh `Fast` window, even if it had slowed down or stopped.
    ///
    /// Use it on a multi-host central when another BLE host profile becomes
    /// the active one ([`SystemEvent::BtSelect`](crate::SystemEvent::BtSelect)),
    /// after reporting that profile's link with
    /// [`PowerManager::on_host_connected`]: a profile that is not connected
    /// then gets the full advertising window, whatever the backoff of the
    /// previous profile had reached.
    ///
    /// On the peripheral it only lifts the (ineffective) suppression flag.
    pub fn rearm_advertising(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.phase != Phase::Off {
            self.adv_suppressed = false;
        }
        if self.role == PowerRole::Central && self.is_awake() && !self.ble_connected {
            self.adv.arm(now_ms);
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Starts the central's search for an absent split peer over with a
    /// fresh `Fast` window, then the usual backoff, even if it had stopped
    /// and the cooldown before a probe has not passed.
    ///
    /// Use it for a deliberate act of the person at a dongle, such as a
    /// touch on its screen. Keys cannot do it there: they are on the halves
    /// being searched for. Does nothing while the peer is linked.
    pub fn rearm_scan(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.role == PowerRole::Central && self.is_awake() && !self.split_connected {
            self.scan.arm(now_ms);
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Starts advertising over with an [`AdvMode::Burst`] of
    /// [`ADV_BURST_WINDOW_MS`], then the usual `Fast`, `Slow` and `Stopped`
    /// backoff. Like [`PowerManager::rearm_advertising`] it lifts the
    /// [suppression](PowerManager::set_adv_suppressed) first.
    ///
    /// Call it once at boot when the boot woke from System OFF, and on a
    /// multi-host central in place of `rearm_advertising` when a profile was
    /// selected ([`SystemEvent::BtSelect`](crate::SystemEvent::BtSelect)).
    /// Each is one deliberate event, and the burst is bounded, so nothing
    /// can hold the radio at the burst interval. Nothing else starts a
    /// burst: activity during one leaves its end where it was.
    ///
    /// Acts on the central while no BLE host is connected, and on the
    /// peripheral while the split link is down. Whether the burst is worth
    /// its airtime for the peer at hand (a bonded one) is the firmware's
    /// call: it may advertise `Burst` at the `Fast` interval.
    pub fn burst_advertising(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.phase != Phase::Off {
            self.adv_suppressed = false;
        }
        if self.is_awake() && self.adv_wanted() {
            self.adv.burst(now_ms);
        }
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Reports the peripheral's `SleepAck`. Emits
    /// [`PowerCommand::EnterSystemOff`] if the manager was waiting for it.
    pub fn on_sleep_ack(&mut self, now_ms: u64) -> PowerCommands {
        let _ = now_ms;
        let mut out = PowerCommands::new();
        if matches!(self.phase, Phase::AwaitingSleepAck { .. }) {
            self.enter_system_off(&mut out);
        }
        out
    }

    /// Starts coordinated sleep now, regardless of idle time and USB.
    ///
    /// Call it for [`SystemEvent::SleepNow`](crate::SystemEvent::SleepNow)
    /// and, on the peripheral, when the central's `EnterSleep` command
    /// arrives (after sending `SleepAck`).
    pub fn request_sleep_now(&mut self, now_ms: u64) -> PowerCommands {
        let mut out = PowerCommands::new();
        if self.is_awake() {
            self.phase = Phase::Running;
            self.begin_sleep(now_ms, &mut out);
        }
        out
    }

    /// Runs everything that is due at `now_ms`.
    ///
    /// Only needs to be called once [`PowerManager::next_deadline_ms`] is
    /// reached. Calling it early or more often is harmless.
    pub fn tick(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        let mut out = PowerCommands::new();
        self.step(now_ms, policy, &mut out);
        out
    }

    /// Applies a changed [`PowerPolicy`]: re-evaluates the tier and emits
    /// the TX power and subrate commands whose values changed.
    ///
    /// Identical to [`PowerManager::tick`]; it exists so the call site of
    /// `RpcSideEffect::ApplyPowerPolicy` reads naturally.
    pub fn apply_policy(&mut self, now_ms: u64, policy: &PowerPolicy) -> PowerCommands {
        self.tick(now_ms, policy)
    }

    /// When [`PowerManager::tick`] must be called next, or `None` if the
    /// manager is not waiting on a timer.
    ///
    /// Call it again after every other method call and whenever the policy
    /// changes.
    pub fn next_deadline_ms(&self, policy: &PowerPolicy) -> Option<u64> {
        match self.phase {
            Phase::Off => return None,
            Phase::AwaitingSleepAck { deadline_ms } => return Some(deadline_ms),
            Phase::Starting => return Some(self.last_activity_ms),
            Phase::Running => {}
        }
        let idle_for = |ms: u32| self.last_activity_ms.saturating_add(u64::from(ms));
        [
            next_idle_tier_ms(self.state, policy).map(idle_for),
            self.auto_sleep_allowed(policy)
                .then(|| idle_for(policy.sleep_timeout_ms)),
            self.scan.deadline_ms(SCAN_WINDOWS),
            self.adv.deadline_ms(ADV_WINDOWS),
            self.battery_deadline_ms(policy),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Which half this manager runs on.
    pub const fn role(&self) -> PowerRole {
        self.role
    }

    /// The current tier. It stays [`PowerState::CoordinatedSleep`] from the
    /// moment sleep begins.
    pub const fn state(&self) -> PowerState {
        self.state
    }

    /// `true` once sleep has begun: the manager is waiting for the sleep
    /// acknowledgement or has emitted [`PowerCommand::EnterSystemOff`].
    pub const fn is_sleeping(&self) -> bool {
        !self.is_awake()
    }

    /// `true` once [`PowerCommand::EnterSystemOff`] was emitted.
    pub const fn is_off(&self) -> bool {
        matches!(self.phase, Phase::Off)
    }

    /// When the last activity was reported.
    pub const fn last_activity_ms(&self) -> u64 {
        self.last_activity_ms
    }

    /// `true` while the split link is up.
    pub const fn split_connected(&self) -> bool {
        self.split_connected
    }

    /// `true` while USB is connected.
    pub const fn usb_connected(&self) -> bool {
        self.usb_connected
    }

    /// `true` while a BLE host is connected; on a multi-host central, the
    /// active BLE host profile.
    pub const fn ble_connected(&self) -> bool {
        self.ble_connected
    }

    /// The subrate factor last commanded on the split link; 1 while the link
    /// is down and on the peripheral, which does not command it.
    pub const fn split_subrate(&self) -> u16 {
        match self.split_subrate {
            Some(subrate) => subrate,
            None => 1,
        }
    }

    /// How the central is scanning for the peripheral.
    pub fn scan_mode(&self) -> ScanMode {
        self.scan.stage.into()
    }

    /// How this half is advertising.
    pub fn adv_mode(&self) -> AdvMode {
        self.adv.stage.into()
    }

    /// `true` while the firmware asked for host advertising to stay off
    /// with [`PowerManager::set_adv_suppressed`].
    pub const fn adv_suppressed(&self) -> bool {
        self.adv_suppressed
    }

    /// The host output preference.
    pub const fn output_mode(&self) -> OutputMode {
        self.output_mode
    }

    /// Sets the host output preference.
    pub const fn set_output_mode(&mut self, mode: OutputMode) {
        self.output_mode = mode;
    }

    /// Switches the host output preference between USB and BLE and returns
    /// the new one. From [`OutputMode::Auto`] it selects the transport that
    /// is not in use: BLE while USB is active, USB otherwise.
    pub const fn toggle_output_mode(&mut self) -> OutputMode {
        self.output_mode = match self.active_transport() {
            ActiveTransport::Usb => OutputMode::Ble,
            ActiveTransport::Ble => OutputMode::Usb,
            ActiveTransport::None => match self.output_mode {
                OutputMode::Usb => OutputMode::Ble,
                OutputMode::Auto | OutputMode::Ble => OutputMode::Usb,
            },
        };
        self.output_mode
    }

    /// The transport HID reports go to right now; see
    /// [`resolve_output_target`].
    pub const fn active_transport(&self) -> ActiveTransport {
        resolve_output_target(self.output_mode, self.usb_connected, self.ble_connected)
    }

    /// Copies what the manager knows into `status`: power state, output
    /// mode, link states and the split subrate factor.
    pub const fn fill_status(&self, status: &mut LiveStatus) {
        status.power_state = self.state;
        status.output_mode = self.output_mode;
        status.usb_connected = self.usb_connected;
        status.ble_connected = self.ble_connected;
        status.split_connected = self.split_connected;
        status.split_subrate_factor = self.split_subrate();
    }

    const fn is_awake(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Running)
    }

    /// `true` while this half is looking for a peer by advertising.
    const fn adv_wanted(&self) -> bool {
        match self.role {
            PowerRole::Central => !self.ble_connected && !self.adv_suppressed,
            PowerRole::Peripheral => !self.split_connected,
        }
    }

    /// `true` while the idle timer may put this half to sleep.
    fn auto_sleep_allowed(&self, policy: &PowerPolicy) -> bool {
        let role_allows = match self.role {
            PowerRole::Central => true,
            // While linked the central decides. Once the link is lost, keep
            // trying to get it back before giving up.
            PowerRole::Peripheral => !self.split_connected && self.adv.stage == Stage::Stopped,
        };
        policy.sleep_enabled() && !self.usb_connected && role_allows
    }

    /// The tier the idle time calls for.
    fn tier(&self, now_ms: u64, policy: &PowerPolicy) -> PowerState {
        let idle_ms = now_ms.saturating_sub(self.last_activity_ms);
        if self.auto_sleep_allowed(policy) && idle_ms >= u64::from(policy.sleep_timeout_ms) {
            PowerState::CoordinatedSleep
        } else {
            idle_tier(idle_ms, policy)
        }
    }

    fn battery_deadline_ms(&self, policy: &PowerPolicy) -> Option<u64> {
        let interval_ms = u64::from(policy.battery_report_interval_s) * 1_000;
        // An interval of 0 would mean sampling continuously; treat it as off.
        (interval_ms != 0).then(|| {
            self.last_battery_ms
                .map_or(0, |last_ms| last_ms.saturating_add(interval_ms))
        })
    }

    fn note_activity(&mut self, now_ms: u64) {
        self.last_activity_ms = self.last_activity_ms.max(now_ms);
        if self.role == PowerRole::Central && !self.split_connected {
            self.scan.advance(now_ms, SCAN_WINDOWS);
            if self.scan.stage == Stage::Stopped
                && now_ms.saturating_sub(self.scan.since_ms) >= SCAN_REARM_COOLDOWN_MS
            {
                self.scan.stage = Stage::Probe;
                self.scan.since_ms = now_ms;
            }
        }
        if self.adv_wanted() {
            self.adv.rearm(now_ms);
        }
    }

    /// Brings the state up to date with `now_ms` and emits what changed.
    fn step(&mut self, now_ms: u64, policy: &PowerPolicy, out: &mut PowerCommands) {
        match self.phase {
            Phase::Off => return,
            Phase::AwaitingSleepAck { deadline_ms } => {
                if now_ms >= deadline_ms {
                    self.enter_system_off(out);
                }
                return;
            }
            Phase::Starting => self.phase = Phase::Running,
            Phase::Running => {}
        }
        self.ack_grace_ms = sleep_ack_grace_ms(policy);

        self.scan.advance(now_ms, SCAN_WINDOWS);
        self.adv.advance(now_ms, ADV_WINDOWS);

        let tier = self.tier(now_ms, policy);
        if tier == PowerState::CoordinatedSleep {
            self.begin_sleep(now_ms, out);
            return;
        }
        self.state = tier;

        if self.split_tx_power_dbm != Some(policy.split_tx_power_dbm) {
            self.split_tx_power_dbm = Some(policy.split_tx_power_dbm);
            push(
                out,
                PowerCommand::SetSplitTxPower(policy.split_tx_power_dbm),
            );
        }
        if self.role == PowerRole::Central
            && self.host_tx_power_dbm != Some(policy.host_tx_power_dbm)
        {
            self.host_tx_power_dbm = Some(policy.host_tx_power_dbm);
            push(out, PowerCommand::SetHostTxPower(policy.host_tx_power_dbm));
        }
        self.emit_radio_duty(out);
        if self.role == PowerRole::Central && self.split_connected {
            let subrate = tier_subrate(tier, policy);
            if self.split_subrate != Some(subrate) {
                self.split_subrate = Some(subrate);
                push(out, PowerCommand::SetSplitSubrate(subrate));
            }
        }
        if self
            .battery_deadline_ms(policy)
            .is_some_and(|deadline_ms| deadline_ms <= now_ms)
        {
            self.last_battery_ms = Some(now_ms);
            push(out, PowerCommand::SampleBattery);
        }
    }

    /// Emits the scan and advertising modes that changed.
    fn emit_radio_duty(&mut self, out: &mut PowerCommands) {
        if let Some(stage) = self.scan.take_change() {
            push(out, PowerCommand::SetScanDuty(stage.into()));
        }
        if let Some(stage) = self.adv.take_change() {
            push(out, PowerCommand::SetAdvDuty(stage.into()));
        }
    }

    fn begin_sleep(&mut self, now_ms: u64, out: &mut PowerCommands) {
        self.state = PowerState::CoordinatedSleep;
        self.scan.stop();
        self.adv.stop();
        self.emit_radio_duty(out);
        if self.role == PowerRole::Central && self.split_connected {
            self.phase = Phase::AwaitingSleepAck {
                deadline_ms: now_ms.saturating_add(self.ack_grace_ms),
            };
            // Wake the link first: the peripheral must hear the command and
            // answer it.
            if self.split_subrate != Some(1) {
                self.split_subrate = Some(1);
                push(out, PowerCommand::SetSplitSubrate(1));
            }
            push(out, PowerCommand::SendSplitSleep);
        } else {
            self.enter_system_off(out);
        }
    }

    fn enter_system_off(&mut self, out: &mut PowerCommands) {
        self.phase = Phase::Off;
        push(out, PowerCommand::EnterSystemOff);
    }
}

/// The tier short of sleep that `idle_ms` without activity calls for.
pub(crate) fn idle_tier(idle_ms: u64, policy: &PowerPolicy) -> PowerState {
    let reached = |ms: u32| ms != 0 && idle_ms >= u64::from(ms);
    if reached(policy.deep_idle_ms) {
        PowerState::DeepIdle
    } else if reached(policy.short_idle_ms) {
        PowerState::ShortIdle
    } else {
        PowerState::Active
    }
}

/// The idle time at which the next enabled tier short of sleep follows
/// `state`.
pub(crate) fn next_idle_tier_ms(state: PowerState, policy: &PowerPolicy) -> Option<u32> {
    let enabled = |ms: u32| (ms != 0).then_some(ms);
    match state {
        PowerState::Active => enabled(policy.short_idle_ms).or(enabled(policy.deep_idle_ms)),
        PowerState::ShortIdle => enabled(policy.deep_idle_ms),
        PowerState::DeepIdle | PowerState::CoordinatedSleep => None,
    }
}

/// The split link subrate factor `policy` sets for `state`.
pub(crate) const fn tier_subrate(state: PowerState, policy: &PowerPolicy) -> u16 {
    match state {
        PowerState::ShortIdle => policy.short_idle_subrate,
        PowerState::DeepIdle => policy.deep_idle_subrate,
        PowerState::Active | PowerState::CoordinatedSleep => 1,
    }
}

fn push(out: &mut PowerCommands, command: PowerCommand) {
    // Cannot overflow: a call emits each kind of command at most once.
    let pushed = out.push(command);
    debug_assert!(pushed.is_ok(), "more commands than MAX_POWER_COMMANDS");
}

#[cfg(test)]
mod tests;
