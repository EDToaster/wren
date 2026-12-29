#[cfg(not(feature = "xiao-ble"))]
use super::nice_nano as hw;
#[cfg(feature = "xiao-ble")]
use super::xiao_ble as hw;
use crate::bus::{EVENTS, Event, SAMPLE};
use crate::{
    ble::{self, BleStack, Irqs, Radio},
    storage::{SharedStore, Store},
};
use embassy_executor::Spawner;
use embassy_nrf::{
    Peri,
    gpio::{AnyPin, Level, OutputDrive, Pull},
    peripherals,
    saadc::{ChannelConfig, Config as AdcConfig, Oversample, Time},
};
use embassy_nrf::{
    config::{Config, HfclkSource, LfclkSource},
    gpio::{Input, Output},
    interrupt::Priority,
    pac,
    saadc::Saadc,
};

/// The pins one board module hands to [`init`].
pub(super) struct BoardPins<P, B> {
    pub(super) rows: [Peri<'static, AnyPin>; hw::ROW_PINS.len()],
    pub(super) cols: [Peri<'static, AnyPin>; hw::COL_PINS.len()],
    pub(super) led: Peri<'static, AnyPin>,
    pub(super) power: P,
    pub(super) battery: B,
}

/// The SAADC and the input this board measures its cell on.
pub(crate) struct BatteryAdc {
    saadc: Peri<'static, peripherals::SAADC>,
    input: hw::BatteryInput,
}

pub(crate) struct Board {
    pub(crate) stack: BleStack<'static>,
    pub(crate) store: &'static SharedStore,
    pub(crate) mpsl: &'static Radio,
    pub(crate) pins: MatrixPins,
    pub(crate) adc: BatteryAdc,
    pub(crate) usbd: Peri<'static, peripherals::USBD>,
    // Retain pin ownership for the whole boot: dropping Output disconnects it.
    _power: hw::Power,
    #[cfg_attr(not(feature = "split-recovery"), allow(dead_code))]
    pub(crate) led: Output<'static>,
}

#[embassy_executor::task]
async fn mpsl_task(mpsl: &'static Radio) -> ! {
    mpsl.run().await
}

pub(crate) fn init<const CENTRAL: bool>(spawner: Spawner) -> Board {
    apply_errata();
    crate::panic::on_boot();
    // Off after reset, and the HAL leaves it off. Without it every
    // instruction waits for flash, which costs both time and power.
    embassy_nrf::pac::NVMC
        .icachecnf()
        .modify(|w| w.set_cacheen(true));
    let p = embassy_nrf::init(config());
    let hw_pins: hw::Pins = hw::take!(p);
    #[cfg(feature = "screen")]
    if CENTRAL {
        use crate::screen::{Panel, Touch, run};
        let panel = Panel::new(
            p.SPI3, p.P0_05, p.P0_04, p.P1_14, p.P1_12, p.P0_29, p.PWM1, p.P1_11,
        );
        let touch = Touch::new(p.TWISPI0, p.P1_15, p.P1_13, p.P0_03, p.P0_02);
        spawner.spawn(run(panel, touch).unwrap());
    }
    let power = hw::Power::new(hw_pins.power);
    let led = Output::new(hw_pins.led, hw::LED_OFF, OutputDrive::Standard);
    let rows = hw_pins.rows.map(|pin| Input::new(pin, Pull::Down));
    let cols = hw_pins
        .cols
        .map(|pin| Output::new(pin, Level::Low, OutputDrive::Standard));
    let mut pins = MatrixPins { rows, cols };
    if hw::MIRROR_RIGHT && !CENTRAL && !cfg!(feature = "left-satellite") {
        pins.mirror();
    }
    // HAL brought up the external oscillator. Hand clock ownership to MPSL
    // before enabling it: only radio timeslots and attached USB need the HFXO.
    embassy_nrf::pac::CLOCK.tasks_hfclkstop().write_value(1);
    let mpsl = ble::mpsl(nrf_mpsl::Peripherals::new(
        p.RTC0, p.TIMER0, p.TEMP, p.PPI_CH19, p.PPI_CH30, p.PPI_CH31,
    ));
    spawner.spawn(mpsl_task(mpsl).unwrap());
    let stack = ble::stack::<CENTRAL>(
        nrf_sdc::Peripherals::new(
            p.PPI_CH17, p.PPI_CH18, p.PPI_CH20, p.PPI_CH21, p.PPI_CH22, p.PPI_CH23, p.PPI_CH24,
            p.PPI_CH25, p.PPI_CH26, p.PPI_CH27, p.PPI_CH28, p.PPI_CH29,
        ),
        p.RNG,
        mpsl,
    );
    static STORE: static_cell::StaticCell<SharedStore> = static_cell::StaticCell::new();
    let store =
        STORE.init_with(|| SharedStore::new(Store::new(nrf_mpsl::Flash::take(mpsl, p.NVMC))));
    Board {
        stack,
        store,
        mpsl,
        pins,
        adc: BatteryAdc {
            saadc: p.SAADC,
            input: hw_pins.battery,
        },
        usbd: p.USBD,
        _power: power,
        led,
    }
}

pub fn config() -> Config {
    let mut cfg = Config::default();
    // Neither the keyboard nor its maintenance image owns debug-access UICR.
    cfg.debug = embassy_nrf::config::Debug::NotConfigured;
    cfg.hfclk_source = HfclkSource::ExternalXtal;
    cfg.lfclk_source = if cfg!(feature = "rc-clock") {
        LfclkSource::InternalRC
    } else {
        LfclkSource::ExternalXtal
    };
    cfg.dcdc.reg0 = hw::REG0_DCDC;
    cfg.dcdc.reg1 = true;
    cfg.dcdc.reg0_voltage = None;
    cfg.gpiote_interrupt_priority = if cfg!(feature = "screen") {
        Priority::P7
    } else {
        Priority::P6
    };
    cfg.time_interrupt_priority = Priority::P6;
    cfg
}

pub struct MatrixPins {
    pub rows: [Input<'static>; hw::ROW_PINS.len()],
    pub cols: [Output<'static>; hw::COL_PINS.len()],
}
impl MatrixPins {
    pub fn mirror(&mut self) {
        self.cols.reverse();
    }
}

pub const BOOTLOADER_GPREGRET_MAGIC: u8 = 0x57;
pub fn enter_bootloader() -> ! {
    pac::POWER
        .gpregret()
        .write(|w| w.set_gpregret(BOOTLOADER_GPREGRET_MAGIC));
    sys_reset()
}

/// Soft reset with every RAM section powered again first.
pub fn sys_reset() -> ! {
    restore_ram_power();
    cortex_m::peripheral::SCB::sys_reset()
}

/// Powers every RAM section back on (System ON).
///
/// `RAM[n].POWER` are retained registers: soft reset, CPU lockup and wake
/// from System OFF all leave them as they were, and the bootloader runs
/// before this image on every reset. Anything that resets or enters System
/// OFF after [`power_down_unused_ram`] must call this first.
pub fn restore_ram_power() {
    for n in 0..9 {
        pac::POWER
            .ram(n)
            .powerset()
            .write_value(pac::power::regs::Power(0x0000_FFFF));
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

// Backstop for resets that cannot restore RAM power first (CPU lockup):
// runs from `Reset` before `.data`/`.bss` are initialized, so it must not
// touch RAM. Writes 0xFFFF (every S[i]POWER bit) to RAM[0..9].POWERSET.
core::arch::global_asm!(
    ".section .text.__pre_init,\"ax\",%progbits",
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "movw r0, #0x0904",
    "movt r0, #0x4000",
    "movw r1, #0xFFFF",
    "movs r2, #9",
    "1:",
    "str r1, [r0]",
    "adds r0, #0x10",
    "subs r2, #1",
    "bne 1b",
    "dsb",
    "isb",
    "bx lr",
    ".size __pre_init, . - __pre_init",
);

/// Physically installed maintenance image, not callable from normal firmware.
/// Does not start an advertiser or scanner, read keymaps, or remove host LTKs.
#[cfg(feature = "split-recovery")]
pub async fn forget_split_bonds(spawner: Spawner) -> ! {
    use crate::storage::{PEER_SLOTS, SPLIT_BOND_BASE};
    let mut b = init::<false>(spawner);
    let mut store = b.store.lock().await;
    for slot in 0..PEER_SLOTS {
        if !store.clear_bond(SPLIT_BOND_BASE + slot).await || !store.clear_peer(slot).await {
            // Report failure rather than rebooting to the "completed" prompt.
            // The operation is idempotent and can be retried after reset.
            b.led.set_level(hw::LED_ON);
            core::future::pending::<()>().await;
        }
    }
    enter_bootloader()
}

/// Caller has stopped the scanner, dropped the host/controller, and disabled MPSL.
/// With power removed GPIO output and sense configurations remain in retention.
pub fn enter_system_off(mut pins: MatrixPins) -> ! {
    // The scanner is gone. In the short arm-to-OFF window the HAL's PORT
    // IRQ must not consume/disable the row SENSE that belongs to System OFF.
    use embassy_nrf::interrupt::typelevel::Interrupt as _;
    embassy_nrf::interrupt::typelevel::GPIOTE::disable();
    for col in &mut pins.cols {
        col.set_high();
    }
    for (port, index) in hw::ROW_PINS {
        port.pin_cnf(index)
            .modify(|w| w.set_sense(pac::gpio::vals::Sense::High));
    }
    #[cfg(feature = "screen")]
    crate::screen::arm_wake();
    system_off()
}

fn system_off() -> ! {
    restore_ram_power();
    pac::P0
        .latch()
        .write_value(pac::gpio::regs::Latch(u32::MAX));
    pac::P1
        .latch()
        .write_value(pac::gpio::regs::Latch(u32::MAX));
    cortex_m::asm::dsb();
    pac::POWER.systemoff().write(|w| w.set_systemoff(true));
    loop {
        cortex_m::asm::wfe();
    }
}

/// System OFF after repeated faults, which owns no pins and cannot trust
/// any driver state. Fails closed: no key can wake it, so a held or stuck
/// key cannot restart a fault loop. Columns are driven low and rows have no
/// SENSE; only the reset button or VBUS (plugging in USB) wakes the chip.
pub(crate) fn panic_system_off() -> ! {
    use embassy_nrf::interrupt::typelevel::Interrupt as _;
    embassy_nrf::interrupt::typelevel::GPIOTE::disable();
    #[cfg(feature = "screen")]
    crate::screen::force_off();
    for (port, index) in hw::COL_PINS {
        port.outclr().write(|w| w.set_pin(index, true));
        port.dirset().write(|w| w.set_pin(index, true));
    }
    for (port, index) in hw::ROW_PINS {
        port.pin_cnf(index).write(|w| {
            w.set_dir(pac::gpio::vals::Dir::Input);
            w.set_input(pac::gpio::vals::Input::Disconnect);
            w.set_pull(pac::gpio::vals::Pull::Pulldown);
            w.set_sense(pac::gpio::vals::Sense::Disabled);
        });
    }
    system_off()
}

/// Piecewise-linear resting LiPo estimate; charging or physically implausible
/// readings are not meaningful state-of-charge measurements.
fn percent(mv: u16) -> u8 {
    const CURVE: [(u16, u16); 9] = [
        (3200, 0),
        (3500, 4),
        (3650, 12),
        (3720, 25),
        (3780, 45),
        (3850, 65),
        (3950, 80),
        (4070, 92),
        (4200, 100),
    ];
    if !(2800..=4350).contains(&mv) {
        return 255;
    }
    for pair in CURVE.windows(2) {
        let [(a, p), (b, q)] = [pair[0], pair[1]];
        if mv <= b {
            return (p + (mv.saturating_sub(a)) * (q - p) / (b - a)) as u8;
        }
    }
    100
}
pub(crate) async fn battery(mut adc: BatteryAdc) -> ! {
    loop {
        SAMPLE.wait().await;
        let mut sample = [0i16];
        {
            // 40 us acquisition, as ZMK uses: the divider has a high source
            // impedance and 10 us under-reads it.
            let mut channel = ChannelConfig::single_ended(adc.input.channel());
            channel.time = Time::_40US;
            // One hardware burst per report, not a wakeup per conversion.
            let mut config = AdcConfig::default();
            config.oversample = Oversample::Over16x;
            let mut saadc = Saadc::new(adc.saadc.reborrow(), Irqs, config, [channel]);
            saadc.calibrate().await;
            saadc.sample(&mut sample).await;
        } // Disable the SAADC and disconnect its analog channel between samples.
        let mv = hw::millivolts(sample[0].max(0) as u16);
        let pct = if pac::POWER.usbregstatus().read().vbusdetect() {
            255
        } else {
            percent(mv)
        };
        EVENTS.send(Event::Battery(pct, mv)).await;
    }
}

/// Anomaly workarounds that the HAL does not apply. Runs first after reset.
fn apply_errata() {
    #[cfg(feature = "errata-246")]
    // SAFETY: Nordic's documented anomaly 246 workaround register; written
    // once after reset, before any peripheral is used.
    unsafe {
        core::ptr::write_volatile(0x4007_AC84 as *mut u32, 2);
    }
}

// ---------------------------------------------------------------------------
// Unused RAM.
// ---------------------------------------------------------------------------

/// The Adafruit bootloader keeps its double-reset word at 0x2000_7F7C. The
/// section holding it is never powered down, whatever the static layout.
const BOOTLOADER_RAM_END: u32 = 0x2000_8000;

/// Stack reservation chosen by `guard_ram`; 0 until then, and 0 for good if
/// the reservation failed validation.
static RESERVE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

const RAM_START: u32 = 0x2000_0000;
const RAM_END: u32 = 0x2004_0000;
/// Headroom the live stack pointer must keep above the canary at boot.
const BOOT_SP_MARGIN: u32 = 512;

/// The floor of a `reserve`-byte stack reservation, if powering down below it
/// and painting a canary there is safe right now: a 4 KiB multiple below
/// 256 KiB, inside RAM, above all static data, and with the canary well
/// below every live frame. `None` means leave RAM alone.
fn checked_floor(reserve: u32) -> Option<u32> {
    unsafe extern "C" {
        static _stack_start: u8;
        static __euninit: u8;
    }
    if reserve < 4096 || !reserve.is_multiple_of(4096) || reserve >= 256 * 1024 {
        return None;
    }
    let start = (&raw const _stack_start) as u32;
    let static_end = (&raw const __euninit) as u32;
    let floor = start.checked_sub(reserve)?;
    let canary_end = floor.checked_add(CANARY_BYTES)?;
    let sp = cortex_m::register::msp::read();
    let ok = floor >= RAM_START
        && start <= RAM_END
        && floor >= static_end
        && canary_end <= sp.saturating_sub(BOOT_SP_MARGIN)
        && canary_end <= start;
    ok.then_some(floor)
}

/// Paints the stack canary and powers down the RAM outside static data and a
/// `reserve`-byte stack. Returns the bytes powered down; nothing happens
/// (0) if `reserve` fails [`checked_floor`].
///
/// # Safety
///
/// Call once, early at boot, from thread mode. Interrupt handlers may run;
/// their frames are part of the worst case below.
/// `reserve` must cover the image's worst-case stack, interrupts included,
/// with margin (`tools/analyze_firmware.py`); RAM below the reservation is
/// unpowered from then on, and nothing may use it.
pub(crate) unsafe fn guard_ram(reserve: u32) -> u32 {
    if checked_floor(reserve).is_none() {
        return 0;
    }
    // SAFETY: `reserve` is validated and the caller upholds the rest.
    unsafe {
        paint_stack_canary(reserve);
        let off = power_down_unused_ram(reserve);
        RESERVE.store(reserve, core::sync::atomic::Ordering::Relaxed);
        off
    }
}

/// Panics (resetting through the boot-loop guard) if the stack reached the
/// floor of its reservation, beyond which RAM may be unpowered.
pub fn check_stack() {
    let reserve = RESERVE.load(core::sync::atomic::Ordering::Relaxed);
    if reserve != 0 && !stack_canary_intact(reserve) {
        panic!("stack reservation exceeded");
    }
}

/// Number of canary words painted at the floor of the stack reservation.
const CANARY_WORDS: usize = 16;
const CANARY_BYTES: u32 = CANARY_WORDS as u32 * 4;
const CANARY: u32 = 0xDEAD_BEEF;

/// Turns off System ON power for RAM sections that lie wholly between the
/// end of static data (`__euninit`) and the floor of a `reserve`-byte stack.
/// Retention stays off, so those sections hold nothing from then on.
/// The setting survives soft resets and System OFF; see
/// [`restore_ram_power`]. Returns the bytes powered down; does nothing (0)
/// if `reserve` fails [`checked_floor`].
///
/// # Safety
///
/// As for [`guard_ram`]: `reserve` must cover the worst-case stack with
/// margin, and nothing may use RAM below it afterwards.
pub(crate) unsafe fn power_down_unused_ram(reserve: u32) -> u32 {
    unsafe extern "C" {
        static __euninit: u8;
    }
    let Some(hi) = checked_floor(reserve) else {
        return 0;
    };
    let lo = ((&raw const __euninit) as u32).max(BOOTLOADER_RAM_END);
    let mut off = 0;
    for n in 0..9usize {
        // RAM0..RAM7: two 4 KiB sections; RAM8: six 32 KiB sections.
        let (base, size, count) = if n < 8 {
            (RAM_START + n as u32 * 0x2000, 0x1000, 2)
        } else {
            (0x2001_0000, 0x8000, 6)
        };
        let mut clear = pac::power::regs::Power(0);
        for s in 0..count {
            let start = base + s as u32 * size;
            if start >= lo && start + size <= hi {
                clear.set_s_power(s, true);
                off += size;
            }
        }
        if clear.0 != 0 {
            pac::POWER.ram(n).powerclr().write_value(clear);
        }
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    off
}

/// A stack that grew past its reservation writes into powered-down RAM and
/// loses data silently; the canary turns that into a detectable event.
/// Does nothing if `reserve` fails [`checked_floor`].
///
/// # Safety
///
/// Nothing else may own the 64 bytes at the floor of the reservation.
pub(crate) unsafe fn paint_stack_canary(reserve: u32) {
    let Some(floor) = checked_floor(reserve) else {
        return;
    };
    let floor = floor as *mut u32;
    for i in 0..CANARY_WORDS {
        // SAFETY: `checked_floor` puts the canary inside powered RAM, above
        // static data and below every live frame; the caller owns it.
        unsafe { floor.add(i).write_volatile(CANARY) };
    }
}

/// Only called with a reservation `guard_ram` validated and painted.
fn stack_canary_intact(reserve: u32) -> bool {
    unsafe extern "C" {
        static _stack_start: u8;
    }
    let floor = ((&raw const _stack_start) as u32).wrapping_sub(reserve) as *const u32;
    // SAFETY: as for `paint_stack_canary`; the words stay powered.
    (0..CANARY_WORDS).all(|i| unsafe { floor.add(i).read_volatile() } == CANARY)
}
