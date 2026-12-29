//! Panic policy: reset, but never loop.
//!
//! A panic resets the chip, so a transient fault costs a reconnect instead of
//! leaving the keyboard spinning at full CPU current until the battery is
//! flat. A fault that recurs on every boot would turn that into a reset loop
//! with the radio coming up each time, so rapid panics are counted in
//! `GPREGRET2` and the third in a row enters System OFF instead. That System
//! OFF arms no key wake, so a held or stuck key cannot restart the loop:
//! the reset button or plugging in USB starts over with a clean count.
//! With USB already attached it enters the UF2 bootloader instead, which does
//! not loop either and lets a board be reflashed without its reset button.
//! A HardFault or an unexpected interrupt takes the same path as a panic.
//!
//! `GPREGRET` is left alone: the Adafruit bootloader reads its DFU magics
//! (0xB1, 0xA8, 0x4E, 0x57, 0x6D) there. It does not use `GPREGRET2`.

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_nrf::pac;
use embassy_time::{Duration, Timer};

/// Upper nibble tags the count, so a stray value is not taken for one.
const TAG: u8 = 0xA0;
const TAG_MASK: u8 = 0xF0;
/// Consecutive rapid panics after which the chip stays off.
const LIMIT: u8 = 3;
/// Uptime after which a boot counts as healthy and the count is cleared.
pub const HEALTHY_AFTER: Duration = Duration::from_secs(10);

fn count() -> u8 {
    let raw = pac::POWER.gpregret2().read().gpregret();
    if raw & TAG_MASK == TAG {
        raw & !TAG_MASK
    } else {
        0
    }
}

fn set_count(n: u8) {
    let value = if n == 0 { 0 } else { TAG | n.min(0x0F) };
    pac::POWER.gpregret2().write(|w| w.set_gpregret(value));
}

/// Called first thing at boot. Only a soft reset (the panic handler's own
/// `sys_reset`, or the bootloader handing over) continues a count; a power-on,
/// pin reset, watchdog, lockup or wake from System OFF starts afresh.
pub fn on_boot() {
    let reason = pac::POWER.resetreas().read();
    WOKE_FROM_OFF.store(reason.off(), Ordering::Relaxed);
    if !reason.sreq() || reason.resetpin() || reason.off() || reason.vbus() {
        set_count(0);
    }
    // RESETREAS is cumulative until written back; the bootloader leaves it.
    pac::POWER.resetreas().write_value(reason);
}

/// Set by [`on_boot`] before it clears `RESETREAS`.
static WOKE_FROM_OFF: AtomicBool = AtomicBool::new(false);

/// This boot is a key waking the half from System OFF (`RESETREAS.OFF`, a
/// GPIO `DETECT`), as opposed to a power-on, the reset pin, USB or a panic.
pub fn woke_from_off() -> bool {
    WOKE_FROM_OFF.load(Ordering::Relaxed)
}

/// Clears the count once this boot has stayed up for [`HEALTHY_AFTER`].
/// Never returns, so it can sit beside the other boot-long futures.
pub async fn healthy() -> ! {
    Timer::after(HEALTHY_AFTER).await;
    set_count(0);
    core::future::pending().await
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fault()
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    fault()
}

#[cortex_m_rt::exception]
unsafe fn DefaultHandler(_: i16) -> ! {
    fault()
}

/// Bounded reset for every unrecoverable fault; RAM power is restored on
/// either path.
fn fault() -> ! {
    cortex_m::interrupt::disable();
    let n = count().saturating_add(1);
    set_count(n);
    if n >= LIMIT {
        set_count(0);
        if pac::POWER.usbregstatus().read().vbusdetect() {
            crate::board::corne::enter_bootloader();
        }
        crate::board::corne::panic_system_off();
    }
    crate::board::corne::sys_reset()
}
