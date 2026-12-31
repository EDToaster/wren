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

/// Eager-press / deferred-release debouncer for a `ROWS` x `COLS` matrix
/// of at most 64 keys.
///
/// See the [module documentation](self) for the algorithm and how to drive
/// it.
#[derive(Clone, Debug)]
pub struct Debouncer<const ROWS: usize, const COLS: usize> {
    press_ms: u8,
    release_ms: u8,
    /// Bit `row * COLS + col` set: the key is debounced-pressed, as reported
    /// to the keymap engine.
    pressed: u64,
    /// Bit `row * COLS + col` set: the key was closed in the most recent
    /// scan. A key whose bit differs from `pressed` is settling.
    raw: u64,
    /// Time of the scan at which each key's `raw` bit last changed.
    raw_since_ms: [[u64; COLS]; ROWS],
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
            // Key states are bits of a `u64`.
            assert!(ROWS * COLS <= u64::BITS as usize);
        }
        Self {
            press_ms,
            release_ms,
            pressed: 0,
            raw: 0,
            raw_since_ms: [[0; COLS]; ROWS],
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
        let (press_ms, release_ms) = (self.press_ms, self.release_ms);
        let mut changed = 0;
        let mut bit = 1u64;
        for (raw_row, since_row) in raw.iter().zip(&mut self.raw_since_ms) {
            for (raw_now, raw_since_ms) in raw_row.iter().zip(since_row) {
                if (self.raw & bit != 0) != *raw_now {
                    self.raw ^= bit;
                    *raw_since_ms = now_ms;
                }
                if (self.raw ^ self.pressed) & bit != 0
                    && deadline_ms(*raw_now, *raw_since_ms, press_ms, release_ms) <= now_ms
                {
                    self.pressed ^= bit;
                    changed |= bit;
                }
                // Shifting out the top bit after the 64th key is harmless.
                bit = bit.wrapping_shl(1);
            }
        }
        DebounceEvents {
            changed,
            pressed: self.pressed,
        }
    }

    /// When the earliest pending transition commits, or `None` if no key is
    /// settling.
    ///
    /// The firmware must call [`Debouncer::update`] again by this time. It
    /// may be at or before the time of the last update, which means "scan
    /// again now".
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let since = self.raw_since_ms.as_flattened();
        let mut settling = self.raw ^ self.pressed;
        let mut earliest: Option<u64> = None;
        while settling != 0 {
            let index = settling.trailing_zeros() as usize;
            settling &= settling - 1;
            let raw = self.raw >> index & 1 == 1;
            let deadline = deadline_ms(raw, since[index], self.press_ms, self.release_ms);
            earliest = Some(earliest.map_or(deadline, |earliest| earliest.min(deadline)));
        }
        earliest
    }

    /// `true` while at least one key has a transition pending, which is
    /// exactly when [`Debouncer::next_deadline_ms`] is `Some`.
    pub const fn is_settling(&self) -> bool {
        self.raw != self.pressed
    }

    /// Debounced state of one key; `false` if the coordinate is outside the
    /// matrix.
    pub const fn is_pressed(&self, row: u8, col: u8) -> bool {
        let (row, col) = (row as usize, col as usize);
        row < ROWS && col < COLS && self.pressed >> (row * COLS + col) & 1 == 1
    }

    /// `true` while at least one key is debounced-pressed.
    ///
    /// A `col2row` matrix cannot raise an interrupt for every release while
    /// several keys are held, so the firmware keeps scanning while this is
    /// `true` and only sleeps on the matrix interrupt once it is `false` and
    /// [`Debouncer::next_deadline_ms`] is `None`.
    pub const fn any_pressed(&self) -> bool {
        self.pressed != 0
    }

    /// Forgets all key state, as after a wake from deep sleep. Keys that
    /// were pressed do not produce release events.
    pub const fn reset(&mut self) {
        self.pressed = 0;
        self.raw = 0;
        self.raw_since_ms = [[0; COLS]; ROWS];
    }
}

