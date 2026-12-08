//! USB composite HID device: keyboard + consumer control and vendor Raw HID RPC.
//!
//! - Interface 0: keyboard (report ID 1) and consumer control (report ID 2),
//!   described by [`HID_REPORT_MAP`]. Reports come from
//!   [`bus::USB_HID`](crate::bus::USB_HID).
//! - Interface 1: vendor Raw HID ([`RAW_HID_REPORT_MAP`], usage page
//!   `0xFF60`, usage `0x61`) carrying chunked `postcard` RPC in fixed 64-byte
//!   reports without a report ID, so every report is exactly one
//!   `wren_protocol::framing` chunk and lines up with WebHID
//!   `sendReport(0, ...)`.
//!
//! The BLE HOGP service serves [`BLE_HID_REPORT_MAP`] instead: the same
//! keyboard and consumer collections plus the vendor Raw HID collection as
//! report ID 3 ([`RAW_HID_REPORT_ID`]), so WebHID reaches the RPC channel
//! with `sendReport(3, ...)` over a bonded BLE link too. USB keeps the two
//! separate interfaces, so a USB host never sees two `0xFF60 / 0x61`
//! collections.
//!
//! # Power
//!
//! [`HardwareVbusDetect`] keeps the USBD peripheral disabled while VBUS is
//! absent, so on battery USB costs nothing. MPSL owns the HFXO: the crystal
//! USBD needs is requested from MPSL only once USB power is ready (right
//! before the pull-up is connected, as nrfx does) and released as soon as
//! VBUS goes away.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::{
    join::join3,
    select::{Either, select},
};
use embassy_nrf::{
    Peri, pac,
    peripherals::USBD,
    usb::{
        Driver,
        vbus_detect::{HardwareVbusDetect, VbusDetect},
    },
};
use embassy_sync::{blocking_mutex::raw::ThreadModeRawMutex, signal::Signal};
use embassy_time::Timer;
use embassy_usb::{
    Builder, Config, Handler,
    class::hid::{
        self, HidBootProtocol, HidReaderWriter, HidSubclass, HidWriter, ReadError, ReportId,
        RequestHandler,
    },
    control::OutResponse,
};
use nrf_mpsl::Hfclk;
use wren_core::HidReport;
use wren_protocol::{
    MAX_RPC_PAYLOAD, USB_PID, USB_RAW_HID_REPORT_SIZE, USB_VID, framing::FrameReassembler,
};

use crate::ble::{Irqs, Radio};
use crate::bus::{Transport, USB_HID, USB_STATE, rpc};

/// Report ID of the keyboard input and LED output reports.
pub const KEYBOARD_REPORT_ID: u8 = 1;
/// Report ID of the consumer control input report.
pub const CONSUMER_REPORT_ID: u8 = 2;
/// Report ID of the vendor Raw HID RPC input and output reports in
/// [`BLE_HID_REPORT_MAP`]. USB interface 1 carries them without a report ID.
pub const RAW_HID_REPORT_ID: u8 = 3;

/// Keyboard input report length on the wire, report ID included.
pub const KEYBOARD_REPORT_LEN: usize = 1 + HidReport::KEYBOARD_REPORT_LEN;
/// Consumer control input report length on the wire, report ID included.
pub const CONSUMER_REPORT_LEN: usize = 1 + HidReport::CONSUMER_REPORT_LEN;

/// Keyboard + consumer control report descriptor of USB interface 0. The
/// BLE HOGP Report Map, [`BLE_HID_REPORT_MAP`], starts with the same bytes.
///
/// - Report ID 1 input: modifiers (8 bits), reserved byte, six key usages.
/// - Report ID 1 output: Num / Caps / Scroll Lock, Compose, Kana LEDs and
///   3 padding bits.
/// - Report ID 2 input: one 16-bit Consumer page usage, `0x0000..=0x03FF`.
#[rustfmt::skip]
pub const HID_REPORT_MAP: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, KEYBOARD_REPORT_ID, //   Report ID (1)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x01,       //   Input (Constant): reserved byte
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): LED padding
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x00, //   Usage Maximum (255)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, 0x06,       //   Report Count (6)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x00,       //   Input (Data, Array, Absolute): key usages
    0xC0,             // End Collection
    0x05, 0x0C,       // Usage Page (Consumer)
    0x09, 0x01,       // Usage (Consumer Control)
    0xA1, 0x01,       // Collection (Application)
    0x85, CONSUMER_REPORT_ID, //   Report ID (2)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x03, //   Usage Maximum (0x03FF)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x03, //   Logical Maximum (0x03FF)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x10,       //   Report Size (16)
    0x81, 0x00,       //   Input (Data, Array, Absolute): consumer usage
    0xC0,             // End Collection
];

