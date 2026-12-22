//! nice!nano v2 and pin-compatible nRF52840 clones on a Corne PCB.

use super::corne::BoardPins;
use embassy_nrf::{
    Peri,
    gpio::{AnyPin, Level, Output, OutputDrive},
    pac,
    saadc::VddhDiv5Input,
};

/// Matrix rows (inputs with pull-down) and columns (outputs), as [`take`]
/// maps them, for code that cannot go through the HAL.
pub(super) const ROW_PINS: [(pac::gpio::Gpio, usize); 4] =
    [(pac::P0, 22), (pac::P0, 24), (pac::P1, 0), (pac::P0, 11)];
pub(super) const COL_PINS: [(pac::gpio::Gpio, usize); 6] = [
    (pac::P0, 31),
    (pac::P0, 29),
    (pac::P0, 2),
    (pac::P1, 15),
    (pac::P1, 13),
    (pac::P1, 11),
];

/// The Corne PCB is reversible, so the right half sees its columns mirrored.
pub(super) const MIRROR_RIGHT: bool = true;
/// P0.15 drives the LED's anode.
#[cfg_attr(not(feature = "split-recovery"), allow(dead_code))]
pub(super) const LED_ON: Level = Level::High;
pub(super) const LED_OFF: Level = Level::Low;
/// Some boards fit the DCCH inductor; see the `reg0-dcdc` feature.
pub(super) const REG0_DCDC: bool = cfg!(feature = "reg0-dcdc");

/// Moves this board's pins out of the HAL peripherals.
macro_rules! take {
    ($p:ident) => {
        $crate::board::corne::BoardPins {
            rows: [
                $p.P0_22.into(),
                $p.P0_24.into(),
                $p.P1_00.into(),
                $p.P0_11.into(),
            ],
            cols: [
                $p.P0_31.into(),
                $p.P0_29.into(),
                $p.P0_02.into(),
                $p.P1_15.into(),
                $p.P1_13.into(),
                $p.P1_11.into(),
            ],
            led: $p.P0_15.into(),
            power: $crate::board::nice_nano::PowerPins {
                vcc_switch: $p.P0_13.into(),
            },
            battery: $crate::board::nice_nano::BatteryInput,
        }
    };
}
pub(super) use take;

pub(super) type Pins = BoardPins<PowerPins, BatteryInput>;

pub(super) struct PowerPins {
    pub(super) vcc_switch: Peri<'static, AnyPin>,
}

/// Power-related pins held in one state for the whole boot.
pub(super) struct Power {
    /// P0.13 driven low switches the nice!nano's external VCC off; `None`
    /// leaves it floating (`ext-power-high-z`).
    _vcc_off: Option<Output<'static>>,
}

impl Power {
    pub(super) fn new(pins: PowerPins) -> Self {
        Self {
            _vcc_off: (!cfg!(feature = "ext-power-high-z"))
                .then(|| Output::new(pins.vcc_switch, Level::Low, OutputDrive::Standard)),
        }
    }
}

/// The cell feeds VDDH, which the SAADC reads through an internal divider.
pub(crate) struct BatteryInput;

impl BatteryInput {
    pub(super) fn channel(&mut self) -> VddhDiv5Input {
        VddhDiv5Input
    }
}

/// VDDH/5, 600 mV internal reference, 1/6 gain, 12-bit conversion.
pub(super) const fn millivolts(raw: u16) -> u16 {
    ((raw as u32 * 18_000 + 2048) / 4096) as u16
}
