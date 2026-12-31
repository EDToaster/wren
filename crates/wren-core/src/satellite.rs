//! Power of the two halves behind a dongle, apart from the dongle's own.
//!
//! The dongle is plugged in and the halves run on batteries, so each side has
//! its own idle tiers: [`PowerManager`](crate::PowerManager) follows
//! [`DonglePower`](wren_protocol::DonglePower) for the dongle, and
//! [`SatellitePower`] follows [`PowerPolicy`] for the halves. What both need
//! from the radio meets in [`SplitPace`] and [`Search`].

use wren_protocol::{PowerPolicy, PowerState};

use crate::power::{ScanMode, idle_tier, next_idle_tier_ms, tier_subrate};

/// Peripheral latency of a split link whose two ends idle alike. Only
/// commands to the half wait for it: a half with a key to send transmits in
/// the next event the central serves.
pub const SPLIT_LATENCY: u16 = 4;

/// Most connection events a half may skip in a row, plus one: the limit on
/// subrate factor x (peripheral latency + 1) (Core 6.0 Vol 4 Part E
/// 7.8.123).
pub const MAX_SUBRATE_SPAN: u16 = 500;

/// Least time a half that links stays on before the shared idle timer can put
/// it to sleep.
const LINK_GRACE_MS: u64 = 60_000;

/// How long after a sleep command a half that is still linked is told again.
/// Longer than a half takes to acknowledge it and turn off.
const SLEEP_RETRY_MS: u64 = 5_000;

/// How often each end of a split link uses its radio.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SplitPace {
    /// The central serves every `factor`-th connection event, so this is
    /// what a key waits for.
    pub factor: u16,
    /// Served events an idle half may skip.
    pub latency: u16,
    /// Factor to use with [`SPLIT_LATENCY`] if the link does not take
    /// `latency`: it costs a half no more battery, but the first key waits
    /// longer.
    pub fallback: u16,
}

impl SplitPace {
    /// Both ends at full pace.
    pub const ACTIVE: Self = Self::shared(1);

    /// Both ends idle alike, as on a keyboard without a dongle.
    pub const fn shared(factor: u16) -> Self {
        Self {
            factor,
            latency: SPLIT_LATENCY,
            fallback: factor,
        }
    }

    /// A central that serves every `central`-th event, and halves that
    /// listen as rarely as at a shared factor of `half`.
    ///
    /// With `central` 1 a half can send a key in the very next event however
    /// long it has been skipping them.
    pub fn split(central: u16, half: u16) -> Self {
        let central = central.max(1);
        let span = u32::from(half.max(1)) * (u32::from(SPLIT_LATENCY) + 1);
        let served = span.min(u32::from(MAX_SUBRATE_SPAN)) / u32::from(central);
        Self {
            factor: central,
            latency: served.max(1) as u16 - 1,
            fallback: central.max(half),
        }
    }

    /// The subrate factor and peripheral latency to ask for after `failed`
    /// earlier ones did not work, or `None` after the last.
    pub fn attempt(self, failed: u8) -> Option<(u16, u16)> {
        let first = (self.factor, self.latency);
        let second = if self.fallback == self.factor {
            (self.factor, self.latency.min(SPLIT_LATENCY))
        } else {
            (self.fallback, SPLIT_LATENCY)
        };
        let last = (self.fallback, 0);
        [
            Some(first),
            (second != first).then_some(second),
            (last != second).then_some(last),
        ]
        .into_iter()
        .flatten()
        .nth(usize::from(failed))
    }
}

/// Whether a link that ran at `before` (subrate factor and peripheral
/// latency) and now runs at `now` was given what a completed request for
/// `asked` can expect.
///
/// The controllers may settle on a lower latency than the most they were
/// allowed. That is good enough unless it leaves a half listening as often
/// as with [`SPLIT_LATENCY`], for which [`SplitPace::fallback`] is better.
pub fn pace_granted(asked: (u16, u16), before: (u16, u16), now: (u16, u16)) -> bool {
    now == asked
        || (now != before
            && now.0 == asked.0
            && now.1 < asked.1
            && (asked.1 <= SPLIT_LATENCY || now.1 > SPLIT_LATENCY))
}

/// How hard a central looks for halves that are not linked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Search {
    /// For halves already paired.
    pub paired: ScanMode,
    /// For new halves, for slots without one.
    pub open: ScanMode,
}

impl Search {
    /// The same for both.
    pub const fn both(mode: ScanMode) -> Self {
        Self {
            paired: mode,
            open: mode,
        }
    }

