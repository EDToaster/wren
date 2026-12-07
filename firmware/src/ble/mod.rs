pub mod host_hid;
pub mod split;

use embassy_nrf::{
    Peri, bind_interrupts,
    interrupt::{self, typelevel::Interrupt as _},
    mode::Blocking,
    pac, peripherals,
    rng::Rng,
};
use nrf_mpsl::{MultiprotocolServiceLayer, SessionMem, raw};
use nrf_sdc::{
    Mem, SoftdeviceController,
    vendor::{ZephyrWriteTxPower, ZephyrWriteTxPowerParams},
};
use static_cell::StaticCell;
use trouble_host::{Address, HostResources, Stack, prelude::DefaultPacketPool};

bind_interrupts!(pub struct Irqs {
    EGU0_SWI0 => nrf_mpsl::LowPrioInterruptHandler;
    CLOCK_POWER => nrf_mpsl::ClockInterruptHandler, embassy_nrf::usb::vbus_detect::InterruptHandler;
    RADIO => nrf_mpsl::HighPrioInterruptHandler;
    TIMER0 => nrf_mpsl::HighPrioInterruptHandler;
    RTC0 => nrf_mpsl::HighPrioInterruptHandler;
    SAADC => embassy_nrf::saadc::InterruptHandler;
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
});

pub type BleStack<'a> = Stack<'a, SoftdeviceController<'static>, DefaultPacketPool>;
pub type Radio = MultiprotocolServiceLayer<'static>;
static SHORT_EVENTS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Nordic reserves 7.5 ms per ACL event by default. A keyboard rarely
/// needs that airtime; leave room for the second link, scanning, and flash.
/// Both vendor commands must precede connection creation or advertising.
pub async fn prepare_multirole(stack: &BleStack<'_>) {
    use nrf_sdc::vendor::{NordicCentralAclEventSpacingSet, NordicEventLengthSet};
    let short = stack
        .command(NordicEventLengthSet::new(2_500))
        .await
        .is_ok();
    let spaced = !cfg!(feature = "dongle")
        || stack
            .command(NordicCentralAclEventSpacingSet::new(3_750))
            .await
            .is_ok();
    SHORT_EVENTS.store(short && spaced, core::sync::atomic::Ordering::Relaxed);
}

/// The two dongle slots can run at the ordinary split interval once their
/// event reservations fit; retain Nordic's native spacing on refusal.
pub fn split_interval() -> embassy_time::Duration {
    let conservative =
        cfg!(feature = "dongle") && !SHORT_EVENTS.load(core::sync::atomic::Ordering::Relaxed);
    embassy_time::Duration::from_micros(if conservative { 15_000 } else { 7_500 })
}

pub fn mpsl(p: nrf_mpsl::Peripherals<'static>) -> &'static Radio {
    static MPSL: StaticCell<Radio> = StaticCell::new();
    static TIMESLOTS: StaticCell<SessionMem<1>> = StaticCell::new();
    let rc = cfg!(feature = "rc-clock");
    let clock = raw::mpsl_clock_lfclk_cfg_t {
        source: if rc {
            raw::MPSL_CLOCK_LF_SRC_RC
        } else {
            raw::MPSL_CLOCK_LF_SRC_XTAL
        } as u8,
        rc_ctiv: if rc { 16 } else { 0 },
        rc_temp_ctiv: if rc { 2 } else { 0 },
        accuracy_ppm: if rc { 500 } else { 20 },
        skip_wait_lfclk_started: false,
    };
    // P0: RADIO/TIMER0/RTC0, P4: low-priority SWI + CLOCK_POWER. Keep all
    // application interrupt handlers below both priorities.
    interrupt::typelevel::SAADC::set_priority(interrupt::Priority::P6);
    interrupt::typelevel::USBD::set_priority(interrupt::Priority::P6);
    MPSL.init(
        MultiprotocolServiceLayer::with_timeslots::<interrupt::typelevel::EGU0_SWI0, _, 1>(
            p,
            Irqs,
            clock,
            TIMESLOTS.init(SessionMem::new()),
        )
        .unwrap(),
    )
}

fn address() -> Address {
    let lo = pac::FICR.deviceaddr(0).read().to_le_bytes();
    let hi = pac::FICR.deviceaddr(1).read().to_le_bytes();
    Address::random([lo[0], lo[1], lo[2], lo[3], hi[0], hi[1] | 0xc0])
}

pub fn stack<const CENTRAL: bool>(
    p: nrf_sdc::Peripherals<'static>,
    rng: Peri<'static, peripherals::RNG>,
    mpsl: &'static Radio,
) -> BleStack<'static> {
    static RNG: StaticCell<Rng<'static, Blocking>> = StaticCell::new();
    // Two links with 3 × 251 B RX/TX buffers each, a legacy advertiser,
    // scanner and subrating fit within 12 KiB by Nordic's sdc.h upper bounds.
    // Builder::build also checks the controller's actual required_memory().
    static MEM: StaticCell<Mem<12_288>> = StaticCell::new();
    static RES: StaticCell<HostResources<DefaultPacketPool, 2, 6, 1, 6>> = StaticCell::new();
    let mut builder = nrf_sdc::Builder::new().unwrap().support_le_2m_phy();
    let dongle = CENTRAL && cfg!(feature = "dongle");
    if CENTRAL {
        builder = builder
            .support_scan()
            .support_central()
            .support_phy_update_central()
            .support_dle_central()
            .support_connection_subrating_central();
    }
    if !dongle {
        builder = builder
            .support_adv()
            .support_peripheral()
            .support_phy_update_peripheral()
            .support_dle_peripheral()
            .support_connection_subrating_peripheral();
    }
    let ctrl = builder
        .central_count(if dongle { 2 } else { u8::from(CENTRAL) })
        .unwrap()
        .peripheral_count(u8::from(!dongle))
        .unwrap()
        .adv_count(u8::from(!dongle))
        .unwrap()
        .buffer_cfg(251, 251, 3, 3)
        .unwrap()
        .build(
            p,
            RNG.init(Rng::new_blocking(rng)),
            mpsl,
            MEM.init_with(Mem::new),
        )
        .unwrap();
    trouble_host::new(ctrl, RES.init_with(HostResources::new))
        .set_random_address(address())
        .set_io_capabilities(trouble_host::IoCapabilities::NoInputNoOutput)
        .build()
}

/// Nordic supports the Zephyr per-connection vendor command. An unsupported
/// level/handle is non-fatal; the controller keeps its current setting.
pub async fn set_tx_power(stack: &BleStack<'_>, handle: u16, dbm: i8) -> bool {
    stack
        .command(ZephyrWriteTxPower::new(ZephyrWriteTxPowerParams {
            handle_type: 2,
            handle,
            tx_power_level: dbm,
        }))
        .await
        .is_ok()
}
