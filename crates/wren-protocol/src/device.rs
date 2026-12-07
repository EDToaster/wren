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
