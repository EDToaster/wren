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

/// GAP Peripheral Preferred Connection Parameters (0x2A04): min 7.5 ms,
/// max 15 ms, peripheral latency 30, supervision timeout 6 s.
pub const PPCP: [u8; 8] = [0x06, 0x00, 0x0C, 0x00, 0x1E, 0x00, 0x58, 0x02];
/// PPCP adds a characteristic declaration and its value.
pub const PPCP_ATTRIBUTES: usize = 2;

/// The GAP service `GapConfig::build` emits, plus PPCP inside the same
/// 0x1800 group, followed by the GATT service. Pass to `Server::new`.
pub fn gap_table<'d, M: embassy_sync::blocking_mutex::raw::RawMutex, const MAX: usize>(
    name: &'d str,
    appearance: &'d trouble_host::prelude::BluetoothUuid16,
) -> trouble_host::prelude::AttributeTable<'d, M, MAX> {
    use trouble_host::prelude::{AttributeTable, Service, characteristic, service};
    let mut table = AttributeTable::new();
    let mut gap = table.add_service(Service::new(service::GAP));
    gap.add_characteristic_ro(characteristic::DEVICE_NAME, name);
    gap.add_characteristic_ro(characteristic::APPEARANCE, appearance);
    gap.add_characteristic_ro(characteristic::CENTRAL_ADDRESS_RESOLUTION, &1u8);
    gap.add_characteristic_ro(
        characteristic::PERIPHERAL_PREFERRED_CONNECTION_PARAMETERS,
        &PPCP,
    );
    gap.build();
    table.add_service(Service::new(service::GATT));
    table
}

pub type BleStack<'a> = Stack<'a, SoftdeviceController<'static>, DefaultPacketPool>;
pub type Radio = MultiprotocolServiceLayer<'static>;
static SHORT_EVENTS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Connection event lengths, applied by the controller to each connection
/// as it is created. The split link carries one short notification per
/// event; a host link may carry a report, a battery update and RPC.
pub const SPLIT_EVENT_LENGTH_US: u32 = 1_250;
pub const HOST_EVENT_LENGTH_US: u32 = 2_500;

/// Nordic's event length is a controller-wide setting latched when a
/// connection is created or a connectable advertiser starts (sdc_hci_vs.h),
/// so the split connector and the host advertiser take turns holding it
/// until their command has gone to the controller.
static EVENT_LENGTH: embassy_sync::mutex::Mutex<
    embassy_sync::blocking_mutex::raw::ThreadModeRawMutex,
    (),
> = embassy_sync::mutex::Mutex::new(());

/// Sets the event length for the next connection and holds it until the
/// returned guard drops. A controller that refuses keeps its last length.
pub async fn event_length(
    stack: &BleStack<'_>,
    us: u32,
) -> embassy_sync::mutex::MutexGuard<
    'static,
    embassy_sync::blocking_mutex::raw::ThreadModeRawMutex,
    (),
> {
    let guard = EVENT_LENGTH.lock().await;
    let _ = stack
        .command(nrf_sdc::vendor::NordicEventLengthSet::new(us))
        .await;
    guard
}

/// How long a connection attempt keeps the event length locked: ample time
/// for the create-connection command to reach the controller, after which
/// the setting no longer affects it.
pub const EVENT_LENGTH_LATCH: embassy_time::Duration = embassy_time::Duration::from_millis(50);

/// Nordic reserves 7.5 ms per ACL event by default. A keyboard rarely
/// needs that airtime; leave room for concurrent host links, the split
/// link, scanning, and flash. Connection event extension lets a busy event
/// run past its reservation when the radio is otherwise free, so a burst
/// is not spread over several intervals.
/// Every vendor command must precede connection creation or advertising.
pub async fn prepare_multirole(stack: &BleStack<'_>) {
    use nrf_sdc::vendor::{
        NordicCentralAclEventSpacingSet, NordicConnEventExtend, NordicEventLengthSet,
    };
    let _ = stack.command(NordicConnEventExtend::new(true)).await;
    let short = stack
        .command(NordicEventLengthSet::new(HOST_EVENT_LENGTH_US))
        .await
        .is_ok();
    let spaced = !cfg!(feature = "dongle")
        || stack
            .command(NordicCentralAclEventSpacingSet::new(3_750))
            .await
            .is_ok();
    SHORT_EVENTS.store(short && spaced, core::sync::atomic::Ordering::Relaxed);
}

/// The peripheral half's only connection is the split link.
pub async fn prepare_peripheral(stack: &BleStack<'_>) {
    use nrf_sdc::vendor::{NordicConnEventExtend, NordicEventLengthSet};
    let _ = stack.command(NordicConnEventExtend::new(true)).await;
    let _ = stack
        .command(NordicEventLengthSet::new(SPLIT_EVENT_LENGTH_US))
        .await;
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
    let mut builder = nrf_sdc::Builder::new().unwrap().support_le_2m_phy();
    let dongle = CENTRAL && cfg!(feature = "dongle");
    // The central half of a keyboard serves every BLE host profile at once,
    // next to its link to the other half.
    let hosts = CENTRAL && !dongle;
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
    let builder = builder
        .central_count(if dongle { 2 } else { u8::from(CENTRAL) })
        .unwrap()
        .peripheral_count(if hosts { HOST_LINKS } else { u8::from(!dongle) })
        .unwrap()
        .adv_count(u8::from(!dongle))
        .unwrap()
        // Six transmit buffers per link, which also sets how many packets
        // the host stack may queue on one link, so a burst of reports goes
        // out in one connection event.
        .buffer_cfg(251, 251, 6, 3)
        .unwrap();
    let rng = RNG.init(Rng::new_blocking(rng));
    // Each image references only one of the two sets of buffers, so the
    // other set does not end up in it.
    if hosts {
        host_links(builder, p, rng, mpsl)
    } else {
        split_links(builder, p, rng, mpsl)
    }
}

