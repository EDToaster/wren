//! Discrete event times are in microseconds. Pipeline stages communicate timestamped
//! records; no wall clock, threads or random scheduling enter the simulation.
use std::collections::VecDeque;
use wren_core::protocol::{
    Action, KeyCode, SplitKeyEdge, SplitPeripheralEvent, decode_split_event, encode_split_event,
};
use wren_core::{CorneMatrixMap, Debouncer, DynamicConfig, HidReport, KeymapEngine, SplitHalf};

const BASE: u64 = 7_500;
const DURATION: u64 = 4_000_000;
/// Host report queue depth, `bus::HID_QUEUE` in the firmware.
const SLOTS: usize = 64;
/// The baseline firmware's queue, which was cleared when full.
const BASELINE_SLOTS: usize = 48;

#[derive(Clone, Copy, Debug)]
enum Pattern {
    Left,
    Right,
    Alternate,
    Chord,
    Roll,
}
const PATTERNS: [Pattern; 5] = [
    Pattern::Left,
    Pattern::Right,
    Pattern::Alternate,
    Pattern::Chord,
    Pattern::Roll,
];

#[derive(Clone, Copy)]
struct Profile {
    name: &'static str,
    old_host: u64,
    new_host: u64,
    credits: usize,
    idle_factor: u64,
}
const PROFILES: [Profile; 2] = [
    Profile {
        name: "45→15",
        old_host: 45_000,
        new_host: 15_000,
        credits: 4,
        idle_factor: 4,
    },
    Profile {
        name: "30→7.5",
        old_host: 30_000,
        new_host: 7_500,
        credits: 6,
        idle_factor: 16,
    },
];

#[derive(Clone, Copy, Debug)]
struct Edge {
    pos: u8,
    down: bool,
    origin: u64,
    ready: u64,
}
impl Edge {
    fn location(self) -> (SplitHalf, usize, usize) {
        let (half, r, c) = CorneMatrixMap::matrix_position(self.pos).unwrap();
        (half, r as usize, c as usize)
    }
}

fn trace(rate: u64, pattern: Pattern) -> Vec<Edge> {
    let mut edges = Vec::new();
    let width = if matches!(pattern, Pattern::Chord | Pattern::Roll) {
        4
    } else {
        1
    };
    for tap in 0..DURATION * rate / 1_000_000 {
        let group = tap / width;
        let member = tap % width;
        // Deterministic phase variation avoids benchmarking a single radio/typing alignment.
        let at = 2_000
            + group * width * 1_000_000 / rate
            + ((group * 37) % 17) * 487
            + if matches!(pattern, Pattern::Roll) {
                member * 2_000
            } else {
                0
            };
        let pos = match pattern {
            Pattern::Left => (tap % 6) as u8,
            Pattern::Right => 6 + (tap % 6) as u8,
            Pattern::Alternate => ((tap % 2) * 6 + (tap / 2) % 6) as u8,
            Pattern::Chord | Pattern::Roll => [0, 1, 6, 7][member as usize],
        };
        for (down, origin) in [(true, at), (false, at + 16_000 + (group % 7) * 500)] {
            edges.push(Edge {
                pos,
                down,
                origin,
                ready: origin,
            });
        }
    }
    edges.sort_by_key(|e| e.origin);
    edges
}

/// At saturation, a baseline satellite's matrix producer eventually blocks
/// behind SPLIT_OUT (48) and EVENTS (32). Keep their aggregate finite; a
/// switch that closes and reopens during a stall is not a recorded tap.
struct LegacyBackpressure {
    departures: VecDeque<u64>,
    last_departure: Option<u64>,
    period: u64,
}
impl LegacyBackpressure {
    fn admit(&mut self, now: u64) -> u64 {
        while self.departures.front().is_some_and(|&t| t <= now) {
            self.departures.pop_front();
        }
        let accepted = if self.departures.len() == 48 + 32 {
            self.departures.pop_front().unwrap()
        } else {
            now
        };
        let first = 3_000 + accepted.saturating_sub(3_000).div_ceil(self.period) * self.period;
        // Even when the queues just drained, an anchor already used at this
        // instant cannot service two events.
        let departure = self
            .last_departure
            .map_or(first, |last| first.max(last + self.period));
        self.last_departure = Some(departure);
        self.departures.push_back(departure);
        accepted
    }
}

