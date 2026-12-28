//! The time during which a dongle lets a new computer pair on one of its
//! Bluetooth places.
//!
//! Asking again on the same place, asking on another, typing to another
//! computer, a computer connecting there and the end of
//! [`PAIRING_WINDOW_MS`] all close it. The firmware keeps any bond already
//! in that place until a new one replaces it, so closing never loses one.

/// How long a place waits for a new computer.
pub const PAIRING_WINDOW_MS: u64 = 60_000;

/// The open pairing window, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PairingWindow {
    /// The Bluetooth place and the time the window closes.
    open: Option<(u8, u64)>,
}

impl PairingWindow {
    /// The Bluetooth place waiting for a new computer.
    pub fn slot(&self) -> Option<u8> {
        self.open.map(|(slot, _)| slot)
    }

    /// Opens the window on `slot`, closing any other; if it was already
    /// open there, closes it instead.
    pub fn toggle(&mut self, slot: u8, now_ms: u64) {
        self.open = if self.slot() == Some(slot) {
            None
        } else {
            Some((slot, now_ms.saturating_add(PAIRING_WINDOW_MS)))
        };
    }

    /// The person chose to type to Bluetooth place `slot`, or to USB with
    /// `None`: a window anywhere else closes.
    pub fn select(&mut self, slot: Option<u8>) {
        if self.slot() != slot {
            self.open = None;
        }
    }

    /// A computer connected on `slot`; after a pairing it can only be the
    /// new one, so the window there has done its job.
    pub fn connected(&mut self, slot: u8) {
        if self.slot() == Some(slot) {
            self.open = None;
        }
    }

    /// When [`PairingWindow::tick`] has something to do.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.open.map(|(_, until)| until)
    }

    /// Closes the window once its time is up.
    pub fn tick(&mut self, now_ms: u64) {
        if self.open.is_some_and(|(_, until)| now_ms >= until) {
            self.open = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(slot: u8) -> PairingWindow {
        let mut w = PairingWindow::default();
        w.toggle(slot, 1_000);
        w
    }

    #[test]
    fn a_second_pair_on_the_same_place_cancels_it() {
        let mut w = opened(2);
        assert_eq!(w.slot(), Some(2));
        w.toggle(2, 2_000);
        assert_eq!(w.slot(), None);
        assert_eq!(w.next_deadline_ms(), None);
    }

    #[test]
    fn pairing_on_another_place_moves_the_window_and_restarts_the_time() {
        let mut w = opened(2);
        w.toggle(3, 5_000);
        assert_eq!(w.slot(), Some(3));
        assert_eq!(w.next_deadline_ms(), Some(5_000 + PAIRING_WINDOW_MS));
    }

    #[test]
    fn the_window_closes_when_its_time_is_up() {
        let mut w = opened(1);
        w.tick(1_000 + PAIRING_WINDOW_MS - 1);
        assert_eq!(w.slot(), Some(1));
        w.tick(1_000 + PAIRING_WINDOW_MS);
        assert_eq!(w.slot(), None);
    }

    #[test]
    fn switching_away_closes_the_window_but_staying_keeps_it() {
        let mut w = opened(1);
        w.select(Some(1));
        assert_eq!(w.slot(), Some(1));
        w.select(Some(0));
        assert_eq!(w.slot(), None);

        let mut w = opened(1);
        w.select(None);
        assert_eq!(w.slot(), None);
    }

    #[test]
    fn only_a_computer_connecting_on_the_pairing_place_closes_it() {
        let mut w = opened(1);
        w.connected(0);
        assert_eq!(w.slot(), Some(1));
        w.connected(1);
        assert_eq!(w.slot(), None);
    }
}
