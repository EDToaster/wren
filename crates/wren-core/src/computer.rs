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
    current: Option<Computer>,
    pairings: [u8; MAX_BT_PROFILES],
}

impl KeyTarget {
    /// No computer followed yet.
    pub const fn new() -> Self {
        Self {
            current: None,
            pairings: [0; MAX_BT_PROFILES],
        }
    }

    /// The computer that gets the keys: the USB host in
    /// [`OutputMode::Usb`], and in [`OutputMode::Auto`] while USB is
    /// connected; otherwise the computer of the active profile, even while
    /// it is away.
    pub fn chosen(&self, mode: OutputMode, usb_connected: bool, profile: u8) -> Computer {
        match (mode, usb_connected) {
            (OutputMode::Usb, _) | (OutputMode::Auto, true) => Computer::Usb,
            _ => Computer::Bluetooth {
                profile,
                pairing: self
                    .pairings
                    .get(usize::from(profile))
                    .copied()
                    .unwrap_or(0),
            },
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
    pub fn follow(
        &mut self,
        engine: &mut KeymapEngine,
        mode: OutputMode,
        usb_connected: bool,
        profile: u8,
    ) -> Option<HidReport> {
        let next = self.chosen(mode, usb_connected, profile);
        let left = self.current.replace(next).is_some_and(|c| c != next);
        if left { engine.leave_host() } else { None }
    }
}

#[cfg(test)]
mod tests;