    /// A dongle in `state` whose bounded backoff has reached `backoff`.
    ///
    /// Halves turn off while the dongle stays on, and only the dongle can
    /// find them again, so it never stops looking for those it is paired
    /// with. The search for new halves stays bounded, so that an empty slot
    /// does not take in a stranger's half hours later.
    pub fn dongle(state: PowerState, backoff: ScanMode) -> Self {
        let paired = match (state, backoff) {
            (PowerState::CoordinatedSleep, _) => return Self::both(ScanMode::Stopped),
            (PowerState::Active, _) | (_, ScanMode::Fast) => ScanMode::Fast,
            _ => ScanMode::Slow,
        };
        Self {
            paired,
            open: backoff,
        }
    }

    /// The scan to run for the slots without a link: `paired` if any of
    /// them has a half, `open` if any has none.
    pub fn mode(self, paired: bool, open: bool) -> ScanMode {
        let wanted = [(paired, self.paired), (open, self.open)];
        let has = |mode| wanted.contains(&(true, mode));
        if has(ScanMode::Fast) {
            ScanMode::Fast
        } else if has(ScanMode::Slow) {
            ScanMode::Slow
        } else {
            ScanMode::Stopped
        }
    }
}

/// Idle tiers of the halves, as the dongle keeps them.
///
/// Both halves share one timer: typing on either keeps both awake. The
/// dongle being on does not keep them from sleeping.
#[derive(Clone, Copy, Debug)]
pub struct SatellitePower {
    last_activity_ms: u64,
    state: PowerState,
    /// When the halves were last told to sleep.
    told_ms: u64,
}

impl SatellitePower {
    /// Starts active at `now_ms`.
    pub const fn new(now_ms: u64) -> Self {
        Self {
            last_activity_ms: now_ms,
            state: PowerState::Active,
            told_ms: now_ms,
        }
    }

    /// Reports a half that linked. One that just woke starts a new idle
    /// period, and none is sent to sleep for the time it was off. Otherwise
    /// the timer runs on, so that a link that comes and goes does not keep
    /// the halves awake.
    pub fn on_link(&mut self, now_ms: u64, policy: &PowerPolicy) {
        if self.state == PowerState::CoordinatedSleep {
            self.on_activity(now_ms);
        } else if policy.sleep_enabled() {
            let timeout = u64::from(policy.sleep_timeout_ms);
            let earliest = now_ms
                .saturating_add(LINK_GRACE_MS.min(timeout))
                .saturating_sub(timeout);
            self.last_activity_ms = self.last_activity_ms.max(earliest);
        }
    }

    /// Reports a key event.
    pub fn on_activity(&mut self, now_ms: u64) {
        self.last_activity_ms = self.last_activity_ms.max(now_ms);
        self.state = PowerState::Active;
    }

    /// Brings the tier up to date. Returns `true` when the linked halves are
    /// to be told to sleep: once per idle period, and again while one of them
    /// stays linked regardless.
    #[must_use]
    pub fn tick(&mut self, now_ms: u64, policy: &PowerPolicy, linked: bool) -> bool {
        if self.state == PowerState::CoordinatedSleep {
            let again = linked && now_ms >= self.told_ms.saturating_add(SLEEP_RETRY_MS);
            if again {
                self.told_ms = now_ms;
            }
            return again;
        }
        let idle_ms = now_ms.saturating_sub(self.last_activity_ms);
        if linked && policy.sleep_enabled() && idle_ms >= u64::from(policy.sleep_timeout_ms) {
            self.slept(now_ms);
            return true;
        }
        self.state = idle_tier(idle_ms, policy);
        false
    }

    /// Records that the halves were told to sleep for another reason.
    pub fn slept(&mut self, now_ms: u64) {
        self.state = PowerState::CoordinatedSleep;
        self.told_ms = now_ms;
    }

    /// When [`SatellitePower::tick`] must be called next.
    pub fn next_deadline_ms(&self, policy: &PowerPolicy, linked: bool) -> Option<u64> {
        if self.state == PowerState::CoordinatedSleep {
            return linked.then(|| self.told_ms.saturating_add(SLEEP_RETRY_MS));
        }
        let sleep = (linked && policy.sleep_enabled()).then_some(policy.sleep_timeout_ms);
        next_idle_tier_ms(self.state, policy)
            .into_iter()
            .chain(sleep)
            .min()
            .map(|ms| self.last_activity_ms.saturating_add(u64::from(ms)))
    }

    /// The halves' tier. It stays [`PowerState::CoordinatedSleep`] from when
    /// they are told to sleep until one is back.
    pub const fn state(&self) -> PowerState {
        self.state
    }