/// Host links of the central half: one per BLE host profile.
const HOST_LINKS: u8 = wren_protocol::MAX_BT_PROFILES as u8;
const _: () = assert!(HOST_LINKS == 4);

type Entropy = Rng<'static, Blocking>;

/// Buffers of the peripheral half and of the dongle: at most two links.
fn split_links(
    builder: nrf_sdc::Builder,
    p: nrf_sdc::Peripherals<'static>,
    rng: &'static mut Entropy,
    mpsl: &'static Radio,
) -> BleStack<'static> {
    // Two links with 6 × 251 B TX and 3 × 251 B RX buffers each, a legacy
    // advertiser, scanner and subrating fit within 12 KiB by Nordic's sdc.h
    // upper bounds: the dongle's worst case is two central links (2 × 3113),
    // shared central memory (21), the scanner (720), initiator (384), filter
    // accept list (68) and subrating on two links (132), 7 551 B.
    static MEM: StaticCell<Mem<12_288>> = StaticCell::new();
    static RES: StaticCell<HostResources<DefaultPacketPool, 2, 6, 1, 6>> = StaticCell::new();
    build(
        builder,
        p,
        rng,
        mpsl,
        MEM.init_with(Mem::new),
        RES.init_with(HostResources::new),
    )
}

/// Buffers of the central half: the other half plus [`HOST_LINKS`] hosts.
fn host_links(
    builder: nrf_sdc::Builder,
    p: nrf_sdc::Peripherals<'static>,
    rng: &'static mut Entropy,
    mpsl: &'static Radio,
) -> BleStack<'static> {
    // Nordic's sdc.h upper bounds for one central and four peripheral links
    // with 6 × 251 B TX and 3 × 251 B RX buffers each (3113 + 4 × 3233 + 38),
    // the scanner (720), initiator (384), filter accept list (68), one legacy
    // advertiser (574) and subrating on five links (312) add up to 18 141 B.
    static MEM: StaticCell<Mem<20_480>> = StaticCell::new();
    // Five links, and bonds for four hosts and the other half with room for
    // one that is still pairing.
    static RES: StaticCell<HostResources<DefaultPacketPool, 5, 12, 1, 8>> = StaticCell::new();
    build(
        builder,
        p,
        rng,
        mpsl,
        MEM.init_with(Mem::new),
        RES.init_with(HostResources::new),
    )
}

/// Starts the controller and the host stack on the given buffers.
/// `Builder::build` checks the controller's actual `required_memory()`.
fn build<const MEM: usize, const CONNS: usize, const CHANNELS: usize, const BONDS: usize>(
    builder: nrf_sdc::Builder,
    p: nrf_sdc::Peripherals<'static>,
    rng: &'static mut Entropy,
    mpsl: &'static Radio,
    mem: &'static mut Mem<MEM>,
    resources: &'static mut HostResources<DefaultPacketPool, CONNS, CHANNELS, 1, BONDS>,
) -> BleStack<'static> {
    let ctrl = builder.build(p, rng, mpsl, mem).unwrap();
    trouble_host::new(ctrl, resources)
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

/// Transmit power of the advertising set trouble-host uses (handle 0).
pub async fn set_adv_tx_power(stack: &BleStack<'_>, dbm: i8) -> bool {
    stack
        .command(ZephyrWriteTxPower::new(ZephyrWriteTxPowerParams {
            handle_type: 0,
            handle: 0,
            tx_power_level: dbm,
        }))
        .await
        .is_ok()
}

/// Attempts after the first when the packet pool is momentarily empty.
const NOTIFY_RETRIES: u8 = 5;
const NOTIFY_RETRY_DELAY: embassy_time::Duration = embassy_time::Duration::from_millis(2);

/// Sends a notification, waiting out a transiently empty packet pool: an
/// `OutOfMemory` is retried a few times and then given up on without
/// treating the link as failed. Every other error is returned as is.
pub async fn notify_retrying<F: core::future::Future<Output = Result<(), trouble_host::Error>>>(
    mut send: impl FnMut() -> F,
) -> Result<(), trouble_host::Error> {
    let mut attempt = 0;
    loop {
        match send().await {
            Err(trouble_host::Error::OutOfMemory) => {
                crate::diag::update(|d| {
                    d.ble_notify_errors = d.ble_notify_errors.saturating_add(1)
                });
                if attempt == NOTIFY_RETRIES {
                    return Err(trouble_host::Error::OutOfMemory);
                }
                attempt += 1;
                embassy_time::Timer::after(NOTIFY_RETRY_DELAY).await;
            }
            result => return result,
        }
    }
}
