//! Read-only device identity and live status reported to the configurator.

use serde::{Deserialize, Serialize};

use crate::power::{OutputMode, PowerState};

/// Battery percentage reported when the level is not known yet.
pub const BATTERY_UNKNOWN: u8 = 255;

/// Static description of the connected keyboard.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DeviceInfo {
    /// [`PROTOCOL_VERSION`](crate::constants::PROTOCOL_VERSION) the firmware
    /// was built against.
    pub protocol_version: u16,
    /// Firmware major version.
    pub firmware_major: u8,
    /// Firmware minor version.
    pub firmware_minor: u8,
    /// Firmware patch version.
    pub firmware_patch: u8,
    /// Key positions per layer (42 for Corne).
    pub key_count: u8,
    /// Number of layers (at most 8).
    pub layer_count: u8,
    /// Number of hold-tap profile slots (at most 8).
    pub hold_tap_profile_count: u8,
    /// Number of combo slots (at most 16).
    pub combo_count: u8,
    /// `true` if the firmware was built with the internal RC low-frequency
    /// clock (`rc-clock` feature).
    pub has_rc_clock: bool,
}

/// Snapshot of the keyboard's runtime state.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LiveStatus {
    /// Current power management tier.
    pub power_state: PowerState,
    /// Host output preference.
    pub output_mode: OutputMode,
    /// `true` if USB is connected and configured.
    pub usb_connected: bool,
    /// `true` if a BLE host is connected.
    pub ble_connected: bool,
    /// Selected BLE host profile (`0..4`).
    pub active_bt_profile: u8,
    /// `true` if the split link to the peripheral half is up.
    pub split_connected: bool,
    /// Bit `L` set: layer `L` is active.
    pub active_layer_mask: u8,
    /// Left (central) half battery, `0..=100`, or [`BATTERY_UNKNOWN`]. On a
    /// dongle this is the left satellite's level.
    pub central_battery_pct: u8,
    /// Right (peripheral) half battery, `0..=100`, or [`BATTERY_UNKNOWN`].
    pub peripheral_battery_pct: u8,
    /// Currently active BLE subrate factor on the split link.
    pub split_subrate_factor: u16,
    /// `true` if the RAM config has changes not yet saved to flash.
    pub config_dirty: bool,
}

/// One board of the keyboard that runs its own firmware image.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Component {
    /// `0`: the USB dongle.
    Dongle,
    /// `1`: the left half.
    Left,
    /// `2`: the right half.
    Right,
}

/// Which boards can be reached right now.
///
/// Left and right come from the firmware image each half runs, not from the
/// board itself.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Components {
    /// The board answering the request: the dongle, or the left half on a
    /// keyboard without one.
    pub local: Component,
    /// `true` if the left half is `local` or its split link is up.
    pub left: bool,
    /// `true` if the right half's split link is up.
    pub right: bool,
}

impl Components {
    /// `true` if `component` is part of this keyboard and reachable.
    pub const fn contains(&self, component: Component) -> bool {
        match component {
            Component::Dongle => matches!(self.local, Component::Dongle),
            Component::Left => self.left,
            Component::Right => self.right,
        }
    }
}

/// Host parameter-negotiation status.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ParamTuneState {
    /// Disconnected or not started.
    #[default]
    Idle,
    /// Negotiation in progress.
    Negotiating,
    /// Interval at most 15 ms, with nonzero peripheral latency.
    Optimal,
    /// Interval at most 15 ms, but no peripheral latency.
    IntervalOnlyNoLatency,
    /// The host kept an interval above 15 ms after all fallback rungs.
    HostSlowOverride,
}

/// Controller-reported PHY; zero represents no observation.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BlePhy {
    /// Not observed.
    #[default]
    Unknown,
    /// LE 1M.
    Le1M,
    /// LE 2M.
    Le2M,
    /// LE Coded.
    LeCoded,
}