fn scan(physical: &[Edge], half: SplitHalf, optimized: bool, p: Profile) -> VecDeque<Edge> {
    let input: Vec<_> = physical
        .iter()
        .copied()
        .filter(|e| e.location().0 == half)
        .collect();
    let mut raw = [[false; 6]; 4];
    let mut origin = [[0; 6]; 4];
    let mut deb = Debouncer::<4, 6>::new();
    let mut out = VecDeque::new();
    let mut index = 0;
    let mut next = input.first().map(|e| e.origin);
    let mut last_change = 0;
    let mut bound = LegacyBackpressure {
        departures: VecDeque::new(),
        last_departure: None,
        period: p.idle_factor * BASE,
    };
    while let Some(now) = next {
        let mut resume = now;
        while let Some(&e) = input.get(index).filter(|e| e.origin <= now) {
            let (_, row, col) = e.location();
            raw[row][col] = e.down;
            origin[row][col] = e.origin;
            last_change = e.origin;
            index += 1;
        }
        for e in deb.update(&raw, now / 1_000) {
            let pos = CorneMatrixMap::key_index(half, e.row, e.col).unwrap();
            if !optimized && half == SplitHalf::Right {
                resume = bound.admit(resume);
            }
            out.push_back(Edge {
                pos,
                down: e.pressed,
                origin: origin[e.row as usize][e.col as usize],
                ready: resume,
            });
        }
        next = if deb.is_settling() || deb.any_pressed() {
            let period = if deb.is_settling() {
                1_000
            } else if !optimized {
                6_000
            } else {
                match now - last_change {
                    0..50_000 => 1_000,
                    50_000..300_000 => 3_000,
                    _ => 6_000,
                }
            };
            Some(resume + period)
        } else {
            input.get(index).map(|e| e.origin.max(resume)) // GPIO wake
        };
    }
    out
}

fn relay(mut input: VecDeque<Edge>, p: Profile, optimized: bool) -> Vec<Edge> {
    let mut result = Vec::new();
    let mut seq = 0_u8;
    let mut held = 0_u32;
    let mut anchor = 3_000; // fixed phase relative to host and matrix
    let mut factor = p.idle_factor;
    let mut continuation = 0_u8;
    let mut reconcile_at = None;
    while !input.is_empty() {
        if reconcile_at == Some(anchor) {
            factor = 1;
        }
        if input.front().unwrap().ready <= anchor {
            let n = input
                .iter()
                .take(if optimized { 8 } else { 1 })
                .take_while(|e| e.ready <= anchor)
                .count();
            let batch: Vec<_> = input.drain(..n).collect();
            let pack = |e: &Edge| {
                let (_, r, c) = e.location();
                SplitKeyEdge::new(r as u8, c as u8, e.down)
            };
            let event = if optimized {
                for e in batch.iter().map(pack) {
                    if e.pressed() {
                        held |= e.mask_bit();
                    } else {
                        held &= !e.mask_bit();
                    }
                }
                let event = SplitPeripheralEvent::KeyBatch {
                    seq,
                    pressed_mask: held,
                    edges: batch.iter().map(pack).collect(),
                };
                seq = seq.wrapping_add(1);
                // First data opens three unsubrated anchors, enough for a two-event LL update.
                continuation = 3;
                reconcile_at.get_or_insert(anchor + 2 * BASE);
                event
            } else {
                let e = pack(&batch[0]);
                SplitPeripheralEvent::KeyEvent {
                    row: e.row(),
                    col: e.col(),
                    pressed: e.pressed(),
                }
            };
            let mut wire = [0; 20];
            let decoded =
                decode_split_event(encode_split_event(&event, &mut wire).unwrap()).unwrap();
            let decoded_edges: Vec<_> = match decoded {
                SplitPeripheralEvent::KeyEvent { row, col, pressed } => {
                    vec![SplitKeyEdge::new(row, col, pressed)]
                }
                SplitPeripheralEvent::KeyBatch { edges, .. } => edges.to_vec(),
                _ => unreachable!(),
            };
            // Metadata follows the edge for latency accounting; keyboard state comes from the wire.
            result.extend(
                batch
                    .into_iter()
                    .zip(decoded_edges)
                    .map(|(physical, e)| Edge {
                        pos: CorneMatrixMap::key_index(SplitHalf::Right, e.row(), e.col()).unwrap(),
                        down: e.pressed(),
                        ready: anchor,
                        ..physical
                    }),
            );
        }
        let stride = if continuation > 0 {
            continuation -= 1;
            1
        } else {
            factor
        };
        anchor += BASE * stride;
    }
    result
}

#[derive(Debug)]
struct Stats {
    quantiles: [u64; 3],
    drain: u64,
    lost: usize,
    stuck: bool,
    changes: [Vec<bool>; 12],
    throughput: f64,
}
impl Stats {
    fn verify_lossless(&self, input: &[Edge]) {
        assert_eq!(self.lost, 0, "missing semantic reports");
        assert!(!self.stuck, "host left with keys held");
        for (pos, stream) in self.changes.iter().enumerate() {
            let expected: Vec<_> = input
                .iter()
                .filter(|e| e.pos as usize == pos)
                .map(|e| e.down)
                .collect();
            assert_eq!(
                stream, &expected,
                "host-observed transitions for position {pos}"
            );
        }
    }
}

