//! The time during which a dongle lets a new computer pair on one of its
//! Bluetooth places.
//!
//! Asking to stop, asking on another place, typing to another computer, a
//! computer connecting there and the end of [`PAIRING_WINDOW_MS`] all close
//! it. Starting and stopping are separate requests, so one that arrives late,
//! after the window closed some other way, cannot reopen it. [`bond_verdict`] keeps any bond
//! already in that place until a new one replaces it, so closing never loses
//! one, and an [`Admission`] refuses to save a bond from a window that has
//! closed.

/// How long a place waits for a new computer.
pub const PAIRING_WINDOW_MS: u64 = 60_000;

/// One opening of a pairing window. A window closed and opened again on the
/// same place is a different one, so a pairing let in under the first
/// cannot complete in the second.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OpenWindow {
    /// The Bluetooth place.
    pub slot: u8,
    /// Which opening this is.
    pub id: u16,
}

/// The open pairing window, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PairingWindow {
    /// The window and the time it closes.
    open: Option<(OpenWindow, u64)>,
    /// The id of the last window opened.
    last: u16,
}

impl PairingWindow {
    /// The window open now.
    pub fn current(&self) -> Option<OpenWindow> {
        self.open.map(|(window, _)| window)
    }

    /// The Bluetooth place waiting for a new computer.
    pub fn slot(&self) -> Option<u8> {
        self.current().map(|w| w.slot)
    }

    /// Opens a window on `slot`, closing any other. If one is already open
    /// there, its time starts again and it stays the same window.
    pub fn start(&mut self, slot: u8, now_ms: u64) {
        let window = match self.current() {
            Some(open) if open.slot == slot => open,
            _ => {
                self.last = self.last.wrapping_add(1);
                OpenWindow {
                    slot,
                    id: self.last,
                }
            }
        };
        self.open = Some((window, now_ms.saturating_add(PAIRING_WINDOW_MS)));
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

/// A pairing on one link of a bond slot, from the window it was let in
/// under to its bond being saved.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Admission {
    /// The slot pairs only in a window; see [`slot_open`].
    windowed: bool,
    /// The [`OpenWindow::id`] open on the slot when the link began.
    window: Option<u16>,
    /// The bond is being saved.
    saving: bool,
}

impl Admission {
    /// A link that began while window `window` was open on its slot, which
    /// pairs only in a window if `windowed`.
    pub fn new(windowed: bool, window: Option<u16>) -> Self {
        Self {
            windowed,
            window,
            saving: false,
        }
    }

    /// Whether the pairing may go on, `now` being the window open on the
    /// slot now: the window it came in under is still open, or saving its
    /// bond has started. A pairing from a window that closed, even one
    /// opened again since, is not what the person asked for any more.
    pub fn wanted(&self, now: Option<u16>) -> bool {
        self.saving || !self.windowed || self.window.is_some() && self.window == now
    }