/// Controller-observed state of one BLE host connection slot.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HostLinkDiag {
    /// Whether this slot has a connection.
    pub connected: bool,
    /// Negotiated connection interval in microseconds (zero if disconnected).
    pub conn_interval_us: u32,
    /// Negotiated peripheral latency in connection events.
    pub peripheral_latency: u16,
    /// Negotiated supervision timeout in milliseconds.
    pub supervision_timeout_ms: u16,
    /// Negotiated TX PHY.
    pub tx_phy: BlePhy,
    /// Negotiated RX PHY.
    pub rx_phy: BlePhy,
    /// Negotiated ATT MTU in bytes.
    pub att_mtu: u16,
    /// Parameter negotiation status.
    pub tune_state: ParamTuneState,
    /// Last rung attempted: 0 none, 1 7.5–15 ms, 2 11.25–15 ms, 3 15–15 ms.
    pub tune_rung: u8,
}

/// Controller-observed state of the split link (primary satellite on dongle).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SplitLinkDiag {
    /// Whether the split is connected.
    pub connected: bool,
    /// Negotiated base connection interval in microseconds.
    pub conn_interval_us: u32,
    /// Negotiated peripheral latency in connection events.
    pub peripheral_latency: u16,
    /// Negotiated supervision timeout in milliseconds.
    pub supervision_timeout_ms: u16,
    /// Current observed subrate factor.
    pub subrate_factor: u16,
    /// Current observed number of continuation events.
    pub subrate_continuation: u16,
    /// Negotiated TX PHY.
    pub tx_phy: BlePhy,
    /// Negotiated RX PHY.
    pub rx_phy: BlePhy,
    /// Negotiated ATT MTU in bytes.
    pub att_mtu: u16,
    /// Subrate retries/reconciliations since boot.
    pub subrate_retries: u16,
    /// Detected split batch sequence gaps since boot.
    pub seq_gaps: u16,
}

/// Live link, HID queue, and power-residency diagnostics.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LinkDiagnostics {
    /// Currently selected host slot (0..4).
    pub active_slot: u8,
    /// Observed host slots in slot order.
    pub hosts: [HostLinkDiag; 4],
    /// Observed split state.
    pub split: SplitLinkDiag,
    /// Highest observed host HID queue depth.
    pub hid_queue_peak: u16,
    /// Reports dropped due to queue overflow (saturating).
    pub hid_queue_drops: u16,
    /// BLE HID notifications successfully submitted (wrapping).
    pub hid_reports_sent: u32,
    /// Transient BLE notification errors recovered without disconnecting.
    pub ble_notify_errors: u16,
    /// Longest observed notification submission time in microseconds.
    pub max_notify_us: u32,
    /// Split key transitions received since boot (wrapping).
    pub split_events_rx: u32,
    /// Split batches received since boot (wrapping).
    pub split_batches_rx: u32,
    /// Milliseconds in the active power tier (saturating).
    pub active_ms: u32,
    /// Milliseconds in short idle (saturating).
    pub short_idle_ms: u32,
    /// Milliseconds in deep idle (saturating).
    pub deep_idle_ms: u32,
    /// Matrix wake events since boot (saturating).
    pub matrix_wakes: u32,
}

/// How the first host link of a boot came about.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ReconnectPath {
    /// No host link yet.
    #[default]
    None,
    /// The host answered undirected advertising.
    Undirected,
    /// The host answered directed advertising.
    Directed,
}

/// What became of the first directed advertisement of a boot.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DirectedOutcome {
    /// None was sent: no wake or profile switch, or no eligible bonded host.
    #[default]
    NotAttempted,
    /// The host connected to it.
    Connected,
    /// It ran its 1.28 s without an answer.
    TimedOut,
    /// The controller would not start it.
    Refused,
    /// It was stopped early: the profile, the advertising mode or the
    /// slot changed.
    Cancelled,
}

/// How fast this boot reached a host, for measuring reconnection after a
/// wake. Times are milliseconds since the firmware's clock started, shortly
/// after reset; 0 means it has not happened yet this boot. Each records
/// the first occurrence only.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ReconnectDiagnostics {
    /// This boot was a key waking the keyboard from System OFF.
    pub woke_from_off: bool,
    /// Host advertising used the 20 ms burst interval this boot.
    pub burst: bool,
    /// The first directed advertisement of this boot.
    pub directed: DirectedOutcome,
    /// Host advertising first started.
    pub adv_start_ms: u32,
    /// The first host link was accepted for a profile.
    pub connect_ms: u32,
    /// A host link was first encrypted with its profile's bond (or paired).
    pub trusted_ms: u32,
    /// How the first host link came about.
    pub path: ReconnectPath,
    /// Profile slot of the first host link.
    pub slot: u8,
}