/// Vendor Raw HID report descriptor for the configurator RPC: usage page
/// `0xFF60`, usage `0x61`, one 64-byte input and one 64-byte output report,
/// no report ID.
#[rustfmt::skip]
pub const RAW_HID_REPORT_MAP: &[u8] = &[
    0x06, 0x60, 0xFF, // Usage Page (Vendor 0xFF60)
    0x09, 0x61,       // Usage (0x61)
    0xA1, 0x01,       // Collection (Application)
    0x09, 0x62,       //   Usage (0x62)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x09, 0x63,       //   Usage (0x63)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x91, 0x02,       //   Output (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// BLE HOGP Report Map: [`HID_REPORT_MAP`] byte for byte, followed by the
/// vendor Raw HID collection of [`RAW_HID_REPORT_MAP`] with report ID 3
/// ([`RAW_HID_REPORT_ID`]) added.
///
/// - Report ID 1 input / output and report ID 2 input: as in
///   [`HID_REPORT_MAP`].
/// - Report ID 3 input (usage `0x62`) and output (usage `0x63`): 64 bytes
///   each, one `wren_protocol::framing` chunk per report, on usage page
///   `0xFF60`, usage `0x61`.
#[rustfmt::skip]
pub const BLE_HID_REPORT_MAP: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, KEYBOARD_REPORT_ID, //   Report ID (1)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x01,       //   Input (Constant): reserved byte
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): LED padding
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x00, //   Usage Maximum (255)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, 0x06,       //   Report Count (6)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x00,       //   Input (Data, Array, Absolute): key usages
    0xC0,             // End Collection
    0x05, 0x0C,       // Usage Page (Consumer)
    0x09, 0x01,       // Usage (Consumer Control)
    0xA1, 0x01,       // Collection (Application)
    0x85, CONSUMER_REPORT_ID, //   Report ID (2)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x03, //   Usage Maximum (0x03FF)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x03, //   Logical Maximum (0x03FF)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x10,       //   Report Size (16)
    0x81, 0x00,       //   Input (Data, Array, Absolute): consumer usage
    0xC0,             // End Collection
    0x06, 0x60, 0xFF, // Usage Page (Vendor 0xFF60)
    0x09, 0x61,       // Usage (0x61)
    0xA1, 0x01,       // Collection (Application)
    0x85, RAW_HID_REPORT_ID, //   Report ID (3)
    0x09, 0x62,       //   Usage (0x62)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x09, 0x63,       //   Usage (0x63)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x91, 0x02,       //   Output (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// `a[start..start + b.len()] == b`, usable in constant evaluation.
