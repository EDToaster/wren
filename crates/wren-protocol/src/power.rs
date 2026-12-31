//! Power policy, power states and host output selection.

use serde::{Deserialize, Serialize};

/// Runtime-editable power management parameters.
///
/// With a dongle, the idle tiers are those of the two halves; the dongle has
/// its own in [`DonglePower`].
///
/// [`PowerPolicy::default`] returns the defaults documented in
/// `docs/protocol.md`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PowerPolicy {
    /// Idle time before entering [`PowerState::ShortIdle`], in milliseconds.
    /// `0` skips the tier.
    pub short_idle_ms: u32,
    /// Idle time before entering [`PowerState::DeepIdle`], in milliseconds.
    /// `0` skips the tier.
    pub deep_idle_ms: u32,
    /// Idle time before entering [`PowerState::CoordinatedSleep`], in
    /// milliseconds. `0` disables sleep.
    pub sleep_timeout_ms: u32,
    /// Split link BLE subrate factor in [`PowerState::ShortIdle`].
    pub short_idle_subrate: u16,
    /// Split link BLE subrate factor in [`PowerState::DeepIdle`].
    pub deep_idle_subrate: u16,
    /// Split link TX power, in dBm.
    pub split_tx_power_dbm: i8,
    /// Host link TX power, in dBm.
    pub host_tx_power_dbm: i8,
    /// Interval between battery reports, in seconds.
    pub battery_report_interval_s: u16,
    /// Debounce time for key presses, in milliseconds.
    pub debounce_press_ms: u8,
    /// Debounce time for key releases, in milliseconds.
    pub debounce_release_ms: u8,
}

impl PowerPolicy {
    /// The documented factory defaults.
    pub const DEFAULT: Self = Self {
        short_idle_ms: 60_000,
        deep_idle_ms: 300_000,
        sleep_timeout_ms: 7_200_000,
        short_idle_subrate: 4,
        deep_idle_subrate: 16,
        split_tx_power_dbm: -4,
        host_tx_power_dbm: 0,
        battery_report_interval_s: 300,
        debounce_press_ms: 1,
        debounce_release_ms: 10,
    };

    /// `false` when `sleep_timeout_ms` is `0`, which disables coordinated
    /// sleep.
    pub const fn sleep_enabled(&self) -> bool {
        self.sleep_timeout_ms != 0
    }
}

impl Default for PowerPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The idle tiers of the dongle itself, apart from those of the halves.
///
/// The fields mean the same as in [`PowerPolicy`], and `0` in a time skips
/// that tier. By default all are off: a dongle is plugged in, so it stays
/// ready for the halves.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DonglePower {
    /// Idle time before the dongle enters [`PowerState::ShortIdle`], in
    /// milliseconds.
    pub short_idle_ms: u32,
    /// Idle time before the dongle enters [`PowerState::DeepIdle`], in
    /// milliseconds.
    pub deep_idle_ms: u32,
    /// Idle time before the dongle turns off, in milliseconds.
    pub sleep_timeout_ms: u32,
    /// The dongle serves every n-th connection event in
    /// [`PowerState::ShortIdle`].
    pub short_idle_subrate: u16,
    /// The dongle serves every n-th connection event in
    /// [`PowerState::DeepIdle`].
    pub deep_idle_subrate: u16,
}

impl DonglePower {
    /// Always on.
    pub const DEFAULT: Self = Self {
        short_idle_ms: 0,
        deep_idle_ms: 0,
        sleep_timeout_ms: 0,
        short_idle_subrate: 4,
        deep_idle_subrate: 16,
    };

    /// The policy the dongle itself follows: its own tiers, and the rest of
    /// `policy`.
    pub const fn over(&self, policy: &PowerPolicy) -> PowerPolicy {
        PowerPolicy {
            short_idle_ms: self.short_idle_ms,
            deep_idle_ms: self.deep_idle_ms,
            sleep_timeout_ms: self.sleep_timeout_ms,
            short_idle_subrate: self.short_idle_subrate,
            deep_idle_subrate: self.deep_idle_subrate,
            ..*policy
        }
    }
}

impl Default for DonglePower {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Tier of the power management state machine.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PowerState {
    /// `0`: keys were pressed recently.
    #[default]
    Active,
    /// `1`: idle for `short_idle_ms`.
    ShortIdle,
    /// `2`: idle for `deep_idle_ms`.
    DeepIdle,
    /// `3`: both halves are entering System OFF.
    CoordinatedSleep,
}

/// Which host transport receives HID reports.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OutputMode {
    /// `0`: USB when VBUS is connected, otherwise BLE.
    #[default]
    Auto,
    /// `1`: always USB.
    Usb,
    /// `2`: always BLE.
    Ble,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_matches_protocol_doc() {
        let policy = PowerPolicy::default();
        assert_eq!(policy.short_idle_ms, 60_000);
        assert_eq!(policy.deep_idle_ms, 300_000);
        assert_eq!(policy.sleep_timeout_ms, 7_200_000);
        assert_eq!(policy.short_idle_subrate, 4);
        assert_eq!(policy.deep_idle_subrate, 16);
        assert_eq!(policy.split_tx_power_dbm, -4);
        assert_eq!(policy.host_tx_power_dbm, 0);
        assert_eq!(policy.battery_report_interval_s, 300);
        assert_eq!(policy.debounce_press_ms, 1);
        assert_eq!(policy.debounce_release_ms, 10);
        assert_eq!(policy, PowerPolicy::DEFAULT);
    }

    #[test]
    fn zero_sleep_timeout_disables_sleep() {
        assert!(PowerPolicy::DEFAULT.sleep_enabled());
        let never_sleep = PowerPolicy {
            sleep_timeout_ms: 0,
            ..PowerPolicy::DEFAULT
        };
        assert!(!never_sleep.sleep_enabled());
    }

    #[test]
    fn a_dongle_is_always_on_by_default() {
        let own = DonglePower::DEFAULT.over(&PowerPolicy::DEFAULT);
        assert_eq!(
            (own.short_idle_ms, own.deep_idle_ms, own.sleep_timeout_ms),
            (0, 0, 0)
        );
        assert_eq!(
            own.split_tx_power_dbm,
            PowerPolicy::DEFAULT.split_tx_power_dbm
        );
        assert_eq!(
            own.debounce_release_ms,
            PowerPolicy::DEFAULT.debounce_release_ms
        );
    }

    #[test]
    fn enum_defaults() {
        assert_eq!(PowerState::default(), PowerState::Active);
        assert_eq!(OutputMode::default(), OutputMode::Auto);
    }
}
