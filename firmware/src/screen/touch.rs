//! CST816 point mode. Touch reads have their own future so clock
//! stretching on a broken bus cannot stop the display or the keyboard.

use core::{future::Future, pin::pin};
use embassy_futures::select::select;
use embassy_nrf::{
    Peri,
    gpio::{Input, Level, Output, OutputDrive, Pull},
    interrupt::{
        Priority,
        typelevel::{self, Interrupt as _},
    },
    pac::{TWIM0, twim::vals::Enable},
    peripherals::*,
    twim::{self, Twim},
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use static_cell::StaticCell;
use wren_ui::panel::{Contact, contact};

use super::{Irqs, REPORTS, WAKE, wait_stopped};

const ADDRESS: u8 = 0x15;

fn request_stop() {
    TWIM0.intenclr().write(|w| w.0 = u32::MAX);
    TWIM0.shorts().write(|_| ());
    TWIM0.tasks_stop().write_value(1);
}

fn finish_stop() -> bool {
    if TWIM0.events_stopped().read() != 0 {
        TWIM0.enable().write(|w| w.set_enable(Enable::Disabled));
        return true;
    }

    // SCL held low: STOP cannot finish and ENABLE must not be cleared
    // mid-byte. Reset the whole block (Nordic DevZone case 206871).
    let scl = TWIM0.psel().scl().read();
    let sda = TWIM0.psel().sda().read();
    let frequency = TWIM0.frequency().read();
    // SAFETY: TWISPI0 belongs exclusively to this driver. POWER is not
    // exposed by the PAC. The read drains the write before power returns.
    unsafe {
        let power = TWIM0.as_ptr().wrapping_byte_add(0xffc).cast::<u32>();
        power.write_volatile(0);
        power.read_volatile();
        power.write_volatile(1);
    }
    if TWIM0.enable().read().enable() != Enable::Disabled {
        return false;
    }
    TWIM0.psel().scl().write_value(scl);
    TWIM0.psel().sda().write_value(sda);
    TWIM0.frequency().write_value(frequency);
    true
}

pub(super) fn stop() {
    if TWIM0.enable().read().enable() == Enable::Enabled {
        request_stop();
        wait_stopped(|| TWIM0.events_stopped().read() != 0);
        if !finish_stop() {
            crate::board::corne::sys_reset();
        }
    }
}

async fn transfer(op: impl Future<Output = Result<(), twim::Error>>) -> Result<(), twim::Error> {
    // Enable only during a transaction, so shutdown can distinguish idle
    // from a pending transfer even when the HAL has cleared STOPPED.
    TWIM0.enable().write(|w| w.set_enable(Enable::Enabled));
    let mut op = pin!(op);
    let result = with_timeout(Duration::from_millis(20), &mut op)
        .await
        .unwrap_or(Err(twim::Error::Timeout));
    if result.is_ok() {
        TWIM0.enable().write(|w| w.set_enable(Enable::Disabled));
    } else {
        // Embassy returns on NAK after requesting STOP, not after STOPPED.
        // Keep the operation pinned until DMA is quiescent, even on timeout.
        request_stop();
        Timer::after_millis(1).await;
        if !finish_stop() {
            // If even the peripheral reset failed, hold the DMA buffer
            // until shutdown. Never reboot a working keyboard from here.
            core::future::pending::<()>().await;
        }
    }
    result
}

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
        let bus = Twim::new(
            twim,
            Irqs,
            sda,
            scl,
            twim::Config::default(),
            TX.init([0; 2]),
        );
        TWIM0.enable().write(|w| w.set_enable(Enable::Disabled));
        Self {
            bus,
            rst: Output::new(rst, Level::Low, OutputDrive::Standard),
            irq: Input::new(irq, Pull::Up),
        }
    }

    pub(super) async fn init(&mut self) -> Result<(), twim::Error> {
        self.rst.set_low();
        Timer::after_millis(100).await;
        self.rst.set_high();
        Timer::after_millis(100).await;
        // DisAutoSleep, point interrupts only (touch/change), no
        // automatic reset on a long hold without a chip gesture.
        for setting in [[0xfe, 0x07], [0xfa, 0x60], [0xfb, 0], [0xfc, 0]] {
            transfer(self.bus.write(ADDRESS, &setting)).await?;
        }
        Ok(())
    }

    pub(super) async fn irq_settled(&mut self) -> bool {
        // Watch for a low pulse throughout the quiet interval, not just
        // at its endpoints. A held line cannot extend the overall deadline.
        let quiet = async {
            loop {
                self.irq.wait_for_high().await;
                if with_timeout(Duration::from_millis(10), self.irq.wait_for_low())
                    .await
                    .is_err()
                    && self.irq.is_high()
                {
                    return;
                }
            }
        };
        with_timeout(Duration::from_millis(100), quiet)
            .await
            .is_ok()
    }

    async fn connect(&mut self) {
        loop {
            for _ in 0..3 {
                if self.init().await.is_ok() {
                    return;
                }
            }
            // No polling for absent hardware. Only a new edge or a new
            // screen wake should start another batch of reset pulses.
            WAKE.reset();
            select(self.irq.wait_for_falling_edge(), WAKE.wait()).await;
        }
    }

    pub(super) async fn run(&mut self) -> ! {
        self.connect().await;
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
            let read = self.bus.write_read(ADDRESS, &[0x02], &mut bytes);
            if transfer(read).await.is_err() {
                report(Contact::Cancel);
                self.connect().await;
                down = false;
                continue;
            }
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
