//! [`Debouncer`]: an eager-press / deferred-release matrix debouncer.
//!
//! A key changes its debounced state once its raw reading has disagreed with
//! that state continuously for a configurable time:
//!
//! - **Press** after `press_ms` (default 1 ms). A press is reported almost
//!   immediately, and a glitch shorter than `press_ms` is ignored. With
//!   `press_ms == 0` the press is reported by the very scan that first sees
//!   it.
//! - **Release** after `release_ms` (default 10 ms). Contact bounce while the
//!   key is held or being released restarts the wait, so it never produces a
//!   spurious release / press pair.
//!
//! The debouncer has no timer of its own. The firmware calls
//! [`Debouncer::update`] with a fresh matrix scan and the current time, then
//! asks [`Debouncer::next_deadline_ms`] when a pending transition would
//! commit:
//!
//! - `Some(deadline)`: a key is still settling. Scan again no later than
//!   `deadline` (scanning more often in between catches more bounce).
//! - `None`: nothing is settling. With no key held the firmware can arm the
//!   matrix interrupt and sleep; see [`Debouncer::any_pressed`].

use wren_protocol::PowerPolicy;

/// A debounced key state change, in matrix coordinates of the scanned half.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DebounceEvent {
    /// Matrix row.
    pub row: u8,
    /// Matrix column.
    pub col: u8,
    /// `true` on press, `false` on release.
    pub pressed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct KeyState {
    /// Debounced state reported to the keymap engine.
    pressed: bool,
    /// Raw reading of the most recent scan.
    raw: bool,
    /// Time of the scan at which `raw` last changed.
    raw_since_ms: u64,
}

impl KeyState {
    const RELEASED: Self = Self {
        pressed: false,
        raw: false,
        raw_since_ms: 0,
    };

    /// When the pending transition commits, or `None` if the raw reading
    /// agrees with the debounced state.
    const fn deadline_ms(&self, press_ms: u8, release_ms: u8) -> Option<u64> {
        if self.raw == self.pressed {
            return None;
        }
        let wait_ms = if self.raw { press_ms } else { release_ms };
        Some(self.raw_since_ms.saturating_add(wait_ms as u64))
    }
}

/// Eager-press / deferred-release debouncer for a `ROWS` x `COLS` matrix.
///
/// See the [module documentation](self) for the algorithm and how to drive
/// it.
#[derive(Clone, Debug)]
pub struct Debouncer<const ROWS: usize, const COLS: usize> {
    press_ms: u8,
    release_ms: u8,
    keys: [[KeyState; COLS]; ROWS],
}

impl<const ROWS: usize, const COLS: usize> Default for Debouncer<ROWS, COLS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const ROWS: usize, const COLS: usize> Debouncer<ROWS, COLS> {
    /// Default time a raw press must persist before it is reported, in
    /// milliseconds.
    pub const DEFAULT_PRESS_MS: u8 = PowerPolicy::DEFAULT.debounce_press_ms;

    /// Default time a raw release must persist before it is reported, in
    /// milliseconds.
    pub const DEFAULT_RELEASE_MS: u8 = PowerPolicy::DEFAULT.debounce_release_ms;

    /// A debouncer with every key released and the default timing (1 ms
    /// press, 10 ms release).
    pub const fn new() -> Self {
        Self::with_timing(Self::DEFAULT_PRESS_MS, Self::DEFAULT_RELEASE_MS)
    }

    /// A debouncer with every key released and the given timing.
    pub const fn with_timing(press_ms: u8, release_ms: u8) -> Self {
        const {
            // Events carry rows and columns as `u8`.
            assert!(ROWS <= u8::MAX as usize && COLS <= u8::MAX as usize);
        }
        Self {
            press_ms,
            release_ms,
            keys: [[KeyState::RELEASED; COLS]; ROWS],
        }
    }

    /// Changes the debounce times. Takes effect immediately, including for
    /// transitions that are already pending.
    pub const fn set_timing(&mut self, press_ms: u8, release_ms: u8) {
        self.press_ms = press_ms;
        self.release_ms = release_ms;
    }

    /// Applies `debounce_press_ms` and `debounce_release_ms` of a
    /// [`PowerPolicy`]; call it whenever the policy changes.
    pub const fn apply_policy(&mut self, policy: &PowerPolicy) {
        self.set_timing(policy.debounce_press_ms, policy.debounce_release_ms);
    }

    /// Time a raw press must persist before it is reported, in milliseconds.
    pub const fn press_ms(&self) -> u8 {
        self.press_ms
    }