/// When the pending transition of a settling key commits, given its raw
/// reading and when that last changed.
const fn deadline_ms(raw: bool, raw_since_ms: u64, press_ms: u8, release_ms: u8) -> u64 {
    let wait_ms = if raw { press_ms } else { release_ms };
    raw_since_ms.saturating_add(wait_ms as u64)
}

/// The debounced changes of one [`Debouncer::update`] call.
///
/// Iterate it to get one [`DebounceEvent`] per changed key in row-major
/// order. It owns its data, so the debouncer can be used again while the
/// events are being processed.
#[derive(Clone, Debug)]
#[must_use = "debounced key events are lost unless they are iterated"]
pub struct DebounceEvents<const ROWS: usize, const COLS: usize> {
    /// Bit `row * COLS + col` set: the key changed and is not yielded yet.
    changed: u64,
    /// Bit `row * COLS + col` set: the key is debounced-pressed.
    pressed: u64,
}

impl<const ROWS: usize, const COLS: usize> DebounceEvents<ROWS, COLS> {
    /// `true` if no key changed (or every change was already yielded).
    pub const fn is_empty(&self) -> bool {
        self.changed == 0
    }
}

impl<const ROWS: usize, const COLS: usize> Iterator for DebounceEvents<ROWS, COLS> {
    type Item = DebounceEvent;

    fn next(&mut self) -> Option<DebounceEvent> {
        if self.changed == 0 {
            return None;
        }
        let index = self.changed.trailing_zeros() as usize;
        self.changed &= self.changed - 1;
        Some(DebounceEvent {
            row: (index / COLS) as u8,
            col: (index % COLS) as u8,
            pressed: self.pressed >> index & 1 == 1,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.changed.count_ones() as usize;
        (len, Some(len))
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

    /// The debouncer as it was before key states became bit sets, kept to
    /// check the two against each other.
    mod reference {
        use std::vec::Vec;

        use super::DebounceEvent;

        #[derive(Clone, Copy)]
        struct KeyState {
            pressed: bool,
            raw: bool,
            raw_since_ms: u64,
        }

        impl KeyState {
            const RELEASED: Self = Self {
                pressed: false,
                raw: false,
                raw_since_ms: 0,
            };

            const fn deadline_ms(&self, press_ms: u8, release_ms: u8) -> Option<u64> {
                if self.raw == self.pressed {
                    return None;
                }
                let wait_ms = if self.raw { press_ms } else { release_ms };
                Some(self.raw_since_ms.saturating_add(wait_ms as u64))
            }
        }

        pub struct Debouncer<const ROWS: usize, const COLS: usize> {
            pub press_ms: u8,
            pub release_ms: u8,
            keys: [[KeyState; COLS]; ROWS],
        }

        impl<const ROWS: usize, const COLS: usize> Debouncer<ROWS, COLS> {
            pub const fn with_timing(press_ms: u8, release_ms: u8) -> Self {
                Self {
                    press_ms,
                    release_ms,
                    keys: [[KeyState::RELEASED; COLS]; ROWS],
                }
            }

            pub fn update(
                &mut self,
                raw: &[[bool; COLS]; ROWS],
                now_ms: u64,
            ) -> Vec<DebounceEvent> {
                let mut events = Vec::new();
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
                            events.push(DebounceEvent {
                                row: row as u8,
                                col: col as u8,
                                pressed: key.pressed,
                            });
                        }
                    }
                }
                events
            }

            pub fn next_deadline_ms(&self) -> Option<u64> {
                self.keys
                    .iter()
                    .flatten()
                    .filter_map(|key| key.deadline_ms(self.press_ms, self.release_ms))
                    .min()
            }

            pub fn is_settling(&self) -> bool {
                self.keys.iter().flatten().any(|key| key.raw != key.pressed)
            }

            pub fn is_pressed(&self, row: u8, col: u8) -> bool {
                self.keys
                    .get(row as usize)
                    .and_then(|keys| keys.get(col as usize))
                    .is_some_and(|key| key.pressed)
            }

            pub fn any_pressed(&self) -> bool {
                self.keys.iter().flatten().any(|key| key.pressed)
            }

            pub fn reset(&mut self) {
                self.keys = [[KeyState::RELEASED; COLS]; ROWS];
            }
        }
    }

