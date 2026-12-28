//! Screen and touch run on the thread executor. Only latest-state signals
//! and a bounded, nonblocking command queue cross into the keyboard.

mod panel;
mod touch;

use crate::bus::{
    Queue,
    screen::{COMMANDS, LOOK, MODEL},
};
use core::future::pending;
use embassy_futures::{
    join::join,
    select::{Either5, select5},
    yield_now,
};
use embassy_nrf::{bind_interrupts, pac, peripherals, spim, twim};
use embassy_sync::{blocking_mutex::raw::ThreadModeRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use wren_ui::{Ui, panel::Contact};

pub(crate) use panel::Panel;
pub(crate) use touch::Touch;

bind_interrupts!(struct Irqs {
    SPIM3 => spim::InterruptHandler<peripherals::SPI3>;
    TWISPI0 => twim::InterruptHandler<peripherals::TWISPI0>;
});

static STOP: Signal<ThreadModeRawMutex, ()> = Signal::new();
static ASLEEP: Signal<ThreadModeRawMutex, ()> = Signal::new();
static REPORTS: Queue<(Contact, u64), 8> = Queue::new();

fn input_ready() -> bool {
    STOP.signaled() || MODEL.signaled() || LOOK.signaled() || !REPORTS.is_empty()
}

#[embassy_executor::task]
pub(crate) async fn run(panel: Panel, touch: Touch) -> ! {
    join(display(panel), touch.run()).await;
    pending().await
}

async fn deadline(wake: Option<u64>) {
    match wake {
        Some(ms) => Timer::at(Instant::from_ticks(Duration::from_millis(ms).as_ticks())).await,
        None => pending().await,
    }
}

async fn display(mut panel: Panel) {
    // SAFETY: only the unique SPI3 owner can spawn this boot-long task.
    let banks = unsafe { panel::Bank::take() };
    let mut ui = Ui::new();
    if panel.init(&mut banks[0]).await.is_err() {
        force_off();
        return;
    }
    let mut wake = Some(0);
    loop {
        let event = select5(
            STOP.wait(),
            MODEL.wait(),
            LOOK.wait(),
            REPORTS.ready_to_receive(),
            deadline(wake),
        )
        .await;
        let look = match event {
            Either5::First(()) => break,
            Either5::Second(model) => {
                ui.set_model(&model, Instant::now().as_millis());
                LOOK.try_take()
            }
            Either5::Third(look) => Some(look),
            _ => None,
        };
        if let Some(look) = look {
            ui.set_screen(look.screen);
            ui.set_backlight(look.brightness, look.off_after_min);
        }
        while let Ok((point, at)) = REPORTS.try_receive() {
            match point {
                Contact::Point(x, y) => ui.touch(Some((x, y)), at),
                Contact::Lift => ui.touch(None, at),
                Contact::Cancel => ui.cancel_touch(),
            }
        }
        let now = Instant::now().as_millis();
        wake = ui.refresh(now);
        while let Some(cmd) = ui.next_command() {
            let _ = COMMANDS.try_send(cmd);
        }
        yield_now().await;
        let brightness = ui.backlight(now);
        if panel.draw(&mut ui, banks, brightness).await.is_err() {
            force_off();
            return;
        }
    }
    if panel.sleep(&mut banks[0]).await.is_err() {
        force_off();
    }
    ASLEEP.signal(());
    // Keep the pins driven in System OFF.
    pending::<()>().await;
}

pub(crate) async fn shutdown() {
    STOP.signal(());
    if with_timeout(Duration::from_millis(600), ASLEEP.wait())
        .await
        .is_err()
    {
        force_off();
    }
}

// No awaits or driver assumptions on a panic or shutdown timeout.
pub(crate) fn force_off() {
    pac::PWM1.enable().write(|w| w.set_enable(false));
    for (port, index) in [(pac::P1, 11), (pac::P0, 29)] {
        port.outclr().write(|w| w.set_pin(index, true));
        port.dirset().write(|w| w.set_pin(index, true));
    }
    pac::P0
        .pin_cnf(2)
        .modify(|w| w.set_sense(pac::gpio::vals::Sense::Disabled));
}

pub(crate) fn arm_wake() {
    use pac::gpio::vals::Sense;
    // A stuck IRQ must not immediately restart the dongle in a loop.
    let sense = if pac::P0.in_().read().pin(2) {
        Sense::Low
    } else {
        Sense::Disabled
    };
    pac::P0.pin_cnf(2).modify(|w| w.set_sense(sense));
}