    /// Time a raw release must persist before it is reported, in
    /// milliseconds.
    pub const fn release_ms(&self) -> u8 {
        self.release_ms
    }

    /// Feeds one raw matrix scan taken at `now_ms` (`raw[row][col]` is `true`
    /// while the switch is closed) and returns the debounced changes it
    /// causes, in row-major order.
    pub fn update(
        &mut self,
        raw: &[[bool; COLS]; ROWS],
        now_ms: u64,
    ) -> DebounceEvents<ROWS, COLS> {
        let mut events = DebounceEvents {
            changed: [[false; COLS]; ROWS],
            pressed: [[false; COLS]; ROWS],
            next: 0,
        };
        let (press_ms, release_ms) = (self.press_ms, self.release_ms);
        for (row, (keys, raw_row)) in self.keys.iter_mut().zip(raw).enumerate() {
            for (col, (key, raw_now)) in keys.iter_mut().zip(raw_row).enumerate() {
                if key.raw != *raw_now {
                    key.raw = *raw_now;
                    key.raw_since_ms = now_ms;
                }
                if key
                    .deadline_ms(press_ms, release_ms)
                    .is_some_and(|deadline| deadline <= now_ms)
                {
                    key.pressed = key.raw;
                    events.changed[row][col] = true;
                }
                events.pressed[row][col] = key.pressed;
            }
        }
        events
    }

    /// When the earliest pending transition commits, or `None` if no key is
    /// settling.
    ///
    /// The firmware must call [`Debouncer::update`] again by this time. It
    /// may be at or before the time of the last update, which means "scan
    /// again now".
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.keys
            .iter()
            .flatten()
            .filter_map(|key| key.deadline_ms(self.press_ms, self.release_ms))
            .min()
    }

    /// `true` while at least one key has a transition pending, which is
    /// exactly when [`Debouncer::next_deadline_ms`] is `Some`.
    pub fn is_settling(&self) -> bool {
        self.keys.iter().flatten().any(|key| key.raw != key.pressed)
    }

    /// Debounced state of one key; `false` if the coordinate is outside the
    /// matrix.
    pub fn is_pressed(&self, row: u8, col: u8) -> bool {
        self.keys
            .get(row as usize)
            .and_then(|keys| keys.get(col as usize))
            .is_some_and(|key| key.pressed)
    }

    /// `true` while at least one key is debounced-pressed.
    ///
    /// A `col2row` matrix cannot raise an interrupt for every release while
    /// several keys are held, so the firmware keeps scanning while this is
    /// `true` and only sleeps on the matrix interrupt once it is `false` and
    /// [`Debouncer::next_deadline_ms`] is `None`.
    pub fn any_pressed(&self) -> bool {
        self.keys.iter().flatten().any(|key| key.pressed)
    }

    /// Forgets all key state, as after a wake from deep sleep. Keys that
    /// were pressed do not produce release events.
    pub const fn reset(&mut self) {
        self.keys = [[KeyState::RELEASED; COLS]; ROWS];
    }
}

/// The debounced changes of one [`Debouncer::update`] call.
///
/// Iterate it to get one [`DebounceEvent`] per changed key in row-major
/// order. It owns its data, so the debouncer can be used again while the
/// events are being processed.
#[derive(Clone, Debug)]
#[must_use = "debounced key events are lost unless they are iterated"]
pub struct DebounceEvents<const ROWS: usize, const COLS: usize> {
    changed: [[bool; COLS]; ROWS],
    pressed: [[bool; COLS]; ROWS],
    /// Row-major index of the next key to look at.
    next: usize,
}

impl<const ROWS: usize, const COLS: usize> DebounceEvents<ROWS, COLS> {
    /// `true` if no key changed (or every change was already yielded).
    pub fn is_empty(&self) -> bool {
        self.clone().next().is_none()
    }
}

impl<const ROWS: usize, const COLS: usize> Iterator for DebounceEvents<ROWS, COLS> {
    type Item = DebounceEvent;

