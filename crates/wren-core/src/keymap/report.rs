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

/// Bytes in the overflow key bitmap ([`HidReport::overflow`]).
pub const OVERFLOW_REPORT_BYTES: usize = 13;

/// A snapshot of everything the keyboard is currently sending to the host:
/// the 8-byte boot keyboard report, the bitmap of keys that did not fit in
/// it, and the active Consumer page usage.
///
/// The first six held keys travel in the keyboard report. Only the seventh
/// and later keys use the overflow report, so ordinary typing sends nothing
/// extra and a host that knows only the keyboard report still gets six keys.
/// A key stays in the report it was first placed in until it is released.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HidReport {
    /// Modifier bitmask, in [`Modifiers`](wren_protocol::Modifiers) bit
    /// order.
    pub modifiers: u8,
    /// Reserved byte of the boot keyboard report; always 0.
    pub reserved: u8,
    /// Keyboard page usage IDs of the held keys in press order, padded with
    /// 0. Keys that arrive while all six slots are taken go to `overflow`.
    pub keys: [u8; BOOT_REPORT_KEYS],
    /// Held keys beyond the six in `keys`: bit `u % 8` of byte `u / 8` is
    /// Keyboard page usage `u`, for usages below
    /// [`HidReport::OVERFLOW_USAGES`]. Never repeats a usage in `keys`.
    pub overflow: [u8; OVERFLOW_REPORT_BYTES],
    /// Consumer page usage ID of the most recently pressed consumer key that
    /// is still held, or 0.
    pub consumer_usage: u16,
}

impl HidReport {
    /// Size of [`HidReport::keyboard_bytes`].
    pub const KEYBOARD_REPORT_LEN: usize = 2 + BOOT_REPORT_KEYS;

    /// Size of [`HidReport::consumer_bytes`].
    pub const CONSUMER_REPORT_LEN: usize = 2;

    /// Size of [`HidReport::overflow_bytes`].
    pub const OVERFLOW_REPORT_LEN: usize = OVERFLOW_REPORT_BYTES;

    /// Keyboard page usages the overflow bitmap covers: `0x00..=0x67`. A key
    /// with a higher usage can only be reported in one of the six slots.
    pub const OVERFLOW_USAGES: u8 = (OVERFLOW_REPORT_BYTES * 8) as u8;

    /// The report with nothing pressed.
    pub const EMPTY: Self = Self {
        modifiers: 0,
        reserved: 0,
        keys: [0; BOOT_REPORT_KEYS],
        overflow: [0; OVERFLOW_REPORT_BYTES],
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

    /// The overflow report: the key bitmap, lowest usage in the lowest bit of
    /// the first byte.
    pub const fn overflow_bytes(&self) -> [u8; Self::OVERFLOW_REPORT_LEN] {
        self.overflow
    }

    /// `true` if `usage` is down in either the keyboard or the overflow
    /// report. Usage 0 is never down.
    pub fn contains(&self, usage: u8) -> bool {
        usage != 0 && (self.keys.contains(&usage) || self.overflow_contains(usage))
    }

    /// `true` if `usage` is down in the overflow report.
    pub const fn overflow_contains(&self, usage: u8) -> bool {
        usage < Self::OVERFLOW_USAGES
            && self.overflow[(usage / 8) as usize] & (1 << (usage % 8)) != 0
    }

    /// `true` if the overflow keys differ from `previous`, so an overflow
    /// report must be sent.
    pub fn overflow_changed(&self, previous: &Self) -> bool {
        self.overflow != previous.overflow
    }

    /// The next input report that brings a host that was `told` closer to
    /// `self`, and what the host was told once it is sent; `None` when
    /// every report in `enabled` is up to date. Send it, record the new
    /// state, and ask again: at most four sends bring the host to `self`.
    /// A report the host does not take is never returned, so it is never
    /// recorded as told either.
    ///
    /// Modifiers live in the keyboard report, so overflow keys go up before
    /// it and come down after it: a key's own modifiers are then down for as
    /// long as the key is. The order is overflow releases, keyboard,
    /// overflow presses, consumer.
    pub fn next_report(&self, told: &Self, enabled: ReportsEnabled) -> Option<(ReportKind, Self)> {
        let mut next = *told;
        if enabled.overflow {
            let mut released = false;
            for (now, before) in self.overflow.iter().zip(next.overflow.iter_mut()) {
                released |= *before & !now != 0;
                *before &= now;
            }
            if released {
                return Some((ReportKind::Overflow, next));
            }
        }
        if enabled.keyboard && self.keyboard_changed(told) {
            next.modifiers = self.modifiers;
            next.keys = self.keys;
            return Some((ReportKind::Keyboard, next));
        }
        if enabled.overflow && self.overflow_changed(told) {
            next.overflow = self.overflow;
            return Some((ReportKind::Overflow, next));
        }
        if enabled.consumer && self.consumer_changed(told) {
            next.consumer_usage = self.consumer_usage;
            return Some((ReportKind::Consumer, next));
        }
        None
    }

    /// `true` if the keyboard part (modifiers and the six key slots) differs
    /// from `previous`, so a keyboard report must be sent.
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

/// One of the input reports a [`HidReport`] travels in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ReportKind {
    /// [`HidReport::keyboard_bytes`].
    Keyboard,
    /// [`HidReport::overflow_bytes`].
    Overflow,
    /// [`HidReport::consumer_bytes`].
    Consumer,
}

/// The input reports a host takes, for [`HidReport::next_report`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ReportsEnabled {
    /// The keyboard report.
    pub keyboard: bool,
    /// The overflow report.
    pub overflow: bool,
    /// The consumer control report.
    pub consumer: bool,
}

