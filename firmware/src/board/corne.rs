use crate::bus::{EVENTS, Event, SAMPLE};
use crate::{
    ble::{self, BleStack, Irqs, Radio},
    storage::{SharedStore, Store},
};
use embassy_executor::Spawner;
use embassy_nrf::{
    Peri,
    gpio::{Level, OutputDrive, Pull},
    peripherals,
    saadc::{ChannelConfig, VddhDiv5Input},
};
use embassy_nrf::{
    config::{Config, HfclkSource, LfclkSource},
    gpio::{Input, Output},
    interrupt::Priority,
    pac,
    saadc::Saadc,
};

pub(crate) struct Board {
    pub(crate) stack: BleStack<'static>,
    pub(crate) store: &'static SharedStore,
    pub(crate) mpsl: &'static Radio,
    pub(crate) pins: MatrixPins,
    pub(crate) adc: Peri<'static, peripherals::SAADC>,
    pub(crate) usbd: Peri<'static, peripherals::USBD>,
    // Retain pin ownership for the whole boot: dropping Output disconnects it.
    _power_led: [Output<'static>; 2],
}

#[embassy_executor::task]
async fn mpsl_task(mpsl: &'static Radio) -> ! {
    mpsl.run().await
}

pub(crate) fn init<const CENTRAL: bool>(spawner: Spawner) -> Board {
    let p = embassy_nrf::init(config());
    let output = |pin: Peri<'static, embassy_nrf::gpio::AnyPin>| {
        Output::new(pin, Level::Low, OutputDrive::Standard)
    };
    let power_led = [output(p.P0_13.into()), output(p.P0_15.into())];
    let rows = [
        p.P0_22.into(),
        p.P0_24.into(),
        p.P1_00.into(),
        p.P0_11.into(),
    ]
    .map(|pin: Peri<'static, embassy_nrf::gpio::AnyPin>| Input::new(pin, Pull::Down));
    let cols = [
        p.P0_31.into(),
        p.P0_29.into(),
        p.P0_02.into(),
        p.P1_15.into(),
        p.P1_13.into(),
        p.P1_11.into(),
    ]
    .map(output);
    let mut pins = MatrixPins { rows, cols };
    if !CENTRAL && !cfg!(feature = "left-satellite") {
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
        adc: p.SAADC,
        usbd: p.USBD,
        _power_led: power_led,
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
    cfg.dcdc.reg0 = false;
    cfg.dcdc.reg1 = true;
    cfg.dcdc.reg0_voltage = None;
    cfg.gpiote_interrupt_priority = Priority::P6;
    cfg.time_interrupt_priority = Priority::P6;
    cfg
}

pub struct MatrixPins {
    pub rows: [Input<'static>; 4],
    pub cols: [Output<'static>; 6],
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
    cortex_m::peripheral::SCB::sys_reset()
}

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
            b._power_led[1].set_high();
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
    for (port, index) in [(pac::P0, 22), (pac::P0, 24), (pac::P1, 0), (pac::P0, 11)] {
        port.pin_cnf(index)
            .modify(|w| w.set_sense(pac::gpio::vals::Sense::High));
    }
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

/// Piecewise-linear resting LiPo estimate; charging or physically implausible
/// VDDH readings are not meaningful state-of-charge measurements.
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
pub async fn battery(mut peripheral: Peri<'_, peripherals::SAADC>) -> ! {
    loop {
        SAMPLE.wait().await;
        let mut sample = [0i16];
        {
            let mut adc = Saadc::new(
                peripheral.reborrow(),
                Irqs,
                Default::default(),
                [ChannelConfig::single_ended(VddhDiv5Input)],
            );
            adc.calibrate().await;
            adc.sample(&mut sample).await;
        } // Disable the SAADC and disconnect its analog channel between samples.
        // VDDH/5, 600 mV internal reference, 1/6 gain, 12-bit conversion.
        let mv = ((u32::from(sample[0].max(0) as u16) * 18_000 + 2048) / 4096) as u16;
        let pct = if pac::POWER.usbregstatus().read().vbusdetect() {
            255
        } else {
            percent(mv)
        };
        EVENTS.send(Event::Battery(pct, mv)).await;
    }
}
