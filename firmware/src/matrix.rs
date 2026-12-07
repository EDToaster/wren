use crate::{
    board::corne::MatrixPins,
    bus::{DEBOUNCE, EVENTS, Event},
};
use embassy_futures::select::select_array;
use embassy_time::{Duration, Instant, Timer};
use wren_core::Debouncer;

pub struct AsyncMatrix<'a> {
    pins: &'a mut MatrixPins,
    debounce: Debouncer<4, 6>,
}
impl<'a> AsyncMatrix<'a> {
    pub fn new(pins: &'a mut MatrixPins) -> Self {
        Self {
            pins,
            debounce: Debouncer::new(),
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
            }
            for col in &mut self.pins.cols {
                col.set_low();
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
                EVENTS.send(Event::Local(event)).await;
            }
            if self.debounce.is_settling() {
                let next = self
                    .debounce
                    .next_deadline_ms()
                    .unwrap_or(now + 1)
                    .min(now + 1);
                Timer::at(Instant::from_millis(next)).await;
            } else if self.debounce.any_pressed() {
                Timer::after(Duration::from_millis(6)).await;
            }
        }
    }
}
