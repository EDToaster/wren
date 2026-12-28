//! The time during which a dongle lets a new computer pair on one of its
//! Bluetooth places.
//!
//! Asking to stop, asking on another place, typing to another computer, a
//! computer connecting there and the end of [`PAIRING_WINDOW_MS`] all close
//! it. Starting and stopping are separate requests, so one that arrives late,
//! after the window closed some other way, cannot reopen it. [`bond_verdict`] keeps any bond
//! already in that place until a new one replaces it, so closing never loses
//! one.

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

    /// Opens the window on `slot`, closing any other. If it was already
    /// open there, its time starts again.
    pub fn start(&mut self, slot: u8, now_ms: u64) {
        self.open = Some((slot, now_ms.saturating_add(PAIRING_WINDOW_MS)));
    }

    /// Closes the window, if one is open.
    pub fn stop(&mut self) {
        self.open = None;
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

/// What a bond slot makes of an encrypted link; see [`bond_verdict`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BondVerdict {
    /// Keys are still being exchanged, or the peer refused to bond.
    Pending,
    /// The peer is the one the slot holds.
    Trusted,
    /// Store the bond this link just made, replacing any in the slot.
    Adopt,
    /// Drop the link. If the peer made a new bond, it is discarded and the
    /// stored one stays.
    Failed,
}

/// Whether a bond slot lets a peer connect at all. `stored` is `None` for an
/// empty slot, else whether the peer is the bonded one. While `replacing`,
/// the bonded peer is turned away and only others may try to pair.
pub fn bond_admits(stored: Option<bool>, replacing: bool) -> bool {
    stored != Some(replacing)
}

/// Decides about an encrypted link on a bond slot.
///
/// - `stored`: `None` for an empty slot, else whether the bond the stack
///   holds for the peer is the stored one.
/// - `held`: the stack holds a bond for the peer.
/// - `replacing`: a pairing window is open on a slot that has a bond.
/// - `proven`: the link was encrypted with the stored keys, rather than by a
///   pairing that left no bond behind.
pub fn bond_verdict(
    stored: Option<bool>,
    held: bool,
    replacing: bool,
    proven: bool,
) -> BondVerdict {
    match (stored, held) {
        (None, false) => BondVerdict::Pending,
        (None, true) => BondVerdict::Adopt,
        (Some(true), true) if replacing => BondVerdict::Failed,
        (Some(true), true) if proven => BondVerdict::Trusted,
        (Some(_), true) if replacing => BondVerdict::Adopt,
        (Some(_), false) if replacing => BondVerdict::Pending,
        (Some(_), _) => BondVerdict::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_place_turns_away_its_computer_only_while_pairing() {
        assert!(bond_admits(None, false));
        assert!(bond_admits(Some(true), false));
        assert!(!bond_admits(Some(false), false));
        assert!(!bond_admits(Some(true), true));
        assert!(bond_admits(Some(false), true));
    }

    #[test]
    fn pairing_over_a_bond_keeps_it_until_the_new_one_is_made() {
        // The new computer is still exchanging keys: nothing is replaced.
        assert_eq!(
            bond_verdict(Some(false), false, true, false),
            BondVerdict::Pending
        );
        // Its bond exists now: only at this point is the old one replaced.
        assert_eq!(
            bond_verdict(Some(false), true, true, false),
            BondVerdict::Adopt
        );
        // The old computer cannot slip in while the window is open.
        assert_eq!(
            bond_verdict(Some(true), true, true, true),
            BondVerdict::Failed
        );
    }

    #[test]
    fn once_the_window_closes_the_old_computer_is_trusted_again() {
        assert_eq!(
            bond_verdict(Some(true), true, false, true),
            BondVerdict::Trusted
        );
        // A computer that bonded here without a window is refused, and its
        // new bond is discarded rather than stored.
        assert_eq!(
            bond_verdict(Some(false), true, false, false),
            BondVerdict::Failed
        );
        assert_eq!(
            bond_verdict(Some(false), false, false, false),
            BondVerdict::Failed
        );
    }

    #[test]
    fn the_stored_identity_without_the_stored_keys_is_refused() {
        assert_eq!(
            bond_verdict(Some(true), true, false, false),
            BondVerdict::Failed
        );
    }

    #[test]
    fn an_empty_place_adopts_the_first_bond() {
        assert_eq!(
            bond_verdict(None, false, false, false),
            BondVerdict::Pending
        );
        assert_eq!(bond_verdict(None, true, false, false), BondVerdict::Adopt);
    }

    fn opened(slot: u8) -> PairingWindow {
        let mut w = PairingWindow::default();
        w.start(slot, 1_000);
        w
    }

    #[test]
    fn a_second_start_on_the_same_place_restarts_the_time() {
        let mut w = opened(2);
        w.start(2, 2_000);
        assert_eq!(w.slot(), Some(2));
        assert_eq!(w.next_deadline_ms(), Some(2_000 + PAIRING_WINDOW_MS));
        w.stop();
        assert_eq!(w.slot(), None);
        assert_eq!(w.next_deadline_ms(), None);
    }

    #[test]
    fn a_late_stop_after_choosing_another_computer_changes_nothing() {
        // The switcher sends the stop after the choice that closed it.
        let mut w = opened(0);
        w.select(None);
        w.stop();
        assert_eq!(w.slot(), None);
    }

    #[test]
    fn a_late_stop_after_the_new_computer_paired_changes_nothing() {
        // Empty place 1 (slot 0) pairs just as the person leaves the list:
        // Pair(1), then Event::Host(0, true), then the list's StopPairing.
        let mut w = opened(0);
        w.connected(0);
        assert_eq!(w.slot(), None);
        w.stop();
        assert_eq!(w.slot(), None);
        assert_eq!(w.next_deadline_ms(), None);
    }

    #[test]
    fn pairing_on_another_place_moves_the_window_and_restarts_the_time() {
        let mut w = opened(2);
        w.start(3, 5_000);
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
