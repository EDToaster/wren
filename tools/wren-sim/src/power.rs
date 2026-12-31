//! Integrate charge between input events and real power-manager deadlines.
//! Times: ms; current: µA; charge: µC. See README for calibration and limitations.
use wren_core::protocol::{PowerPolicy, PowerState};
use wren_core::{PowerManager, ScanMode};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const RX_1M: f64 = 4.6;
const RX_2M: f64 = 5.2;
const TX_HOST: f64 = 4.8;
const TX_SPLIT: f64 = 3.1;
const BOARD_UA: f64 = 18.;
const ON_FLOOR: f64 = 2.77; // full RAM, RTC/VDDH allowance; oscillator accounted separately
const OFF_FLOOR: f64 = 1.;
const SCAN_UC: f64 = 0.45; // estimated full scan incl. GPIO reads, timer and executor

#[derive(Clone, Copy)]
enum Event {
    Split(bool),
    Key { right: bool, down: bool },
}

fn workday() -> Vec<(u64, Event)> {
    let mut trace = vec![
        (2 * HOUR, Event::Split(false)),
        (2 * HOUR + HOUR / 2, Event::Split(true)),
    ];
    for hour in 0..8 {
        if hour == 4 {
            continue;
        } // lunch
        // 45 minutes on task per hour, a 12-second typing burst each minute at 5 taps/s.
        for minute in 0..45 {
            for tap in 0..60 {
                let at = hour * HOUR + minute * 60_000 + tap * 200 + 10;
                let right = tap % 2 == 1 && !(2 * HOUR..(2 * HOUR + HOUR / 2)).contains(&at);
                trace.push((at, Event::Key { right, down: true }));
                trace.push((at + 35, Event::Key { right, down: false }));
            }
        }
    }
    trace.sort_by_key(|item| item.0);
    trace
}

#[derive(Clone, Copy)]
enum Radio {
    Host,
    SplitCentral,
    SplitPeripheral,
}

impl Radio {
    fn ua(self, interval_ms: f64, rc: bool) -> f64 {
        // Reference charges from ZMK profiler current × assumed reference event spacing.
        // Split central cannot skip via peripheral latency; host/satellite can skip 30.
        let (reference_uc, tx, rx, listens_early) = match self {
            Self::Host => (23. * 7.5 * 31. / 1000., TX_HOST, RX_1M, true),
            Self::SplitCentral => (490. * 7.5 / 1000., TX_SPLIT, RX_2M, false),
            Self::SplitPeripheral => (20. * 7.5 * 31. / 1000., TX_SPLIT, RX_2M, true),
        };
        // Calibrate the non-airtime part against a reference 0 dBm, 1M PHY
        // empty exchange (80 µs TX + 80 µs RX). A 2M empty PDU takes 44 µs.
        let overhead_uc = reference_uc - 0.080 * (TX_HOST + RX_1M);
        let air_ms = if matches!(self, Self::Host) {
            0.080
        } else {
            0.044
        };
        let mut charge = overhead_uc + air_ms * (tx + rx);
        if listens_early {
            let local_ppm = if rc { 500. } else { 20. };
            let peer_ppm = if matches!(self, Self::Host) {
                50.
            } else {
                local_ppm
            };
            charge += rx * interval_ms * (peer_ppm + local_ppm) * 1e-6;
        }
        charge * 1000. / interval_ms
    }
}

#[derive(Clone, Copy)]
struct LegacySearch {
    armed: u64,
}
impl LegacySearch {
    fn mode(self, now: u64) -> ScanMode {
        match now - self.armed {
            0..30_000 => ScanMode::Fast,
            30_000..330_000 => ScanMode::Slow,
            _ => ScanMode::Stopped,
        }
    }
    fn deadline(self, now: u64) -> Option<u64> {
        [self.armed + 30_000, self.armed + 330_000]
            .into_iter()
            .find(|&at| at > now)
    }
}