    /// The pace of the split links of a dongle in `dongle`, whose own policy
    /// is `own` while the halves follow `policy`.
    ///
    /// Before a sleep both ends run at full pace, so that the command and
    /// its acknowledgement do not wait.
    pub fn pace(&self, dongle: PowerState, own: &PowerPolicy, policy: &PowerPolicy) -> SplitPace {
        if dongle == PowerState::CoordinatedSleep {
            return SplitPace::ACTIVE;
        }
        SplitPace::split(tier_subrate(dongle, own), tier_subrate(self.state, policy))
    }
}

#[cfg(test)]
mod tests {
    use wren_protocol::DonglePower;

    use super::*;

    /// Explicit tiers for the timelines below, independent of factory tuning.
    const POLICY: PowerPolicy = PowerPolicy {
        short_idle_ms: 2_000,
        deep_idle_ms: 15_000,
        sleep_timeout_ms: 3_600_000,
        ..PowerPolicy::DEFAULT
    };

    fn window(pace: SplitPace) -> u16 {
        pace.factor * (pace.latency + 1)
    }

    #[test]
    fn a_dongle_that_never_idles_serves_every_event_while_the_halves_save_the_same() {
        for half in [1, 4, 16, 100] {
            let pace = SplitPace::split(1, half);
            assert_eq!(pace.factor, 1);
            assert_eq!(window(pace), window(SplitPace::shared(half)));
            assert_eq!(pace.fallback, half);
        }
        assert_eq!(SplitPace::split(1, 1), SplitPace::ACTIVE);
        assert_eq!(SplitPace::split(1, 16).latency, 79);
    }

    #[test]
    fn a_dongle_that_idles_like_the_halves_paces_the_link_as_before() {
        for factor in [1, 4, 16, 100] {
            assert_eq!(SplitPace::split(factor, factor), SplitPace::shared(factor));
        }
    }

    #[test]
    fn a_pace_stays_within_the_controller_limit() {
        for central in [0, 1, 3, 16, 500] {
            for half in [0, 1, 7, 100, 500, u16::MAX] {
                let pace = SplitPace::split(central, half);
                assert!(pace.factor >= 1);
                assert!(window(pace) <= MAX_SUBRATE_SPAN, "{central} {half}");
            }
        }
        // The dongle idles deeper than its halves: they hear all it serves.
        assert_eq!(SplitPace::split(16, 1).latency, 0);
    }

    #[test]
    fn a_link_that_does_not_take_a_pace_falls_back() {
        let pace = SplitPace::split(1, 16);
        assert_eq!(pace.attempt(0), Some((1, 79)));
        assert_eq!(pace.attempt(1), Some((16, 4)));
        assert_eq!(pace.attempt(2), Some((16, 0)));
        assert_eq!(pace.attempt(3), None);

        let shared = SplitPace::shared(16);
        assert_eq!(shared.attempt(0), Some((16, 4)));
        assert_eq!(shared.attempt(1), Some((16, 0)));
        assert_eq!(shared.attempt(2), None);

        // A dongle that idles deeper than its halves never has them skip
        // more than they were asked to.
        let deeper = SplitPace::split(16, 8);
        assert_eq!(deeper.attempt(0), Some((16, 1)));
        assert_eq!(deeper.attempt(1), Some((16, 0)));
        assert_eq!(deeper.attempt(2), None);
        let deepest = SplitPace::split(16, 1);
        assert_eq!(deepest.attempt(0), Some((16, 0)));
        assert_eq!(deepest.attempt(1), None);
    }

    #[test]
    fn a_lower_latency_than_allowed_is_taken_unless_the_fallback_saves_more() {
        let asked = (1, 79);
        assert!(pace_granted(asked, (1, 4), (1, 79)));
        assert!(pace_granted(asked, (1, 4), (1, 60)));
        assert!(!pace_granted(asked, (1, 4), (1, 4)));
        assert!(!pace_granted(asked, (1, 79), (1, 4)));
        // The pace of an earlier tier is not an answer.
        assert!(!pace_granted(asked, (1, 19), (1, 19)));

        assert!(pace_granted((16, 4), (1, 4), (16, 4)));
        assert!(pace_granted((16, 4), (1, 4), (16, 0)));
        assert!(!pace_granted((16, 4), (1, 4), (4, 4)));
        // Waking up is never settled while the half still skips more.
        assert!(!pace_granted((1, 4), (1, 79), (1, 40)));
    }

    #[test]
    fn each_end_follows_its_own_tiers() {
        let mut halves = SatellitePower::new(0);
        assert!(!halves.tick(15_000, &POLICY, true));
        let on = DonglePower::DEFAULT.over(&POLICY);
        assert_eq!(
            halves.pace(PowerState::Active, &on, &POLICY),
            SplitPace::split(1, 16)
        );
        assert_eq!(
            halves.pace(PowerState::DeepIdle, &on, &POLICY),
            SplitPace::shared(16)
        );
        assert_eq!(
            halves.pace(PowerState::CoordinatedSleep, &on, &POLICY),
            SplitPace::ACTIVE
        );
        halves.slept(15_000);
        assert_eq!(
            halves.pace(PowerState::Active, &on, &POLICY),
            SplitPace::ACTIVE
        );
    }

