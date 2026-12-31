use crate::{
    board::corne::MatrixPins,
    bus::{DEBOUNCE, EVENTS, Event},
    diag,
};
use embassy_futures::select::select_array;
use embassy_time::{Duration, Instant, Timer};
use wren_core::Debouncer;

/// Held-key rescan period by time since the last debounced edge: rolls and
/// chords right after an edge get the full 1 ms resolution, and a key held
/// for a while is never scanned less often than the old fixed 6 ms, so a
/// tap made while holding Shift is seen at least as quickly as before.
const HOLD_FAST_WINDOW_MS: u64 = 50;
const HOLD_MID_WINDOW_MS: u64 = 300;
const HOLD_FAST_PERIOD_MS: u64 = 1;
const HOLD_MID_PERIOD_MS: u64 = 3;
const HOLD_SLOW_PERIOD_MS: u64 = 6;

fn hold_period_ms(since_edge_ms: u64) -> u64 {
    if since_edge_ms < HOLD_FAST_WINDOW_MS {
        HOLD_FAST_PERIOD_MS
    } else if since_edge_ms < HOLD_MID_WINDOW_MS {
        HOLD_MID_PERIOD_MS
    } else {
        HOLD_SLOW_PERIOD_MS
    }
}

/// `Instant::from_millis` rounds down to the preceding RTC tick, which would
/// wake a debounce deadline early and cost an extra scan; round up instead,
/// as the coordinator does.
fn at_ms(ms: u64) -> Instant {
    Instant::from_ticks(Duration::from_millis(ms).as_ticks())
}

pub struct AsyncMatrix<'a> {
    pins: &'a mut MatrixPins,
    debounce: Debouncer<4, 6>,
    last_edge_ms: u64,
}
impl<'a> AsyncMatrix<'a> {
    pub fn new(pins: &'a mut MatrixPins) -> Self {
        Self {
            pins,
            debounce: Debouncer::new(),
            last_edge_ms: 0,
        }
    }
    pub async fn run(&mut self) -> ! {
        loop {
            if !self.debounce.any_pressed() && !self.debounce.is_settling() {
                for col in &mut self.pins.cols {
                    col.set_high();
                }
                // Pin wait futures use the shared GPIOTE PORT interrupt. Dropping
                // the losing waits disarms their SENSE bits.
                select_array(self.pins.rows.each_mut().map(|r| r.wait_for_high())).await;
                diag::matrix_wake();
                // Otherwise the previous scan already left every column low.
                for col in &mut self.pins.cols {
                    col.set_low();
                }
            }
            let mut raw = [[false; 6]; 4];
            for (c, col) in self.pins.cols.iter_mut().enumerate() {
                col.set_high();
                // Busy settling for 6 us, only during a scan; RTC1's tick is ~31 us.
                cortex_m::asm::delay(64 * 6);
                for (i, pin) in self.pins.rows.iter().enumerate() {
                    raw[i][c] = pin.is_high();
                }
                col.set_low();
            }
            if let Some((press, release)) = DEBOUNCE.try_get() {
                self.debounce.set_timing(press, release);
            }
            let now = Instant::now().as_millis();
            for event in self.debounce.update(&raw, now) {
                self.last_edge_ms = now;
                EVENTS.send(Event::Local(event)).await;
            }
            if self.debounce.is_settling() {
                let next = self
                    .debounce
                    .next_deadline_ms()
                    .unwrap_or(now + 1)
                    .min(now + 1);
                Timer::at(at_ms(next)).await;
            } else if self.debounce.any_pressed() {
                let period = hold_period_ms(now.saturating_sub(self.last_edge_ms));
                Timer::at(at_ms(now + period)).await;
            }
        }
    }
}
