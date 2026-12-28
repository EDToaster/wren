//! CST816 point mode. Touch reads have their own future so clock
//! stretching on a broken bus cannot stop the display or the keyboard.

use core::{future::pending, pin::pin};
use embassy_futures::select::{Either, select};
use embassy_nrf::{
    Peri,
    gpio::{Input, Level, Output, OutputDrive, Pull},
    interrupt::{
        Priority,
        typelevel::{self, Interrupt as _},
    },
    peripherals::*,
    twim::{self, Twim},
};
use embassy_time::{Instant, Timer};
use static_cell::StaticCell;
use wren_ui::panel::{Contact, contact};

use super::{Irqs, REPORTS};

const ADDRESS: u8 = 0x15;

pub(crate) struct Touch {
    bus: Twim<'static>,
    rst: Output<'static>,
    irq: Input<'static>,
}

impl Touch {
    pub(crate) fn new(
        twim: Peri<'static, TWISPI0>,
        sda: Peri<'static, P1_15>,
        scl: Peri<'static, P1_13>,
        rst: Peri<'static, P0_03>,
        irq: Peri<'static, P0_02>,
    ) -> Self {
        typelevel::TWISPI0::set_priority(Priority::P7);
        // 100 kHz, external pull-ups on the module. TWISPI0 is shared
        // with SPI0, not the display's dedicated SPIM3.
        static TX: StaticCell<[u8; 2]> = StaticCell::new();
        Self {
            bus: Twim::new(
                twim,
                Irqs,
                sda,
                scl,
                twim::Config::default(),
                TX.init([0; 2]),
            ),
            rst: Output::new(rst, Level::Low, OutputDrive::Standard),
            irq: Input::new(irq, Pull::Up),
        }
    }

    async fn init(&mut self) -> Result<(), twim::Error> {
        self.rst.set_low();
        Timer::after_millis(100).await;
        self.rst.set_high();
        Timer::after_millis(100).await;
        // DisAutoSleep, point interrupts only (touch/change), no
        // automatic reset on a long hold without a chip gesture.
        for setting in [[0xfe, 0x07], [0xfa, 0x60], [0xfb, 0], [0xfc, 0]] {
            self.bus.write(ADDRESS, &setting).await?;
        }
        Ok(())
    }

    pub(super) async fn run(mut self) -> ! {
        if self.init().await.is_err() {
            // Optional hardware: never retry a missing device in a loop.
            pending::<()>().await;
        }
        let mut down = false;
        loop {
            let edge = self.irq.wait_for_falling_edge();
            if down {
                // Some revisions omit the last edge. A held low line must
                // not retrigger a read continuously or leave a stuck hold.
                let _ = select(edge, Timer::after_millis(30)).await;
            } else {
                edge.await;
            }
            let mut bytes = [0; 5];
            let result = {
                let mut read = pin!(self.bus.write_read(ADDRESS, &[0x02], &mut bytes));
                // Never drop an in-flight EasyDMA transfer. Keep the buffer
                // pinned until STOP even if a bad bus never releases SCL.
                match select(&mut read, Timer::after_millis(20)).await {
                    Either::First(result) => result,
                    Either::Second(_) => {
                        report(Contact::Cancel);
                        let _ = read.await;
                        Err(twim::Error::Timeout)
                    }
                }
            };
            let Ok(()) = result else {
                report(Contact::Cancel);
                if self.init().await.is_err() {
                    pending::<()>().await;
                }
                down = false;
                continue;
            };
            let point = contact(bytes);
            if down || matches!(point, Contact::Point(..)) {
                down = matches!(point, Contact::Point(..));
                report(point);
            }
        }
    }
}

fn report(point: Contact) {
    let now = Instant::now().as_millis();
    if REPORTS.try_send((point, now)).is_err() {
        REPORTS.clear();
        let _ = REPORTS.try_send((Contact::Cancel, now));
    }
}