struct Day {
    manager: PowerManager,
    policy: PowerPolicy,
    optimized: bool,
    host_ms: f64,
    split: bool,
    held: [bool; 2],
    right_busy_until: u64,
    search: LegacySearch,
    charge: [f64; 4], // left XTAL/RC, right XTAL/RC
    residence: [u64; 4],
}
impl Day {
    fn new(optimized: bool, host_ms: f64) -> Self {
        // Pinned rather than the factory policy, whose idle tiers trade
        // battery for staying awake: this compares the 2 s / 15 s / 1 h
        // retuning and the scan changes against the old firmware.
        let policy = if optimized {
            PowerPolicy {
                short_idle_ms: 2_000,
                deep_idle_ms: 15_000,
                sleep_timeout_ms: 3_600_000,
                ..PowerPolicy::DEFAULT
            }
        } else {
            PowerPolicy {
                short_idle_ms: 5_000,
                deep_idle_ms: 60_000,
                sleep_timeout_ms: 3_600_000,
                ..PowerPolicy::DEFAULT
            }
        };
        let mut day = Self {
            manager: PowerManager::central(0),
            policy,
            optimized,
            host_ms,
            split: true,
            held: [false; 2],
            right_busy_until: 0,
            search: LegacySearch { armed: 0 },
            charge: [0.; 4],
            residence: [0; 4],
        };
        day.wake(0);
        day
    }
    fn wake(&mut self, now: u64) {
        self.manager = PowerManager::central(now);
        self.manager.start(now, &self.policy);
        self.manager
            .on_host_connected(false, true, now, &self.policy);
        self.manager
            .on_split_connected(self.split, now, &self.policy);
        self.search.armed = now;
    }
    fn apply(&mut self, event: Event, now: u64) {
        match event {
            Event::Split(up) => {
                self.split = up;
                self.search.armed = now;
                self.manager.on_split_connected(up, now, &self.policy);
            }
            Event::Key { right, down } => {
                if self.manager.state() == PowerState::CoordinatedSleep {
                    self.wake(now);
                }
                self.held[right as usize] = down;
                if right {
                    self.right_busy_until = now + 30;
                } // packet + three 7.5 ms continuation anchors
                // One IRQ scan plus 1 ms cadence while an edge settles (1 ms press / 10 ms release).
                // The held-key budget below covers scans after the press has settled.
                for clock in 0..2 {
                    self.charge[2 * right as usize + clock] +=
                        SCAN_UC * if down { 1. } else { 11. };
                }
                // c60e756 re-armed fast on typing during the slow or stopped stage.
                if !self.split && self.search.mode(now) != ScanMode::Fast {
                    self.search.armed = now;
                }
                self.manager.on_activity(now, &self.policy);
            }
        }
    }
    fn current(&self, now: u64, right: bool, rc: bool) -> f64 {
        let state = self.manager.state();
        if state == PowerState::CoordinatedSleep || (right && !self.split) {
            return BOARD_UA + OFF_FLOOR;
        }
        let mut ua = BOARD_UA + ON_FLOOR + if rc { 0.7 + 7.82 / 8. } else { 0.23 };
        if self.split {
            let radio = if right {
                Radio::SplitPeripheral
            } else {
                Radio::SplitCentral
            };
            let interval = if right && self.optimized && now < self.right_busy_until {
                7.5
            } else {
                let latency = if right && self.optimized { 4. } else { 0. };
                7.5 * f64::from(self.manager.split_subrate()) * (1. + latency)
            };
            ua += radio.ua(interval, rc);
        } else {
            let mode = if self.optimized {
                self.manager.scan_mode()
            } else {
                self.search.mode(now)
            };
            ua += RX_1M * 1000. * f64::from(mode.duty_percent()) / 100.;
        }
        if !right {
            // Conservatively attend every base event during the active tier.
            let latency = if self.optimized && state != PowerState::Active {
                30.
            } else {
                0.
            };
            ua += Radio::Host.ua(self.host_ms * (1. + latency), rc);
        }
        if self.held[right as usize] {
            ua += SCAN_UC * 1000. / if self.optimized { 1. } else { 6. };
        }
        ua
    }
    fn advance(&mut self, from: u64, until: u64) {
        let duration = until - from;
        self.residence[self.manager.state() as usize] += duration;
        for index in 0..4 {
            self.charge[index] +=
                self.current(from, index >= 2, index % 2 == 1) * duration as f64 / 1000.;
        }
    }
    fn run(&mut self, trace: &[(u64, Event)]) {
        let mut events = trace.iter().copied().peekable();
        let mut now = 0;
        while now < DAY {
            let deadline = self.manager.next_deadline_ms(&self.policy).unwrap_or(DAY);
            let legacy_deadline = (!self.optimized && !self.split)
                .then(|| self.search.deadline(now))
                .flatten()
                .unwrap_or(DAY);
            let busy_deadline = if self.right_busy_until > now {
                self.right_busy_until
            } else {
                DAY
            };
            let next = DAY
                .min(deadline)
                .min(legacy_deadline)
                .min(busy_deadline)
                .min(events.peek().map_or(DAY, |e| e.0));
            self.advance(now, next);
            now = next;
            if now == deadline {
                self.manager.tick(now, &self.policy);
                if self.manager.state() == PowerState::CoordinatedSleep {
                    self.manager.on_sleep_ack(now);
                }
            }
            while let Some(&(_, event)) = events.peek().filter(|e| e.0 == now) {
                self.apply(event, now);
                events.next();
            }
        }
    }
    fn average(&self, i: usize) -> f64 {
        self.charge[i] / (DAY as f64 / 1000.)
    }
}

pub fn bench() {
    let input = workday();
    println!("\n24 h trace, nominal 110 mAh; model projections, not hardware measurements");
    println!(
        "profile         half / LF     board µA (before→after)      board days       SoC-only µA         SoC-only days"
    );
    for (name, old_ms, new_ms) in [("BlueZ example", 45., 7.5), ("macOS example", 30., 15.)] {
        let mut old = Day::new(false, old_ms);
        let mut new = Day::new(true, new_ms);
        old.run(&input);
        new.run(&input);
        for (i, label) in ["left XTAL", "left RC", "right XTAL", "right RC"]
            .iter()
            .enumerate()
        {
            if old_ms == 30. && i >= 2 {
                continue;
            } // right has no host link
            let (a, b) = (old.average(i), new.average(i));
            let days = |ua| 110_000. / (24. * ua);
            let (soc_a, soc_b) = (a - BOARD_UA, b - BOARD_UA);
            println!(
                "{name:<16}{label:<15}{a:>7.1} → {b:<7.1}        {:>5.1} → {:<5.1}       {soc_a:>5.1} → {soc_b:<5.1}      {:>5.1} → {:<5.1}",
                days(a),
                days(b),
                days(soc_a),
                days(soc_b)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trace_integrates_one_day_including_sleep_and_connected_idle() {
        let trace = workday();
        let mut old = Day::new(false, 30.);
        let mut new = Day::new(true, 15.);
        old.run(&trace);
        new.run(&trace);
        assert_eq!(new.residence.iter().sum::<u64>(), DAY);
        assert!(new.residence[3] > 15 * HOUR && new.residence[2] > HOUR);
        assert!(new.residence[0] < old.residence[0] && new.residence[1] < old.residence[1]);
        for offset in [0, 2] {
            assert!(new.average(offset + 1) > new.average(offset));
        }
    }
}