fn simulate(input: &[Edge], p: Profile, optimized: bool) -> Stats {
    let mut config = DynamicConfig::corne_default();
    for pos in 0..12 {
        config
            .set_key(0, pos, Action::key(KeyCode(4 + pos as u16)))
            .unwrap();
    }
    let left = scan(input, SplitHalf::Left, optimized, p);
    let right = relay(scan(input, SplitHalf::Right, optimized, p), p, optimized);
    let mut merged: Vec<_> = left.into_iter().chain(right).collect();
    merged.sort_by_key(|e| e.ready);
    let mut engine = KeymapEngine::new();
    let mut reports = VecDeque::new();
    for e in merged {
        for report in engine
            .handle_key_event(e.pos, e.down, e.ready / 1_000, &config)
            .reports
        {
            reports.push_back((e, report));
        }
    }

    let slots = if optimized { SLOTS } else { BASELINE_SLOTS };
    let mut queue = VecDeque::with_capacity(slots);
    let mut latencies = vec![];
    let mut last = HidReport::EMPTY;
    let mut changes = std::array::from_fn(|_| Vec::new());
    let mut anchor = 4_000;
    let mut end = anchor;
    let mut drops = input.len() - reports.len(); // physical transitions not captured during backpressure
    while !reports.is_empty() || !queue.is_empty() {
        while reports.front().is_some_and(|(e, _)| e.ready <= anchor) {
            let item = reports.pop_front().unwrap();
            if queue.len() == slots {
                if optimized {
                    // `bus::push_report`: evict the single oldest report.
                    drops += 1;
                    queue.pop_front();
                } else {
                    drops += queue.len();
                    queue.clear();
                }
            }
            queue.push_back(item);
        }
        for _ in 0..if optimized { p.credits } else { 1 } {
            let Some((e, report)) = queue.pop_front() else {
                break;
            };
            for (pos, stream) in changes.iter_mut().enumerate() {
                let usage = pos as u8 + 4;
                let down = report.keys.contains(&usage);
                if down != last.keys.contains(&usage) {
                    stream.push(down);
                }
            }
            last = report;
            latencies.push(anchor - e.origin);
            end = anchor;
        }
        anchor += if optimized { p.new_host } else { p.old_host };
    }
    let sent = latencies.len();
    assert_eq!(
        sent + drops,
        input.len(),
        "plain-key workload must generate one report per physical edge"
    );
    latencies.sort_unstable();
    Stats {
        quantiles: [50, 95, 99].map(|q| latencies[(q * sent).div_ceil(100) - 1]),
        drain: end - input.last().unwrap().origin,
        lost: drops,
        stuck: !last.is_empty(),
        changes,
        throughput: sent as f64 * 1e6 / (end - input[0].origin) as f64,
    }
}

pub fn bench() {
    println!(
        "BLE HID model — each cell before→after; interval in ms, latency in ms, delivered reports/s"
    );
    println!(
        "host ms    pattern    taps/s    p50        p95         p99         drain       drops       reports/s"
    );
    for p in PROFILES {
        for pattern in PATTERNS {
            for rate in [10, 20, 40] {
                let input = trace(rate, pattern);
                let a = simulate(&input, p, false);
                let b = simulate(&input, p, true);
                b.verify_lossless(&input);
                let ms = |v: u64| v as f64 / 1000.;
                print!(
                    "{:<10} {:<10} {:>3}  ",
                    p.name,
                    format!("{pattern:?}"),
                    rate
                );
                for (x, y) in a
                    .quantiles
                    .into_iter()
                    .chain([a.drain])
                    .zip(b.quantiles.into_iter().chain([b.drain]))
                {
                    print!("{:>6.1}→{:<5.1} ", ms(x), ms(y));
                }
                println!(
                    "{:>3}→{:<3} {:>8.1}→{:<5.1}",
                    a.lost, b.lost, a.throughput, b.throughput
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optimized_delivers_each_physical_edge_and_improves_latency() {
        for p in PROFILES {
            for pattern in PATTERNS {
                for rate in [10, 20, 40] {
                    let input = trace(rate, pattern);
                    let before = simulate(&input, p, false);
                    let after = simulate(&input, p, true);
                    after.verify_lossless(&input);
                    assert!(
                        before
                            .quantiles
                            .iter()
                            .zip(after.quantiles)
                            .all(|(&a, b)| b < a)
                            && after.drain < before.drain,
                        "{} {pattern:?} {rate}: {before:?} vs {after:?}",
                        p.name
                    );
                }
            }
        }
    }
}