    /// Asks, right before the bond is saved, whether to save it. Once this
    /// has said yes, the pairing counts whatever the window does next.
    pub fn start_save(&mut self, now: Option<u16>) -> bool {
        self.saving = self.wanted(now);
        self.saving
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

/// Whether a bond slot takes in a new peer. One with a bond only does
/// while its pairing `window` is open. An empty one always does, unless
/// `window_only`: a dongle with a screen pairs only when the person opened
/// a window, since anyone in reach could pair with it otherwise.
pub fn slot_open(bonded: bool, window: bool, window_only: bool) -> bool {
    window || !(bonded || window_only)
}

/// Whether a bond slot lets a peer connect at all. `stored` is `None` for an
/// empty slot, else whether the peer is the bonded one. `open` is
/// [`slot_open`]. While a slot with a bond is open, its peer is turned away
/// and only others may try to pair.
pub fn bond_admits(stored: Option<bool>, open: bool) -> bool {
    match stored {
        None => open,
        Some(bonded_peer) => bonded_peer != open,
    }
}

/// Decides about an encrypted link on a bond slot.
///
/// - `stored`: `None` for an empty slot, else whether the bond the stack
///   holds for the peer is the stored one.
/// - `held`: the stack holds a bond for the peer.
/// - `open`: the slot takes in a new peer, see [`slot_open`].
/// - `proven`: the link was encrypted with the stored keys, rather than by a
///   pairing that left no bond behind.
pub fn bond_verdict(stored: Option<bool>, held: bool, open: bool, proven: bool) -> BondVerdict {
    match (stored, held) {
        (Some(true), true) if open => BondVerdict::Failed,
        (Some(true), true) if proven => BondVerdict::Trusted,
        (_, true) if open => BondVerdict::Adopt,
        (_, false) if open => BondVerdict::Pending,
        _ => BondVerdict::Failed,
    }
}

/// [`bond_verdict`] for a slot whose peer has not shown yet that it saved
/// the bond too. The link may have dropped before it did, so the slot takes
/// that peer back but also stores a new bond, as an empty one would.
///
/// `same`: the bond the stack holds for the peer is the stored one.
pub fn unconfirmed_verdict(same: bool, held: bool, proven: bool) -> BondVerdict {
    match (same, held) {
        (true, true) if proven => BondVerdict::Trusted,
        (false, true) => BondVerdict::Adopt,
        (false, false) => BondVerdict::Pending,
        _ => BondVerdict::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_whose_central_never_saved_the_pairing_can_pair_again() {
        // Its central did save it: the same keys work.
        assert_eq!(unconfirmed_verdict(true, true, true), BondVerdict::Trusted);
        // Its central did not, and has just paired afresh.
        assert_eq!(unconfirmed_verdict(false, true, false), BondVerdict::Adopt);
        assert_eq!(
            unconfirmed_verdict(false, false, false),
            BondVerdict::Pending
        );
        // Someone using the central's address without its keys.
        assert_eq!(unconfirmed_verdict(true, true, false), BondVerdict::Failed);
        // Once confirmed, a new bond is refused again.
        assert_eq!(
            bond_verdict(Some(false), true, false, false),
            BondVerdict::Failed
        );
    }

    #[test]
    fn a_full_place_turns_away_its_computer_only_while_pairing() {
        assert!(bond_admits(None, true));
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
        let open = slot_open(false, false, false);
        assert!(bond_admits(None, open));
        assert_eq!(bond_verdict(None, false, open, false), BondVerdict::Pending);
        assert_eq!(bond_verdict(None, true, open, false), BondVerdict::Adopt);
    }

    #[test]
    fn with_a_screen_an_empty_place_pairs_only_in_its_window() {
        let closed = slot_open(false, false, true);
        assert!(!closed);
        assert!(!bond_admits(None, closed));
        // A pairing that got in before the window closed is not stored.
        assert_eq!(
            bond_verdict(None, false, closed, false),
            BondVerdict::Failed
        );
        assert_eq!(bond_verdict(None, true, closed, false), BondVerdict::Failed);
        let open = slot_open(false, true, true);
        assert!(bond_admits(None, open));
        assert_eq!(bond_verdict(None, true, open, false), BondVerdict::Adopt);
    }

    #[test]
    fn a_place_with_a_bond_opens_only_in_its_window() {
        assert!(!slot_open(true, false, false));
        assert!(!slot_open(true, false, true));
        assert!(slot_open(true, true, false));
        assert!(slot_open(true, true, true));
    }

    fn opened(slot: u8) -> PairingWindow {
        let mut w = PairingWindow::default();
        w.start(slot, 1_000);
        w
    }

    #[test]
    fn a_second_start_on_the_same_place_restarts_the_time() {
        let mut w = opened(2);
        let first = w.current();
        w.start(2, 2_000);
        assert_eq!(w.current(), first, "the same window, still open");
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

    /// The id of the window open now.
    fn id(w: &PairingWindow) -> Option<u16> {
        w.current().map(|open| open.id)
    }

    /// A computer let in by `w`, on a place that has a bond or a screen.
    fn admitted(w: &PairingWindow) -> Admission {
        Admission::new(true, id(w))
    }

    #[test]
    fn a_window_stopped_and_started_again_is_a_new_one() {
        // Both before the radio sees either change: all it can compare is
        // the window, and a pairing from the first must not save.
        let mut w = opened(2);
        let mut pairing = admitted(&w);
        w.stop();
        w.start(2, 2_000);
        assert_eq!(w.slot(), Some(2));
        assert!(!pairing.wanted(id(&w)));
        assert!(!pairing.start_save(id(&w)));
        // A computer let in by the new window may.
        assert!(admitted(&w).start_save(id(&w)));
    }

    #[test]
    fn a_window_that_closes_before_the_save_refuses_it() {
        let mut w = opened(0);
        let mut pairing = admitted(&w);
        w.stop();
        assert!(!pairing.start_save(id(&w)));
    }

    #[test]
    fn a_window_that_closes_once_the_save_started_lets_it_finish() {
        let mut w = opened(0);
        let mut pairing = admitted(&w);
        assert!(pairing.start_save(id(&w)));
        w.stop();
        assert!(pairing.wanted(id(&w)), "the new computer is kept");
    }

    #[test]
    fn a_window_that_times_out_before_the_save_refuses_it() {
        let mut w = opened(0);
        let mut pairing = admitted(&w);
        w.tick(1_000 + PAIRING_WINDOW_MS);
        assert!(!pairing.start_save(id(&w)));
    }

    #[test]
    fn a_window_that_times_out_once_the_save_started_lets_it_finish() {
        let mut w = opened(0);
        let mut pairing = admitted(&w);
        assert!(pairing.start_save(id(&w)));
        w.tick(1_000 + PAIRING_WINDOW_MS);
        assert!(pairing.wanted(id(&w)));
    }

    #[test]
    fn an_empty_place_without_a_screen_pairs_without_a_window() {
        let mut pairing = Admission::new(false, None);
        assert!(pairing.start_save(None));
    }

    #[test]
    fn the_old_computer_comes_back_as_soon_as_the_window_closes() {
        // Place 1 holds the old computer's bond; a screen dongle.
        let stored = Some(true);
        let open = |w: &PairingWindow| slot_open(true, w.slot() == Some(1), true);
        for close in [PairingWindow::stop as fn(&mut PairingWindow), |w| {
            w.tick(1_000 + PAIRING_WINDOW_MS)
        }] {
            let mut w = opened(1);
            assert!(!bond_admits(stored, open(&w)), "turned away while pairing");
            close(&mut w);
            assert!(bond_admits(stored, open(&w)));
            assert_eq!(
                bond_verdict(stored, true, open(&w), true),
                BondVerdict::Trusted
            );
        }
    }
}
