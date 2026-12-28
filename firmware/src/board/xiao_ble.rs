//! Seeed Studio XIAO nRF52840 (`xiao-ble` feature), wired as in the Dactyl
//! Cygnus 3x6: rows on D0..D3, columns on D4..D9, D10 unused.

use super::corne::BoardPins;
use embassy_nrf::{
    Peri,
    gpio::{AnyPin, Level, Output, OutputDrive},
    pac, peripherals,
};

// The board ties VDDH to VDD and leaves DCCH open, so REG0 never runs, and
// has no switched VCC rail. Both features below are accepted and ignored so
// that one feature set can be built for a mixed pair:
// `reg0-dcdc`, `ext-power-high-z`.

/// Matrix rows (inputs with pull-down) and columns (outputs), as [`take`]
/// maps them, for code that cannot go through the HAL.
#[cfg(not(feature = "screen"))]
pub(super) const ROW_PINS: [(pac::gpio::Gpio, usize); 4] =
    [(pac::P0, 2), (pac::P0, 3), (pac::P0, 28), (pac::P0, 29)];
#[cfg(not(feature = "screen"))]
pub(super) const COL_PINS: [(pac::gpio::Gpio, usize); 6] = [
    (pac::P0, 4),
    (pac::P0, 5),
    (pac::P1, 11),
    (pac::P1, 12),
    (pac::P1, 13),
    (pac::P1, 14),
];

// Empty at compile time, including the raw GPIO paths on sleep and panic.
#[cfg(feature = "screen")]
pub(super) const ROW_PINS: [(pac::gpio::Gpio, usize); 0] = [];
#[cfg(feature = "screen")]
pub(super) const COL_PINS: [(pac::gpio::Gpio, usize); 0] = [];

/// Each half is wired by hand in logical column order: D4 is the outer
/// column on the left half and the inner column on the right half.
pub(super) const MIRROR_RIGHT: bool = false;
/// The red LED (P0.26) sits between 3V3 and the pin.
#[cfg_attr(not(feature = "split-recovery"), allow(dead_code))]
pub(super) const LED_ON: Level = Level::Low;
pub(super) const LED_OFF: Level = Level::High;
pub(super) const REG0_DCDC: bool = false;

/// Moves this board's pins out of the HAL peripherals. P0.13 (HICHG) stays
/// unclaimed: floating selects the 50 mA charge current, low the 100 mA one.
macro_rules! take {
    ($p:ident) => {
        $crate::board::corne::BoardPins {
            #[cfg(feature = "screen")]
            rows: [],
            #[cfg(feature = "screen")]
            cols: [],
            #[cfg(not(feature = "screen"))]
            rows: [
                $p.P0_02.into(),
                $p.P0_03.into(),
                $p.P0_28.into(),
                $p.P0_29.into(),
            ],
            #[cfg(not(feature = "screen"))]
            cols: [
                $p.P0_04.into(),
                $p.P0_05.into(),
                $p.P1_11.into(),
                $p.P1_12.into(),
                $p.P1_13.into(),
                $p.P1_14.into(),
            ],
            led: $p.P0_26.into(),
            power: $crate::board::xiao_ble::PowerPins {
                read_bat: $p.P0_14.into(),
                flash_cs: $p.P0_25.into(),
                flash_sck: $p.P0_21.into(),
                flash_io0: $p.P0_20.into(),
                flash_io2: $p.P0_22.into(),
                flash_io3: $p.P0_23.into(),
            },
            battery: $crate::board::xiao_ble::BatteryInput($p.P0_31),
        }
    };
}
pub(super) use take;

pub(super) type Pins = BoardPins<PowerPins, BatteryInput>;

pub(super) struct PowerPins {
    pub(super) read_bat: Peri<'static, AnyPin>,
    pub(super) flash_cs: Peri<'static, AnyPin>,
    pub(super) flash_sck: Peri<'static, AnyPin>,
    pub(super) flash_io0: Peri<'static, AnyPin>,
    pub(super) flash_io2: Peri<'static, AnyPin>,
    pub(super) flash_io3: Peri<'static, AnyPin>,
}

/// Power-related pins held in one state for the whole boot.
pub(super) struct Power {
    /// Bottom of the battery divider. Held low even between samples: with it
    /// floating or high, P0.31 rises towards the cell voltage, above the 3.3 V
    /// supply. The divider draws 2.8 uA at 4.2 V.
    _read_bat: Output<'static>,
    /// Deselects the QSPI flash, which would otherwise see a floating input.
    _flash_cs: Output<'static>,
}

impl Power {
    pub(super) fn new(pins: PowerPins) -> Self {
        let output = |pin, level| Output::new(pin, level, OutputDrive::Standard);
        let mut cs = output(pins.flash_cs, Level::High);
        {
            let mut sck = output(pins.flash_sck, Level::Low);
            let mut io0 = output(pins.flash_io0, Level::Low);
            // WP# and HOLD# until the flash is asleep.
            let _wp = output(pins.flash_io2, Level::High);
            let _hold = output(pins.flash_io3, Level::High);
            flash_deep_power_down(&mut cs, &mut sck, &mut io0);
        } // Disconnect everything but CS#.
        Self {
            _read_bat: output(pins.read_bat, Level::Low),
            _flash_cs: cs,
        }
    }
}

/// Puts the on-board P25Q16H, which Wren does not use, in deep power-down.
/// It stays there until told otherwise or power-cycled; repeating the command
/// after a warm reset is harmless.
fn flash_deep_power_down(cs: &mut Output<'_>, sck: &mut Output<'_>, io0: &mut Output<'_>) {
    const DEEP_POWER_DOWN: u8 = 0xB9;
    // At least 1 us at 64 MHz: slow enough for any SPI flash timing.
    let pause = || cortex_m::asm::delay(64);
    pause();
    cs.set_low();
    pause();
    // SPI mode 0, most significant bit first.
    for bit in (0..8).rev() {
        io0.set_level(Level::from(DEEP_POWER_DOWN & (1 << bit) != 0));
        pause();
        sck.set_high();
        pause();
        sck.set_low();
    }
    pause();
    cs.set_high();
    pause();
}

/// VDDH is the regulated 3.3 V rail here, so the cell is read on P0.31
/// (AIN7) through an external divider instead.
pub(crate) struct BatteryInput(pub(super) Peri<'static, peripherals::P0_31>);

impl BatteryInput {
    pub(super) fn channel(&mut self) -> Peri<'_, peripherals::P0_31> {
        self.0.reborrow()
    }
}

/// 1 MOhm over 510 kOhm (a ratio of 151/51), 600 mV internal reference, 1/6
/// gain, 12-bit conversion.
pub(super) const fn millivolts(raw: u16) -> u16 {
    const DENOMINATOR: u32 = 4096 * 51;
    ((raw as u32 * (3600 * 151) + DENOMINATOR / 2) / DENOMINATOR) as u16
}

// A full cell (4.2 V) puts 1.4185 V on the pin; full scale must not overflow.
const _: () = assert!(millivolts(1614) == 4200);
const _: () = assert!(millivolts(4095) == 10_656);