    /// xorshift64*: deterministic and dependency-free.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn assert_same<const R: usize, const C: usize>(
        new: &Debouncer<R, C>,
        old: &reference::Debouncer<R, C>,
        step: usize,
    ) {
        assert_eq!(
            new.next_deadline_ms(),
            old.next_deadline_ms(),
            "step {step}"
        );
        assert_eq!(new.is_settling(), old.is_settling(), "step {step}");
        assert_eq!(new.any_pressed(), old.any_pressed(), "step {step}");
        assert_eq!(
            (new.press_ms(), new.release_ms()),
            (old.press_ms, old.release_ms),
            "step {step}"
        );
        for row in 0..=R as u8 {
            for col in 0..=C as u8 {
                assert_eq!(
                    new.is_pressed(row, col),
                    old.is_pressed(row, col),
                    "step {step} ({row}, {col})"
                );
            }
        }
    }

    /// Runs random scans, timing changes, resets and clock jumps (idle gaps,
    /// clocks stepping back, times near `u64::MAX`) through both debouncers.
    fn differential<const R: usize, const C: usize>(seed: u64, steps: usize) {
        let mut rng = Rng(seed);
        let (press, release) = (rng.below(12) as u8, rng.below(30) as u8);
        let mut new = Debouncer::<R, C>::with_timing(press, release);
        let mut old = reference::Debouncer::<R, C>::with_timing(press, release);
        let mut raw = [[false; C]; R];
        let mut now: u64 = rng.below(1_000);
        for step in 0..steps {
            match rng.below(1_000) {
                0..=9 => {
                    let (press, release) = match rng.below(4) {
                        0 => (0, 0),
                        1 => (u8::MAX, u8::MAX),
                        _ => (rng.below(60) as u8, rng.below(120) as u8),
                    };
                    new.set_timing(press, release);
                    old.press_ms = press;
                    old.release_ms = release;
                }
                10..=12 => {
                    new.reset();
                    old.reset();
                }
                13..=15 => {
                    let policy = PowerPolicy {
                        debounce_press_ms: rng.below(51) as u8,
                        debounce_release_ms: rng.below(101) as u8,
                        ..PowerPolicy::DEFAULT
                    };
                    new.apply_policy(&policy);
                    old.press_ms = policy.debounce_press_ms;
                    old.release_ms = policy.debounce_release_ms;
                }
                _ => {}
            }
            now = match rng.below(100) {
                0 => now.saturating_add(65_536 + rng.below(10_000_000)),
                1 => now.saturating_sub(rng.below(50)),
                2 => u64::MAX - rng.below(300),
                3 => rng.below(300),
                4..=30 => now,
                _ => now.saturating_add(rng.below(15)),
            };
            if R * C > 0 {
                for _ in 0..rng.below(4) {
                    let (row, col) = (rng.below(R as u64) as usize, rng.below(C as u64) as usize);
                    raw[row][col] = !raw[row][col];
                }
            }
            if rng.below(50) == 0 {
                raw = [[false; C]; R];
            }
            let events: Vec<_> = new.update(&raw, now).collect();
            assert_eq!(events, old.update(&raw, now), "step {step}");
            assert_same(&new, &old, step);
        }
    }

    #[test]
    fn bit_set_debouncer_matches_the_per_key_original() {
        for seed in 1..=40u64 {
            differential::<ROWS, COLS>(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 5_000);
        }
        for seed in 1..=10 {
            differential::<8, 8>(seed, 3_000);
            differential::<1, 1>(seed, 2_000);
            differential::<3, 5>(seed, 2_000);
            differential::<64, 1>(seed, 1_000);
            differential::<0, 4>(seed, 100);
        }
    }

    #[test]
    fn events_know_their_exact_length() {
        let mut debouncer = Debouncer::<ROWS, COLS>::with_timing(0, 0);
        let mut events = debouncer.update(&matrix(&[(0, 0), (3, 5)]), 1);
        assert_eq!(events.size_hint(), (2, Some(2)));
        assert_eq!(events.next(), Some(press(0, 0)));
        assert_eq!(events.size_hint(), (1, Some(1)));
    }
}