    fn next(&mut self) -> Option<DebounceEvent> {
        while self.next < ROWS * COLS {
            let (row, col) = (self.next / COLS, self.next % COLS);
            self.next += 1;
            if self.changed[row][col] {
                return Some(DebounceEvent {
                    row: row as u8,
                    col: col as u8,
                    pressed: self.pressed[row][col],
                });
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some((ROWS * COLS).saturating_sub(self.next)))
    }
}

impl<const ROWS: usize, const COLS: usize> core::iter::FusedIterator
    for DebounceEvents<ROWS, COLS>
{
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    const ROWS: usize = 4;
    const COLS: usize = 6;
    type Matrix = [[bool; COLS]; ROWS];

    const IDLE: Matrix = [[false; COLS]; ROWS];

    fn matrix(pressed: &[(usize, usize)]) -> Matrix {
        let mut raw = IDLE;
        for (row, col) in pressed {
            raw[*row][*col] = true;
        }
        raw
    }

    fn scan(
        debouncer: &mut Debouncer<ROWS, COLS>,
        pressed: &[(usize, usize)],
        now_ms: u64,
    ) -> Vec<DebounceEvent> {
        debouncer.update(&matrix(pressed), now_ms).collect()
    }

    const fn press(row: u8, col: u8) -> DebounceEvent {
        DebounceEvent {
            row,
            col,
            pressed: true,
        }
    }

    const fn release(row: u8, col: u8) -> DebounceEvent {
        DebounceEvent {
            row,
            col,
            pressed: false,
        }
    }

    #[test]
    fn defaults_are_one_ms_press_and_ten_ms_release() {
        let debouncer = Debouncer::<ROWS, COLS>::new();
        assert_eq!(debouncer.press_ms(), 1);
        assert_eq!(debouncer.release_ms(), 10);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert!(!debouncer.any_pressed());
        assert!(!debouncer.is_settling());
    }

    #[test]
    fn press_is_reported_after_one_ms() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();

        assert_eq!(scan(&mut debouncer, &[(1, 4)], 100), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(101));
        assert!(debouncer.is_settling());
        assert!(!debouncer.is_pressed(1, 4));

        assert_eq!(scan(&mut debouncer, &[(1, 4)], 101), [press(1, 4)]);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert!(debouncer.is_pressed(1, 4));
        assert!(debouncer.any_pressed());

        // Holding the key produces nothing further and needs no timer.
        assert_eq!(scan(&mut debouncer, &[(1, 4)], 5_000), []);
        assert_eq!(debouncer.next_deadline_ms(), None);
    }

    #[test]
    fn zero_press_ms_reports_the_press_on_the_first_scan() {
        let mut debouncer = Debouncer::<ROWS, COLS>::with_timing(0, 10);
        assert_eq!(scan(&mut debouncer, &[(0, 0)], 7), [press(0, 0)]);
        assert_eq!(debouncer.next_deadline_ms(), None);
    }

    #[test]
    fn glitch_shorter_than_press_ms_is_ignored() {
        let mut debouncer = Debouncer::<ROWS, COLS>::with_timing(5, 10);

        assert_eq!(scan(&mut debouncer, &[(2, 2)], 100), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(105));
        // The spike is gone before the press time elapses.
        assert_eq!(scan(&mut debouncer, &[], 103), []);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert_eq!(scan(&mut debouncer, &[], 105), []);
        assert!(!debouncer.any_pressed());
    }

    #[test]
    fn release_is_deferred_by_ten_ms() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        scan(&mut debouncer, &[(0, 3)], 0);
        assert_eq!(scan(&mut debouncer, &[(0, 3)], 1), [press(0, 3)]);

        assert_eq!(scan(&mut debouncer, &[], 200), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(210));
        assert_eq!(scan(&mut debouncer, &[], 209), []);
        assert!(debouncer.is_pressed(0, 3));

