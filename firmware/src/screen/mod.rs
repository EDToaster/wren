//! Screen and touch run on the thread executor. Only latest-state signals
//! and a bounded, nonblocking command queue cross into the keyboard.

mod panel;
mod touch;

use crate::bus::{
    Queue,
    screen::{COMMANDS, LOOK, MODEL},
};
use core::{future::pending, pin::pin};
use embassy_futures::{
    join::join,
    select::{Either5, select, select5},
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
static ASLEEP: Signal<ThreadModeRawMutex, bool> = Signal::new();
static WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();
// Touch reports every 10 ms and waits here while a frame is finished.
// Overflow cancels the gesture, so hold several full frames' worth.
static REPORTS: Queue<(Contact, u64), 24> = Queue::new();

#[embassy_executor::task]
pub(crate) async fn run(mut panel: Panel, mut touch: Touch) -> ! {
    // SAFETY: only the unique SPI3 owner can spawn this boot-long task.
    let banks = unsafe { panel::Bank::take() };
    // Stop polling touch when the display loop exits, but keep its DMA
    // buffers pinned until TWIM has stopped. Keep the pins driven in OFF.
    let result = {
        let mut contacts = pin!(touch.run());
        let result = select(display(&mut panel, banks), &mut contacts).await;
        touch::stop();
        result
    };
    let display_ok = matches!(result, embassy_futures::select::Either::First(Ok(())));
    if !display_ok {
        // If the display failed earlier, check wake at shutdown, not now.
        force_off();
        STOP.wait().await;
    }
    // Sleep can interrupt any part of recovery. Finish a fresh setup
    // alongside panel sleep so a stale success cannot strand us in OFF.
    let (sleep_failed, setup) = join(
        async { display_ok && panel.sleep(&mut banks[0]).await.is_err() },
        touch.init(),
    )
    .await;
    if sleep_failed {
        force_off();
    }
    ASLEEP.signal(setup.is_ok() && touch.irq_settled().await);
    pending().await
}

async fn deadline(wake: Option<u64>) {
    match wake {
        Some(ms) => Timer::at(Instant::from_ticks(Duration::from_millis(ms).as_ticks())).await,
        None => pending().await,
    }
}

async fn display(
    panel: &mut Panel,
    banks: &mut [panel::Bank; panel::BANKS],
) -> Result<(), panel::Error> {
    let mut ui = Ui::new();
    panel.init(&mut banks[0]).await?;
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
        // Whatever woke us, take the newest of both: a frame drawn now must
        // not show a state that is already replaced.
        let (status, look) = match event {
            Either5::First(()) => return Ok(()),
            Either5::Second(status) => (Some(status), LOOK.try_take()),
            Either5::Third(look) => (MODEL.try_take(), Some(look)),
            _ => (MODEL.try_take(), LOOK.try_take()),
        };
        if let Some(status) = status {
            ui.set_status(&status, Instant::now().as_millis());
        }
        if let Some(look) = look {
            ui.set_screen(look.screen);
            ui.set_backlight(look.brightness, look.off_after_min);
            ui.set_names(&look.names);
        }
        while let Ok((point, at)) = REPORTS.try_receive() {
            match point {
                Contact::Point(x, y) => ui.touch(Some((x, y)), at),
                Contact::Lift => ui.touch(None, at),
                Contact::Cancel => ui.cancel_touch(),
            }
        }
        let mut now = Instant::now().as_millis();
        wake = ui.refresh(now);
        while let Some(cmd) = ui.next_command() {
            let _ = COMMANDS.try_send(cmd);
        }
        yield_now().await;
        // If the coordinator already answered a command we just sent (or new
        // state arrived while yielding), fold it into this frame instead of
        // painting an intermediate one first.
        let (status, look) = (MODEL.try_take(), LOOK.try_take());
        if status.is_some() || look.is_some() {
            now = Instant::now().as_millis();
            if let Some(status) = status {
                ui.set_status(&status, now);
            }
            if let Some(look) = look {
                ui.set_screen(look.screen);
                ui.set_backlight(look.brightness, look.off_after_min);
                ui.set_names(&look.names);
            }
            wake = ui.refresh(now);
            while let Some(cmd) = ui.next_command() {
                let _ = COMMANDS.try_send(cmd);
            }
        }
        let brightness = ui.backlight(now);
        panel.draw(&mut ui, banks, brightness).await?;
        if brightness != 0 {
            ui.light_on(Instant::now().as_millis());
        }
    }
}

pub(crate) async fn shutdown() {
    STOP.signal(());
    if with_timeout(Duration::from_millis(600), ASLEEP.wait()).await != Ok(true) {
        // The dongle has no matrix wake pins. With USB and BLE tasks
        // already gone, restart rather than sleep with no working wake.
        force_off();
        crate::board::corne::sys_reset();
    }
}

// A fault may have disabled interrupts and the time driver. Allow more
// than a full 1 kHz PWM period at 64 MHz without relying on either.
fn wait_stopped(stopped: impl Fn() -> bool) -> bool {
    for _ in 0..150 {
        if stopped() {
            return true;
        }
        cortex_m::asm::delay(64 * 10);
    }
    stopped()
}

// No more polls of either driver on a panic or shutdown timeout.
pub(crate) fn force_off() {
    // A timeout may have interrupted a CST816 reset pulse.
    pac::P0.outset().write(|w| w.set_pin(3, true));
    pac::P0.dirset().write(|w| w.set_pin(3, true));
    touch::stop();
    panel::stop();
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
    // The line already settled high. A touch arriving since then should
    // wake us immediately, not disable wake for this whole sleep.
    pac::P0.pin_cnf(2).modify(|w| w.set_sense(Sense::Low));
}
