//! What the keymap engine produces: HID reports and system events.

use heapless::Vec;
use wren_protocol::{Component, MAX_COMBO_KEYS};

use super::MAX_CAPTURED_EVENTS;

/// Most HID reports one engine step can return.
///
/// A step normally produces one or two reports. Resolving a hold-tap replays
/// the keys typed while it was undecided, which is where longer sequences
/// come from. Each key event produces at most two, and one step can apply the
/// undecided hold-tap, the captured events, the pending combo keys and the
/// new event. If a step ever produced more, the newest report would replace the
/// last stored one, so the final report always reflects the true key state
/// and no key can stick.
pub const MAX_OUTPUT_REPORTS: usize = 2 * (1 + MAX_CAPTURED_EVENTS + MAX_COMBO_KEYS + 1);

/// Most system events one engine step can return; later ones are dropped.
pub const MAX_SYSTEM_EVENTS: usize = 8;

/// Keys a boot keyboard report can carry besides the modifiers.
pub const BOOT_REPORT_KEYS: usize = 6;

/// A snapshot of everything the keyboard is currently sending to the host:
/// the 8-byte boot keyboard report plus the active Consumer page usage.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HidReport {
    /// Modifier bitmask, in [`Modifiers`](wren_protocol::Modifiers) bit
    /// order.
    pub modifiers: u8,
    /// Reserved byte of the boot keyboard report; always 0.
    pub reserved: u8,
    /// Keyboard page usage IDs of the held keys in press order, padded with
    /// 0. If more than six keys are held the oldest six are reported.
    pub keys: [u8; BOOT_REPORT_KEYS],
    /// Consumer page usage ID of the most recently pressed consumer key that
    /// is still held, or 0.
    pub consumer_usage: u16,
}

impl HidReport {
    /// Size of [`HidReport::keyboard_bytes`].
    pub const KEYBOARD_REPORT_LEN: usize = 2 + BOOT_REPORT_KEYS;

    /// Size of [`HidReport::consumer_bytes`].
    pub const CONSUMER_REPORT_LEN: usize = 2;

    /// The report with nothing pressed.
    pub const EMPTY: Self = Self {
        modifiers: 0,
        reserved: 0,
        keys: [0; BOOT_REPORT_KEYS],
        consumer_usage: 0,
    };

    /// The 8-byte boot keyboard report: modifiers, reserved, six key usages.
    pub const fn keyboard_bytes(&self) -> [u8; Self::KEYBOARD_REPORT_LEN] {
        let k = &self.keys;
        [
            self.modifiers,
            self.reserved,
            k[0],
            k[1],
            k[2],
            k[3],
            k[4],
            k[5],
        ]
    }

    /// The consumer control report: the 16-bit usage ID, little endian.
    pub const fn consumer_bytes(&self) -> [u8; Self::CONSUMER_REPORT_LEN] {
        self.consumer_usage.to_le_bytes()
    }

    /// `true` if the keyboard part (modifiers and keys) differs from
    /// `previous`, so a keyboard report must be sent.
    pub fn keyboard_changed(&self, previous: &Self) -> bool {
        self.modifiers != previous.modifiers || self.keys != previous.keys
    }

    /// `true` if the consumer usage differs from `previous`, so a consumer
    /// control report must be sent.
    pub const fn consumer_changed(&self, previous: &Self) -> bool {
        self.consumer_usage != previous.consumer_usage
    }

    /// `true` if nothing is pressed.
    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }
}

/// A non-HID action for the firmware to carry out.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SystemEvent {
    /// Switch the active BLE host profile (`0..4`).
    BtSelect(u8),
    /// Clear the bond of the currently selected BLE host profile.
    BtClear,
    /// Toggle the USB versus BLE host output preference.
    OutputToggle,
    /// Reboot this board into the UF2 bootloader; `None` is the one running
    /// the engine.
    Bootloader(Option<Component>),
    /// Enter coordinated deep sleep now
    /// ([`PowerManager::request_sleep_now`](crate::PowerManager::request_sleep_now)).
    SleepNow,
    /// Disconnect the given BLE host profile (`0..4`) without clearing its
    /// bond.
    BtDisconnect(u8),
}

/// Everything one [`KeymapEngine`](crate::KeymapEngine) step produced.
#[derive(Clone, PartialEq, Eq, Debug)]
#[must_use = "engine outputs hold the HID reports and system events to send"]
pub struct EngineOutputs {
    /// HID report snapshots to send to the host, oldest first. Each differs
    /// from the one before it; send every one, in order.
    pub reports: Vec<HidReport, MAX_OUTPUT_REPORTS>,
    /// System events to carry out, oldest first.
    pub system_events: Vec<SystemEvent, MAX_SYSTEM_EVENTS>,
    /// Layers active after this step; bit `L` set means layer `L` is active.
    /// Bit 0 is always set.
    pub active_layer_mask: u8,
}

impl EngineOutputs {
    pub(super) const fn new() -> Self {
        Self {
            reports: Vec::new(),
            system_events: Vec::new(),
            active_layer_mask: 1,
        }
    }

    /// `true` if the step produced neither a report nor a system event.
    pub fn is_empty(&self) -> bool {
        self.reports.is_empty() && self.system_events.is_empty()
    }

    /// The last report of this step, which is the state the host ends up
    /// in, or `None` if the step produced no report.
    pub fn last_report(&self) -> Option<&HidReport> {
        self.reports.last()
    }

    pub(super) fn push_report(&mut self, report: HidReport) {
        if let Err(report) = self.reports.push(report)
            && let Some(last) = self.reports.last_mut()
        {
            // Full: keep the newest state rather than a stale one.
            *last = report;
        }
    }

    pub(super) fn push_system_event(&mut self, event: SystemEvent) {
        // A full queue drops the event; eight system keys in one step do not
        // happen in practice.
        let _ = self.system_events.push(event);
    }
}