impl ReportsEnabled {
    /// Every report.
    pub const ALL: Self = Self {
        keyboard: true,
        overflow: true,
        consumer: true,
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn with_overflow(usages: &[u8]) -> HidReport {
        let mut report = HidReport::EMPTY;
        for usage in usages {
            report.overflow[usize::from(usage / 8)] |= 1 << (usage % 8);
        }
        report
    }

    #[test]
    fn overflow_bitmap_layout_and_lookup() {
        let report = with_overflow(&[0x04, 0x67]);
        assert_eq!(report.overflow_bytes()[0], 0x10);
        assert_eq!(report.overflow_bytes()[12], 0x80);
        assert!(report.contains(0x04) && report.contains(0x67));
        assert!(!report.contains(0x05));
        assert!(!report.contains(0) && !report.contains(0x68) && !report.contains(0xFF));
        assert!(!report.is_empty());
        assert!(report.overflow_changed(&HidReport::EMPTY));
        assert!(!report.keyboard_changed(&HidReport::EMPTY));
    }

    /// Every report `next_report` sends to bring a host from `told` to
    /// `wanted`, checking that no key goes down while the host has stale
    /// modifiers.
    fn sends(
        wanted: &HidReport,
        told: &HidReport,
        enabled: ReportsEnabled,
    ) -> (std::vec::Vec<ReportKind>, HidReport) {
        let mut host = *told;
        let mut kinds = std::vec::Vec::new();
        while let Some((kind, next)) = wanted.next_report(&host, enabled) {
            assert!(kinds.len() < 4, "{wanted:?} from {told:?}: {kinds:?}");
            for usage in 1..=u8::MAX {
                if next.contains(usage) && !host.contains(usage) {
                    assert!(wanted.contains(usage));
                    assert_eq!(
                        next.modifiers, wanted.modifiers,
                        "{usage:#x} down with stale modifiers: {wanted:?} from {told:?}"
                    );
                }
            }
            if next.consumer_usage != host.consumer_usage && next.consumer_usage != 0 {
                assert_eq!(next.modifiers, wanted.modifiers);
            }
            kinds.push(kind);
            host = next;
        }
        (kinds, host)
    }

    fn keyboard(modifiers: u8, keys: &[u8]) -> HidReport {
        let mut report = HidReport::EMPTY;
        report.modifiers = modifiers;
        report.keys[..keys.len()].copy_from_slice(keys);
        report
    }

    const SIX: [u8; 6] = [0x04, 0x05, 0x06, 0x07, 0x08, 0x09];
    const SHIFT: u8 = 0x02;
    const G: u8 = 0x0A;
    const H: u8 = 0x0B;

    fn six_and_overflow(modifiers: u8, usages: &[u8]) -> HidReport {
        let mut report = with_overflow(usages);
        report.modifiers = modifiers;
        report.keys = SIX;
        report
    }

    #[test]
    fn up_to_six_keys_send_keyboard_then_consumer_as_before() {
        use ReportKind::{Consumer, Keyboard};
        let a = keyboard(0, &[0x04]);
        let mut a_vol = keyboard(SHIFT, &[0x04]);
        a_vol.consumer_usage = 0xE9;
        assert_eq!(
            sends(&a, &HidReport::EMPTY, ReportsEnabled::ALL).0,
            [Keyboard]
        );
        assert_eq!(
            sends(&a_vol, &a, ReportsEnabled::ALL).0,
            [Keyboard, Consumer]
        );
        assert_eq!(
            sends(&HidReport::EMPTY, &a_vol, ReportsEnabled::ALL).0,
            [Keyboard, Consumer]
        );
        let mut vol = HidReport::EMPTY;
        vol.consumer_usage = 0xE9;
        assert_eq!(
            sends(&vol, &HidReport::EMPTY, ReportsEnabled::ALL).0,
            [Consumer]
        );
        assert_eq!(sends(&a, &a, ReportsEnabled::ALL).0, []);
    }

    #[test]
    fn overflow_presses_follow_the_keyboard_report_and_releases_precede_it() {
        use ReportKind::{Keyboard, Overflow};
        let six = six_and_overflow(0, &[]);
        let shift_g = six_and_overflow(SHIFT, &[G]);
        assert_eq!(
            sends(&shift_g, &six, ReportsEnabled::ALL).0,
            [Keyboard, Overflow]
        );
        assert_eq!(
            sends(&six, &shift_g, ReportsEnabled::ALL).0,
            [Overflow, Keyboard]
        );
        // Only the bitmap changes.
        let g = six_and_overflow(0, &[G]);
        assert_eq!(sends(&g, &six, ReportsEnabled::ALL).0, [Overflow]);
        assert_eq!(sends(&six, &g, ReportsEnabled::ALL).0, [Overflow]);
    }

    #[test]
    fn coalesced_release_and_press_send_the_release_before_the_modifiers() {
        use ReportKind::{Keyboard, Overflow};
        // Shift+G was told; G is up and an unmodified H down since.
        let told = six_and_overflow(SHIFT, &[G]);
        let wanted = six_and_overflow(0, &[H]);
        let mut host = told;
        let mut steps = std::vec::Vec::new();
        while let Some((kind, next)) = wanted.next_report(&host, ReportsEnabled::ALL) {
            steps.push((kind, next));
            host = next;
        }
        assert_eq!(
            steps,
            [
                (Overflow, six_and_overflow(SHIFT, &[])),
                (Keyboard, six_and_overflow(0, &[])),
                (Overflow, wanted),
            ]
        );
    }

    #[test]
    fn a_disabled_report_is_never_sent_or_told() {
        let told = six_and_overflow(SHIFT, &[G]);
        let mut wanted = six_and_overflow(0, &[H]);
        wanted.consumer_usage = 0xE9;
        let no_overflow = ReportsEnabled {
            overflow: false,
            ..ReportsEnabled::ALL
        };
        let (kinds, host) = sends(&wanted, &told, no_overflow);
        assert_eq!(kinds, [ReportKind::Keyboard, ReportKind::Consumer]);
        assert_eq!(host.overflow, told.overflow);
        let keyboard_only = ReportsEnabled {
            keyboard: true,
            overflow: false,
            consumer: false,
        };
        assert_eq!(
            sends(&wanted, &told, keyboard_only).0,
            [ReportKind::Keyboard]
        );
    }

    /// A small xorshift, so the test needs no dependencies.
    fn random_state(seed: &mut u32) -> HidReport {
        let mut next = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 17;
            *seed ^= *seed << 5;
            *seed
        };
        let mut report = HidReport::EMPTY;
        report.modifiers = [0, SHIFT, 0x01, 0x03][(next() % 4) as usize];
        report.consumer_usage = [0, 0xE9, 0xEA][(next() % 3) as usize];
        // Few usages, so told and wanted share keys in every combination;
        // the last two are above the bitmap.
        let mut slots = 0;
        for usage in [
            0x04, 0x05, 0x06, 0x07, 0x08, 0x09, G, H, 0x66, 0x67, 0x70, 0x71,
        ] {
            match next() % 3 {
                1 if slots < BOOT_REPORT_KEYS => {
                    report.keys[slots] = usage;
                    slots += 1;
                }
                2 if usage < HidReport::OVERFLOW_USAGES => {
                    report.overflow[usize::from(usage / 8)] |= 1 << (usage % 8);
                }
                _ => {}
            }
        }
        report
    }

    #[test]
    fn random_states_converge_in_four_sends_without_stale_modifiers() {
        let mut seed = 0x2545_F491;
        for _ in 0..20_000 {
            let told = random_state(&mut seed);
            let wanted = random_state(&mut seed);
            let (_, host) = sends(&wanted, &told, ReportsEnabled::ALL);
            assert_eq!(host, wanted);
        }
    }
}