        assert_eq!(scan(&mut debouncer, &[], 210), [release(0, 3)]);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert!(!debouncer.any_pressed());
    }

    #[test]
    fn bounce_during_release_restarts_the_wait() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        scan(&mut debouncer, &[(3, 5)], 0);
        assert_eq!(scan(&mut debouncer, &[(3, 5)], 1), [press(3, 5)]);

        // Contacts open, bounce closed twice, then stay open.
        assert_eq!(scan(&mut debouncer, &[], 200), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(210));
        assert_eq!(scan(&mut debouncer, &[(3, 5)], 203), []);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert_eq!(scan(&mut debouncer, &[], 204), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(214));
        assert_eq!(scan(&mut debouncer, &[(3, 5)], 209), []);
        assert_eq!(scan(&mut debouncer, &[], 211), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(221));

        // No release, and no second press, was ever reported.
        assert_eq!(scan(&mut debouncer, &[], 220), []);
        assert!(debouncer.is_pressed(3, 5));
        assert_eq!(scan(&mut debouncer, &[], 221), [release(3, 5)]);
    }

    #[test]
    fn bounce_while_pressing_yields_a_single_press() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        let mut events = Vec::new();
        // The contacts chatter for 4 ms before they settle closed.
        for (now_ms, closed) in [
            (0, true),
            (1, false),
            (2, true),
            (3, false),
            (4, true),
            (5, true),
            (6, true),
            (50, true),
        ] {
            let pressed: &[(usize, usize)] = if closed { &[(1, 1)] } else { &[] };
            events.extend(scan(&mut debouncer, pressed, now_ms));
        }
        assert_eq!(events, [press(1, 1)]);
        assert!(debouncer.is_pressed(1, 1));
    }

    #[test]
    fn keys_debounce_independently_in_row_major_order() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        assert_eq!(scan(&mut debouncer, &[(2, 1), (0, 5), (0, 2)], 10), []);
        assert_eq!(
            scan(&mut debouncer, &[(2, 1), (0, 5), (0, 2)], 11),
            [press(0, 2), press(0, 5), press(2, 1)]
        );

        // (0, 5) lifts at 20, (2, 1) at 25; (0, 2) stays held.
        assert_eq!(scan(&mut debouncer, &[(2, 1), (0, 2)], 20), []);
        assert_eq!(scan(&mut debouncer, &[(0, 2)], 25), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(30));
        assert_eq!(scan(&mut debouncer, &[(0, 2)], 30), [release(0, 5)]);
        assert_eq!(debouncer.next_deadline_ms(), Some(35));
        assert_eq!(scan(&mut debouncer, &[(0, 2)], 35), [release(2, 1)]);
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert!(debouncer.any_pressed());
    }

    #[test]
    fn late_scan_still_commits_the_transition() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        scan(&mut debouncer, &[(0, 0)], 0);
        assert_eq!(scan(&mut debouncer, &[(0, 0)], 900), [press(0, 0)]);
        scan(&mut debouncer, &[], 1_000);
        assert_eq!(scan(&mut debouncer, &[], 9_999), [release(0, 0)]);
    }

    #[test]
    fn timing_follows_the_power_policy_live() {
        let mut debouncer = Debouncer::<ROWS, COLS>::new();
        let policy = PowerPolicy {
            debounce_press_ms: 5,
            debounce_release_ms: 30,
            ..PowerPolicy::DEFAULT
        };
        debouncer.apply_policy(&policy);
        assert_eq!((debouncer.press_ms(), debouncer.release_ms()), (5, 30));

        assert_eq!(scan(&mut debouncer, &[(1, 0)], 100), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(105));
        assert_eq!(scan(&mut debouncer, &[(1, 0)], 104), []);
        assert_eq!(scan(&mut debouncer, &[(1, 0)], 105), [press(1, 0)]);

        assert_eq!(scan(&mut debouncer, &[], 200), []);
        assert_eq!(debouncer.next_deadline_ms(), Some(230));
        // Shortening the release time applies to the pending release too.
        debouncer.set_timing(5, 10);
        assert_eq!(debouncer.next_deadline_ms(), Some(210));
        assert_eq!(scan(&mut debouncer, &[], 210), [release(1, 0)]);
    }

    #[test]
    fn events_report_emptiness_and_are_fused() {
        let mut debouncer = Debouncer::<ROWS, COLS>::with_timing(0, 0);
        assert!(debouncer.update(&IDLE, 0).is_empty());

        let mut events = debouncer.update(&matrix(&[(3, 3)]), 1);
        assert!(!events.is_empty());
        assert_eq!(events.next(), Some(press(3, 3)));
        assert!(events.is_empty());
        assert_eq!(events.next(), None);
        assert_eq!(events.next(), None);
    }

    #[test]
    fn reset_forgets_held_keys_without_events() {
        let mut debouncer = Debouncer::<ROWS, COLS>::with_timing(0, 10);
        assert_eq!(scan(&mut debouncer, &[(0, 1)], 0), [press(0, 1)]);
        debouncer.reset();
        assert!(!debouncer.any_pressed());
        assert_eq!(debouncer.next_deadline_ms(), None);
        assert_eq!(scan(&mut debouncer, &[], 1), []);
    }

    #[test]
    fn out_of_range_coordinates_are_not_pressed() {
        let debouncer = Debouncer::<ROWS, COLS>::new();
        assert!(!debouncer.is_pressed(4, 0));
        assert!(!debouncer.is_pressed(0, 6));
    }
}
