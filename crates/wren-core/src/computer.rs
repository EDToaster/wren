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
    /// No computer can get the keys, and those held for `current` were let
    /// go by [`KeymapEngine::step_away`].
    away: bool,
    pairings: [u8; MAX_BT_PROFILES],
}

impl KeyTarget {
    /// No computer followed yet.
    pub const fn new() -> Self {
        Self {
            current: None,
            away: false,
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
    /// While none is chosen, in [`OutputMode::Auto`] with nothing connected,
    /// the keys held are let go as well, but held again if the same
    /// computer comes back ([`KeymapEngine::step_back`]). Keys first pressed
    /// in between go to whichever computer comes.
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
            let away = core::mem::replace(&mut self.away, true);
            // Still the computer Auto would pick if it came back.
            if current == Computer::Usb || current == self.bluetooth(profile) {
                return if away { None } else { engine.step_away() };
            }
            self.current = None;
            self.away = false;
            engine.forget_away();
            return if away { None } else { engine.leave_host() };
        };
        let away = core::mem::take(&mut self.away);
        match self.current.replace(next) {
            Some(current) if current == next => {
                if away {
                    engine.step_back();
                }
                None
            }
            Some(_) if !away => engine.leave_host(),
            _ => {
                engine.forget_away();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
