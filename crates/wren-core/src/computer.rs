//! The computer that gets the keys, and the one place that decides when it
//! changes.

use wren_protocol::{MAX_BT_PROFILES, OutputMode};

use crate::keymap::{HidReport, KeymapEngine};

/// A computer the keys can go to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Computer {
    /// The USB host.
    Usb,
    /// The computer on Bluetooth profile `profile`. `pairing` tells it from
    /// the computers paired there before it.
    Bluetooth {
        /// The profile.
        profile: u8,
        /// Wrapping count of the times the profile's computer was replaced.
        pairing: u8,
    },
}

/// Follows the computer that gets the keys and lets go of the keys held
/// whenever it changes ([`KeymapEngine::leave_host`]).
///
/// Whatever moves the keys, a choice of output, USB coming or going, a
/// switch of profile or a new pairing, ends in [`KeyTarget::follow`], so
/// the keys are let go only when the computer that gets them really
/// changes.
#[derive(Clone, Debug, Default)]
pub struct KeyTarget {
    /// The computer the keys held are for.
    current: Option<Computer>,
    /// No computer can get the keys; the keys held for `current` when that
    /// began are [marked](KeymapEngine::mark_held).
    gap: bool,
    pairings: [u8; MAX_BT_PROFILES],
}

impl KeyTarget {
    /// No computer followed yet.
    pub const fn new() -> Self {
        Self {
            current: None,
            gap: false,
            pairings: [0; MAX_BT_PROFILES],
        }
    }

    /// The computer that gets the keys: the USB host in
    /// [`OutputMode::Usb`], the active profile's computer in
    /// [`OutputMode::Ble`], even while either is away. In
    /// [`OutputMode::Auto`], whichever of them is connected, USB first, or
    /// `None` if neither is.
    pub fn chosen(
        &self,
        mode: OutputMode,
        usb_connected: bool,
        ble_connected: bool,
        profile: u8,
    ) -> Option<Computer> {
        match mode {
            OutputMode::Usb => Some(Computer::Usb),
            OutputMode::Auto if usb_connected => Some(Computer::Usb),
            OutputMode::Auto if !ble_connected => None,
            _ => Some(self.bluetooth(profile)),
        }
    }

    fn bluetooth(&self, profile: u8) -> Computer {
        Computer::Bluetooth {
            profile,
            pairing: self
                .pairings
                .get(usize::from(profile))
                .copied()
                .unwrap_or(0),
        }
    }

    /// Notes that `profile` is getting a new computer, or has got one: the
    /// computer it had no longer counts as the same. [`KeyTarget::follow`]
    /// lets go of the keys if that profile gets them.
    pub fn replace(&mut self, profile: u8) {
        if let Some(n) = self.pairings.get_mut(usize::from(profile)) {
            *n = n.wrapping_add(1);
        }
    }

    /// Makes the [chosen](KeyTarget::chosen) computer the one that gets the
    /// keys. If that is another computer than before, lets go of the keys
    /// held and returns the empty report for the computer left, if it had
    /// anything down.
    ///
    /// While none is chosen, the keys held stay held for the computer they
    /// were for, in case it comes back. If another one comes instead, only
    /// those keys are let go: keys first pressed in between are for it.
    pub fn follow(
        &mut self,
        engine: &mut KeymapEngine,
        mode: OutputMode,
        usb_connected: bool,
        ble_connected: bool,
        profile: u8,
    ) -> Option<HidReport> {
        let Some(next) = self.chosen(mode, usb_connected, ble_connected, profile) else {
            let current = self.current?;
            if !self.gap {
                self.gap = true;
                engine.mark_held();
            }
            // Still the computer Auto would pick if it came back.
            if current == Computer::Usb || current == self.bluetooth(profile) {
                return None;
            }
            self.current = None;
            self.gap = false;
            return engine.leave_keys(engine.marked());
        };
        let keys = if core::mem::take(&mut self.gap) {
            engine.marked()
        } else {
            u64::MAX
        };
        let left = self.current.replace(next).is_some_and(|c| c != next);
        if left { engine.leave_keys(keys) } else { None }
    }
}

#[cfg(test)]
mod tests;