const fn bytes_at(a: &[u8], start: usize, b: &[u8]) -> bool {
    if a.len() < start + b.len() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if a[start + i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The descriptor is a well-formed sequence of short HID items: every item's
/// data fits, collections are balanced, and nothing trails the last one.
const fn well_formed(desc: &[u8]) -> bool {
    let mut i = 0;
    let mut depth = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            // Long items are never used here.
            return false;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => n as usize,
        };
        match prefix & 0xFC {
            0xA0 => depth += 1,
            0xC0 => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1 + size;
    }
    i == desc.len() && depth == 0
}

const _: () = {
    assert!(well_formed(HID_REPORT_MAP));
    assert!(well_formed(RAW_HID_REPORT_MAP));
    assert!(well_formed(BLE_HID_REPORT_MAP));
};

// The BLE Report Map is exactly the USB keyboard + consumer descriptor, then
// the USB Raw HID collection with `Report ID (3)` inserted right after its
// `Collection (Application)` item, so the three can never drift apart.
const _: () = {
    const RAW_HEAD: usize = 7; // Usage Page (3) + Usage (2) + Collection (2)
    let hid = HID_REPORT_MAP.len();
    let raw = RAW_HID_REPORT_MAP.len();
    assert!(BLE_HID_REPORT_MAP.len() == hid + raw + 2);
    assert!(bytes_at(BLE_HID_REPORT_MAP, 0, HID_REPORT_MAP));
    let (raw_head, raw_body) = RAW_HID_REPORT_MAP.split_at(RAW_HEAD);
    assert!(bytes_at(
        raw_head,
        0,
        &[0x06, 0x60, 0xFF, 0x09, 0x61, 0xA1, 0x01]
    ));
    assert!(bytes_at(BLE_HID_REPORT_MAP, hid, raw_head));
    assert!(bytes_at(
        BLE_HID_REPORT_MAP,
        hid + RAW_HEAD,
        &[0x85, RAW_HID_REPORT_ID]
    ));
    assert!(bytes_at(BLE_HID_REPORT_MAP, hid + RAW_HEAD + 2, raw_body));
    assert!(RAW_HID_REPORT_ID != KEYBOARD_REPORT_ID && RAW_HID_REPORT_ID != CONSUMER_REPORT_ID);
};

const _: () = {
    assert!(USB_RAW_HID_REPORT_SIZE == 64);
    assert!(wren_protocol::constants::USB_RAW_HID_USAGE_PAGE == 0xFF60);
    assert!(wren_protocol::constants::USB_RAW_HID_USAGE == 0x61);
};

/// USB manufacturer string.
pub const MANUFACTURER: &str = "EDToaster";
/// USB product string.
pub const PRODUCT: &str = if cfg!(feature = "dongle") {
    "Wren Dongle"
} else {
    "Wren Corne"
};

/// Time given to the host to fetch the last `RpcResponse` chunk before the
/// reset into the UF2 bootloader (the host polls the endpoint every 1 ms).
const BOOTLOADER_DELAY_MS: u64 = 50;

/// Device configured by the host (enumerated and usable).
static CONFIGURED: AtomicBool = AtomicBool::new(false);
/// Bus suspended by the host.
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Host allowed remote wakeup.
static REMOTE_WAKEUP: AtomicBool = AtomicBool::new(false);
/// Keyboard activity while suspended: request a remote wakeup.
static WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// Bumped on every `configured(true)`: the host's key state starts empty.
static GENERATION: AtomicU32 = AtomicU32::new(0);
/// Host resumed or (re)configured: replay the latest key snapshot.
static RESYNC: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// Runs the USB device forever. VBUS detection, enumeration, HID output,
/// Raw HID RPC and remote wakeup all happen inside this future.
pub async fn run(usbd: Peri<'static, USBD>, mpsl: &'static Radio) -> ! {
    let hfclk = RefCell::new(None);
    let driver = Driver::new(
        usbd,
        Irqs,
        MpslVbus {
            inner: HardwareVbusDetect::new(Irqs),
            mpsl,
            hfclk: &hfclk,
        },
    );

    let mut serial_buf = [0u8; 16];
    let mut config = Config::new(USB_VID, USB_PID);
    config.manufacturer = Some(MANUFACTURER);
    config.product = Some(PRODUCT);
    config.serial_number = Some(serial_number(&mut serial_buf));
    config.max_power = 100;
    config.supports_remote_wakeup = true;
    // Plain HID composite: class codes live in the interface descriptors.
    config.device_class = 0x00;
    config.device_sub_class = 0x00;
    config.device_protocol = 0x00;
    config.composite_with_iads = false;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 128];
    let mut bos_descriptor = [0u8; 32];
    let mut control_buf = [0u8; 64];
    let mut device_handler = DeviceHandler { hfclk: &hfclk };
    let mut keyboard_requests = KeyboardRequests;
    let mut keyboard_state = hid::State::new();
    let mut raw_state = hid::State::new();

    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.handler(&mut device_handler);

    let mut keyboard = HidWriter::<_, KEYBOARD_REPORT_LEN>::new(
        &mut builder,
        &mut keyboard_state,
        hid::Config {
            report_descriptor: HID_REPORT_MAP,
            request_handler: Some(&mut keyboard_requests),
            poll_ms: 1,
            max_packet_size: 16,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    let raw = HidReaderWriter::<_, USB_RAW_HID_REPORT_SIZE, USB_RAW_HID_REPORT_SIZE>::new(
        &mut builder,
        &mut raw_state,
        hid::Config {
            report_descriptor: RAW_HID_REPORT_MAP,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: USB_RAW_HID_REPORT_SIZE as u16,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    let mut usb = builder.build();

    let device = async {
        loop {
            usb.run_until_suspend().await;
            // Drop wake requests made before this suspend.
            WAKE.reset();
            if let Either::Second(()) = select(usb.wait_resume(), WAKE.wait()).await {
                // Fails harmlessly if the host has not enabled remote wakeup.
                let _ = usb.remote_wakeup().await;
            }
        }
    };

    let keys = async {
        // Latest engine snapshot, kept so it can be replayed after a resume
        // or a fresh configuration even if no new report arrives.
        let mut latest = HidReport::EMPTY;
        // What the host currently believes; reports go out only on change.
        let mut sent_keyboard = [0u8; HidReport::KEYBOARD_REPORT_LEN];
        let mut sent_consumer = 0u16;
        let mut generation = 0u32;
        loop {
            if let Either::First(report) = select(USB_HID.receive(), RESYNC.wait()).await {
                latest = report;
            }
            let current = GENERATION.load(Ordering::Relaxed);
            if current != generation {
                // Every new configuration starts with nothing pressed on the
                // host, whether or not reports arrived in between.
                generation = current;
                sent_keyboard = [0; HidReport::KEYBOARD_REPORT_LEN];
                sent_consumer = 0;
            }
            if !CONFIGURED.load(Ordering::Relaxed) {
                continue;
            }
            if SUSPENDED.load(Ordering::Relaxed) {
                if !REMOTE_WAKEUP.load(Ordering::Relaxed) {
                    // Keep `latest`; it is replayed when the host resumes,
                    // so a release made while suspended cannot stick.
                    continue;
                }
                // The write below completes once the host resumes polling.
                WAKE.signal(());
            }
            let keyboard_bytes = latest.keyboard_bytes();
            if keyboard_bytes != sent_keyboard {
                let mut buf = [KEYBOARD_REPORT_ID; KEYBOARD_REPORT_LEN];
                buf[1..].copy_from_slice(&keyboard_bytes);
                if keyboard.write(&buf).await.is_ok() {
                    sent_keyboard = keyboard_bytes;
                }
            }
            if latest.consumer_usage != sent_consumer {
                let mut buf = [CONSUMER_REPORT_ID; CONSUMER_REPORT_LEN];
                buf[1..].copy_from_slice(&latest.consumer_bytes());
                if keyboard.write(&buf).await.is_ok() {
                    sent_consumer = latest.consumer_usage;
                }
            }
        }
    };

    let rpc_link = async {
        let (mut reader, mut writer) = raw.split();
        let mut frames = FrameReassembler::<MAX_RPC_PAYLOAD>::new();
        let mut packet = [0u8; USB_RAW_HID_REPORT_SIZE];
        loop {
            let len = match reader.read(&mut packet).await {
                Ok(len) => len,
                Err(ReadError::Disabled) => {
                    frames.reset();
                    reader.ready().await;
                    continue;
                }
                Err(_) => {
                    frames.reset();
                    continue;
                }
            };
            // Malformed or out-of-order chunks are dropped; the host retries
            // with a fresh `seq == 0` chunk.
            let Ok(Some((msg_id, request))) = frames.push(&packet[..len]) else {
                continue;
            };
            let reply = rpc(Transport::Usb, request).await;
            if let Ok(reports) = wren_protocol::framing::hid_reports(msg_id, &reply.payload) {
                for report in reports {
                    if writer.write(&report).await.is_err() {
                        break;
                    }
                }
            }
            if reply.bootloader {
                // Let the host read the final `RpcResponse::Ok` chunk first.
                Timer::after_millis(BOOTLOADER_DELAY_MS).await;
                crate::board::corne::enter_bootloader();
            }
        }
    };

    join3(device, keys, rpc_link).await;
    unreachable!()
}

/// [`HardwareVbusDetect`] plus MPSL-arbitrated HFXO: the crystal is
/// requested once USB power is ready and released by [`DeviceHandler`] when
/// VBUS is removed.
struct MpslVbus<'d> {
    inner: HardwareVbusDetect,
    mpsl: &'static Radio,
    hfclk: &'d RefCell<Option<Hfclk>>,
}

impl VbusDetect for MpslVbus<'_> {
    fn is_usb_detected(&self) -> bool {
        self.inner.is_usb_detected()
    }

    async fn wait_power_ready(&mut self) -> Result<(), ()> {
        self.inner.wait_power_ready().await?;
        if self.hfclk.borrow().is_some() {
            return Ok(());
        }
        // USBD needs the HFXO. If MPSL cannot provide it, do not connect the
        // pull-up: enumeration would fail anyway.
        let clock = self.mpsl.request_hfclk().await.map_err(|_| ())?;
        // HFXO startup takes well under a millisecond. On failure `clock`
        // drops here and the request is released.
        Hfclk::wait().await.map_err(|_| ())?;
        *self.hfclk.borrow_mut() = Some(clock);
        Ok(())
    }
}

/// Tracks device state for the output router, the keyboard task and the
/// HFXO lifetime.
struct DeviceHandler<'d> {
    hfclk: &'d RefCell<Option<Hfclk>>,
}

impl Handler for DeviceHandler<'_> {
    fn enabled(&mut self, enabled: bool) {
        if !enabled {
            // VBUS removed: USBD is already disabled; let MPSL stop the HFXO.
            set_configured(false);
            SUSPENDED.store(false, Ordering::Relaxed);
            REMOTE_WAKEUP.store(false, Ordering::Relaxed);
            self.hfclk.borrow_mut().take();
        }
    }

    fn reset(&mut self) {
        set_configured(false);
        SUSPENDED.store(false, Ordering::Relaxed);
        REMOTE_WAKEUP.store(false, Ordering::Relaxed);
    }

    fn configured(&mut self, configured: bool) {
        if configured {
            GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        set_configured(configured);
        if configured {
            RESYNC.signal(());
        }
    }

    fn suspended(&mut self, suspended: bool) {
        SUSPENDED.store(suspended, Ordering::Relaxed);
        if !suspended {
            RESYNC.signal(());
        }
    }

    fn remote_wakeup_enabled(&mut self, enabled: bool) {
        REMOTE_WAKEUP.store(enabled, Ordering::Relaxed);
    }
}

/// Publishes configured-state changes on [`USB_STATE`]; the signal always
/// holds the latest value, so no transition is lost.
fn set_configured(configured: bool) {
    if CONFIGURED.swap(configured, Ordering::Relaxed) != configured {
        USB_STATE.signal(configured);
    }
}

/// Accepts LED output reports sent over the control pipe. The Corne has no
/// lock LEDs, so the value is ignored.
struct KeyboardRequests;

impl RequestHandler for KeyboardRequests {
    fn set_report(&mut self, id: ReportId, _data: &[u8]) -> OutResponse {
        match id {
            ReportId::Out(KEYBOARD_REPORT_ID) => OutResponse::Accepted,
            _ => OutResponse::Rejected,
        }
    }
}

/// The 64-bit FICR device ID as 16 uppercase hex digits.
fn serial_number(buf: &mut [u8; 16]) -> &str {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let id =
        (u64::from(pac::FICR.deviceid(1).read()) << 32) | u64::from(pac::FICR.deviceid(0).read());
    for (i, digit) in buf.iter_mut().enumerate() {
        *digit = HEX[((id >> (60 - 4 * i)) & 0xF) as usize];
    }
    core::str::from_utf8(buf).unwrap_or("0")
}