    #[test]
    fn halves_sleep_once_and_only_while_linked() {
        let mut halves = SatellitePower::new(0);
        assert_eq!(halves.next_deadline_ms(&POLICY, true), Some(2_000));
        assert!(!halves.tick(2_000, &POLICY, true));
        assert_eq!(halves.state(), PowerState::ShortIdle);
        assert!(!halves.tick(15_000, &POLICY, true));
        assert_eq!(halves.state(), PowerState::DeepIdle);
        assert_eq!(halves.next_deadline_ms(&POLICY, false), None);
        assert!(!halves.tick(3_600_000, &POLICY, false));

        assert_eq!(halves.next_deadline_ms(&POLICY, true), Some(3_600_000));
        assert!(halves.tick(3_600_000, &POLICY, true));
        assert_eq!(halves.state(), PowerState::CoordinatedSleep);
        assert!(!halves.tick(3_600_001, &POLICY, true));
        assert_eq!(halves.next_deadline_ms(&POLICY, false), None);

        // One that did not turn off is told again.
        assert_eq!(halves.next_deadline_ms(&POLICY, true), Some(3_605_000));
        assert!(!halves.tick(3_604_999, &POLICY, true));
        assert!(!halves.tick(3_605_000, &POLICY, false));
        assert!(halves.tick(3_605_000, &POLICY, true));
        assert!(!halves.tick(3_605_001, &POLICY, true));
    }

    #[test]
    fn a_half_that_wakes_starts_a_new_idle_period() {
        let mut halves = SatellitePower::new(0);
        assert!(halves.tick(3_600_000, &POLICY, true));
        halves.on_link(9_000_000, &POLICY);
        assert!(!halves.tick(9_000_000, &POLICY, true));
        assert_eq!(halves.state(), PowerState::Active);
        assert_eq!(halves.next_deadline_ms(&POLICY, true), Some(9_002_000));
    }

    #[test]
    fn a_relink_neither_keeps_the_halves_awake_nor_puts_them_to_sleep() {
        let mut halves = SatellitePower::new(0);
        for minute in 1..=59 {
            halves.on_link(minute * 60_000, &POLICY);
            assert!(!halves.tick(minute * 60_000, &POLICY, true));
        }
        assert!(halves.tick(3_600_000, &POLICY, true));

        // Out of reach for longer than the timeout, but not asleep.
        let mut halves = SatellitePower::new(0);
        assert!(!halves.tick(8_000_000, &POLICY, false));
        halves.on_link(8_000_000, &POLICY);
        assert!(!halves.tick(8_059_999, &POLICY, true));
        assert!(halves.tick(8_060_000, &POLICY, true));
    }

    #[test]
    fn disabled_tiers_of_the_halves_are_skipped() {
        let mut policy = PowerPolicy {
            short_idle_ms: 0,
            deep_idle_ms: 0,
            sleep_timeout_ms: 0,
            ..POLICY
        };
        let mut halves = SatellitePower::new(0);
        assert_eq!(halves.next_deadline_ms(&policy, true), None);
        assert!(!halves.tick(u64::MAX, &policy, true));
        assert_eq!(halves.state(), PowerState::Active);

        policy.sleep_timeout_ms = 60_000;
        assert_eq!(halves.next_deadline_ms(&policy, true), Some(60_000));
        assert!(halves.tick(60_000, &policy, true));
    }

    #[test]
    fn a_dongle_keeps_looking_for_its_halves_but_not_for_new_ones() {
        let on = Search::dongle(PowerState::Active, ScanMode::Stopped);
        assert_eq!(on.mode(true, false), ScanMode::Fast);
        assert_eq!(on.mode(false, true), ScanMode::Stopped);
        assert_eq!(on.mode(true, true), ScanMode::Fast);
        assert_eq!(on.mode(false, false), ScanMode::Stopped);

        let idle = Search::dongle(PowerState::DeepIdle, ScanMode::Stopped);
        assert_eq!(idle.paired, ScanMode::Slow);
        let fresh = Search::dongle(PowerState::DeepIdle, ScanMode::Fast);
        assert_eq!(fresh.paired, ScanMode::Fast);

        let off = Search::dongle(PowerState::CoordinatedSleep, ScanMode::Fast);
        assert_eq!(off, Search::both(ScanMode::Stopped));
    }
}
