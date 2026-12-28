//! BLE host links: a HID over GATT keyboard, the battery levels of both
//! halves and the Wren configuration service, served to the hosts of all
//! profiles at once.
//!
//! # Profiles
//!
//! Every profile has its own slot: a bond, the notifications its host
//! enabled, and at most one link. Hosts of several profiles can be connected
//! at the same time. Only the host of the *active* profile, the one
//! [`bus::PROFILE`] names, is sent key reports. The others see every key
//! released, and still get the battery levels and the configuration service.
//! Every link is asked for the same fast parameters, which an idle link
//! sleeps through on peripheral latency, so switching profiles neither
//! reconnects nor renegotiates anything.
//!
//! The keyboard advertises only while the active profile has no link. A
//! host in the background can therefore reconnect only then: along with the
//! active one, or once its own profile is selected.
//!
//! # Trust
//!
//! Reports, battery levels and configuration are only exchanged over a link
//! that was encrypted with the bond stored for that link's slot; see
//! [`Guard`]. The bonds of all profiles are known to the stack. A profile
//! without a bond is *open*: while it is the active one the keyboard
//! advertises as discoverable, and the first host that pairs is persisted. A
//! profile with a bond accepts that host only, so pairing a different host
//! needs the profile to be cleared first, or, from the dongle's screen, a
//! pairing window: for its duration the profile is open while its bonded host
//! is turned away, and the bond is only replaced once a new host has paired.
//! On a dongle with a screen, a profile without a bond is only open in its
//! window too, and neither advertises nor lets a host in otherwise.
//!
//! Every profile uses the same device address, and the stack tells bonds
//! apart by the host's identity address. One host can therefore be bonded to
//! one profile only: it is always taken for the profile it is bonded to,
//! whichever one is active. If it pairs again from an address that hides
//! who it is, that shows when pairing ends, and the pairing is discarded.
//!
//! The values of the report characteristics stay all zeros. They are shared
//! by all links, so reports are only ever notified, never stored where a
//! host in the background could read them. That includes the Raw HID output
//! report, whose writes are taken apart without being stored.
//!
//! # Configuration RPC
//!
//! The same chunked RPC reaches the coordinator two ways: the Wren `Config`
//! service, for Web Bluetooth, and report ID 3 of the HID service, the
//! vendor Raw HID collection that USB has on an interface of its own, for
//! WebHID on hosts whose Web Bluetooth cannot reach a bonded keyboard. Each
//! link reassembles the two separately and answers on the channel that was
//! asked.
//!
//! # Subscriptions
//!
//! A bonded host enables notifications once and expects them to stay
//! enabled. The stack keeps them in RAM only, so the ones the host actually
//! wrote are persisted per profile and put back when it reconnects. Nothing
//! is enabled that the host did not ask for.
//!
//! # Power
//!
//! Nothing here polls. Advertising follows [`bus::ADV`], and every other wait
//! is a stack event, a bus update or a one-shot deadline: on a link that is
//! connected but not yet usable, or before something that failed is tried
//! again.

use core::cell::Cell;
use core::future::pending;
use core::mem::MaybeUninit;
use core::pin::pin;

use embassy_futures::join::join4;
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::{Channel, TrySendError};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heapless::Vec;
use trouble_host::prelude::*;
use wren_core::{AdvMode, HidReport, OpenWindow, ProfileChoice, ReportKind, ReportsEnabled};
use wren_protocol::framing::{self, BLE_MAX_CHUNK_SIZE, FrameReassembler};
use wren_protocol::{
    DirectedOutcome, MAX_BT_PROFILES, MAX_RPC_PAYLOAD, ParamTuneState, PowerState, ReconnectPath,
    RpcError, RpcResponse, USB_PID, USB_RAW_HID_REPORT_SIZE, USB_VID, uuid,
};

use super::split::{
    Conn, Guard, RETRY_BACKOFF, StateRx, Trust, UNTRUSTED_TIMEOUT, close, tx_completed, tx_flushed,
};
use crate::ble::{BleStack, notify_retrying, set_adv_tx_power, set_tx_power};
use crate::board::corne::enter_bootloader;
use crate::bus::{self, Bytes, Event, HostCmd, RpcReply, Transport};
use crate::diag;
use crate::storage::SharedStore;
use crate::usb::{MANUFACTURER, PRODUCT};
use wren_core::hid::{
    BLE_HID_REPORT_MAP, CONSUMER_REPORT_ID, KEYBOARD_REPORT_ID, OVERFLOW_REPORT_ID,
    RAW_HID_REPORT_ID,
};

/// Host profiles. Each has a bond slot of the same number, and may have a
/// link of its own.
const HOST_SLOTS: usize = MAX_BT_PROFILES;
/// Every pairing waits for the person to open a window on the screen.
const WINDOW_ONLY: bool = cfg!(feature = "screen");
const _: () = assert!(HOST_SLOTS == 4 && HOST_SLOTS == crate::storage::HOST_SLOTS as usize);

const CONFIG_SERVICE: [u8; 16] = uuid::CONFIG_SERVICE_UUID.to_le_bytes();
const CONFIG_RX: [u8; 16] = uuid::CONFIG_RPC_RX_UUID.to_le_bytes();
const CONFIG_TX: [u8; 16] = uuid::CONFIG_RPC_TX_UUID.to_le_bytes();

/// HID service, advertised so hosts list the keyboard as one.
const HID_SERVICE_LE: [u8; 2] = 0x1812u16.to_le_bytes();
/// Advertising data type of the appearance value.
const AD_APPEARANCE: u8 = 0x19;
/// GAP appearance: keyboard.
const APPEARANCE_KEYBOARD: [u8; 2] = 0x03C1u16.to_le_bytes();

/// Device version reported in the PnP ID.
const DEVICE_VERSION: u16 = 0x0100;
/// PnP ID: vendor ID source 2 (USB Implementer's Forum), vendor, product,
/// version, all little endian.
const PNP_ID: [u8; 7] = [
    0x02,
    USB_VID.to_le_bytes()[0],
    USB_VID.to_le_bytes()[1],
    USB_PID.to_le_bytes()[0],
    USB_PID.to_le_bytes()[1],
    DEVICE_VERSION.to_le_bytes()[0],
    DEVICE_VERSION.to_le_bytes()[1],
];
/// HID Information: HID 1.11, no country code, remote wake and normally
/// connectable.
const HID_INFORMATION: [u8; 4] = [0x11, 0x01, 0x00, 0x03];
/// Protocol Mode value for the report protocol, the only one implemented.
const REPORT_PROTOCOL: u8 = 1;
/// Report Reference types.
const INPUT_REPORT: u8 = 1;
const OUTPUT_REPORT: u8 = 2;

/// Bits of the persisted subscription mask, one per notifying
/// characteristic.
const SUB_KEYBOARD: u8 = 1 << 0;
const SUB_CONSUMER: u8 = 1 << 1;
const SUB_BATTERY: u8 = 1 << 2;
const SUB_CONFIG: u8 = 1 << 3;
const SUB_PERIPHERAL_BATTERY: u8 = 1 << 4;
const SUB_RAW_HID: u8 = 1 << 5;
/// Masks stored before the overflow report existed leave this bit clear, so
/// that report stays off until the host enables it.
const SUB_OVERFLOW: u8 = 1 << 6;
/// Subscriptions that want the current battery levels as soon as they are
/// enabled.
const SUB_BATTERIES: u8 = SUB_BATTERY | SUB_PERIPHERAL_BATTERY;

/// Highest valid Battery Level. [`bus::BATTERY`] holds 255 while the level is
/// unknown, which the Battery Service cannot express.
const BATTERY_FULL: u8 = 100;

/// Characteristic Presentation Format of a Battery Level: `uint8`, exponent
/// 0, unit percentage (0x27AD), Bluetooth SIG namespace, then the namespace
/// description. These are the values of Zephyr's BAS and of ZMK's split
/// battery proxy, which split battery monitors on the host look for.
const fn battery_format(description: u16) -> [u8; 7] {
    let [lo, hi] = description.to_le_bytes();
    [0x04, 0x00, 0xAD, 0x27, 0x01, lo, hi]
}
/// Namespace description "main": this half's own battery.
const MAIN_BATTERY_FORMAT: [u8; 7] = battery_format(0x0106);
/// Namespace description "auxiliary": the other half's battery.
const AUX_BATTERY_FORMAT: [u8; 7] = battery_format(0x0108);
// Byte for byte what Zephyr's BAS and ZMK's `aux_level_cpf` serve.
const _: () = assert!(matches!(
    MAIN_BATTERY_FORMAT,
    [0x04, 0x00, 0xAD, 0x27, 0x01, 0x06, 0x01]
));
const _: () = assert!(matches!(
    AUX_BATTERY_FORMAT,
    [0x04, 0x00, 0xAD, 0x27, 0x01, 0x08, 0x01]
));
/// User Description of the other half's Battery Level, as ZMK names its
/// first split peripheral.
const PERIPHERAL_BATTERY_NAME: &str = "Peripheral 0";

/// A host pairing for the first time may have to confirm a dialog.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(30);
/// One-shot trust checks on a link that is not usable yet. The stack can
/// drop link events, so the events alone are not relied on.
const RECHECK_AFTER: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// Bounded wait for key distribution to finish when a host sends a request
/// in the middle of pairing: `SETTLE_STEPS` one-shot waits of `SETTLE_STEP`.
const SETTLE_STEP: Duration = Duration::from_millis(25);
const SETTLE_STEPS: u8 = 40;
/// Pause after turning a peer away at the door.
const WRONG_HOST_BACKOFF: Duration = Duration::from_millis(500);
/// Lets service discovery finish before link parameters are asked for, and
/// a refused or failed request settle before the next one.
const TUNE_DELAY: Duration = Duration::from_secs(1);
/// How long a granted request may take to show up as a completed link layer
/// procedure. The controller confirms a request long before the update.
const TUNE_WAIT: Duration = Duration::from_secs(2);
/// How often a host that slows a tuned link down again is asked to undo it,
/// over the life of the link, before it is left at what it wants. The pause
/// before each attempt doubles from `TUNE_DELAY`.
const HOST_RECLAIM_ATTEMPTS: u8 = 3;
/// Least time between the end of one ladder and the start of the next,
/// T_GAP(conn_param_timeout) (Core v5.4, Vol 3, Part C, 9.3.9.2 and
/// Appendix A), so a host that keeps slowing the link down is not sent a
/// stream of L2CAP requests.
const HOST_RECLAIM_COOLDOWN: Duration = Duration::from_secs(30);
/// Longest connection interval a tuned link may have.
const TUNE_MAX_INTERVAL: Duration = Duration::from_millis(15);
/// Peripheral latency asked of every host.
const HOST_LATENCY: u16 = 30;
/// Supervision timeout asked of every host; it has to exceed
/// (1 + latency) x interval x 2 = 930 ms at 15 ms.
const HOST_SUPERVISION: Duration = Duration::from_secs(6);
/// Minimum interval of each rung of the parameter ladder; the maximum is
/// always `TUNE_MAX_INTERVAL`. A host that turns down a wide range, or
/// grants the interval but no latency, often takes a narrower one.
const TUNE_RUNGS_US: [u64; 3] = [7_500, 11_250, 15_000];
/// Pause before a report the packet pool refused is offered again; it
/// doubles up to `NOTIFY_HOLD_MAX` while the pool stays full.
const NOTIFY_HOLD_MIN: Duration = Duration::from_millis(5);
const NOTIFY_HOLD_MAX: Duration = Duration::from_millis(50);
/// Room for an encoded `RpcResponse::Error`, small enough for one chunk at
/// the default MTU.
const ERROR_RESPONSE_LEN: usize = 8;
/// Smallest ATT MTU that carries a whole Raw HID input report in one
/// notification: the stack cuts longer ones short instead of failing.
const RAW_HID_MIN_ATT_MTU: u16 = 3 + USB_RAW_HID_REPORT_SIZE as u16;
/// How long the last response may take to leave the radio before a reset
/// into the bootloader, and a margin for the host to act on it.
const BOOTLOADER_FLUSH: Duration = Duration::from_secs(1);
const BOOTLOADER_GRACE: Duration = Duration::from_millis(100);

mod server {
    // The service macros emit items this module does not use by name.
    #![allow(dead_code, missing_docs)]

    use super::*;

    /// Readable before pairing, so a host can identify the device.
    #[gatt_service(uuid = "180a")]
    pub(super) struct DeviceInformation {
        #[characteristic(uuid = "2a29", read, value = MANUFACTURER)]
        manufacturer: &'static str,
        #[characteristic(uuid = "2a24", read, value = PRODUCT)]
        model: &'static str,
        #[characteristic(uuid = "2a50", read, value = PNP_ID)]
        pnp_id: [u8; 7],
    }

    /// This half's battery. No User Description, like Zephyr's BAS, so
    /// hosts take it for the main battery.
    #[gatt_service(uuid = "180f")]
    pub(super) struct Battery {
        #[descriptor(uuid = "2904", read = encrypted, value = MAIN_BATTERY_FORMAT)]
        #[characteristic(uuid = "2a19", read, notify, value = BATTERY_FULL, permissions(encrypted))]
        pub(super) level: u8,
    }

    /// The other half's battery, in a second Battery Service as ZMK's
    /// split battery proxy serves it.
    #[gatt_service(uuid = "180f")]
    pub(super) struct PeripheralBattery {
        #[descriptor(uuid = "2904", read = encrypted, value = AUX_BATTERY_FORMAT)]
        #[descriptor(uuid = "2901", read = encrypted, value = PERIPHERAL_BATTERY_NAME)]
        #[characteristic(uuid = "2a19", read, notify, value = 0, permissions(encrypted))]
        pub(super) level: u8,
    }

    /// Report ID 1 is the keyboard (8-byte input, 1-byte LED output), report
    /// ID 2 the 2-byte consumer input, report ID 3 the 64-byte vendor Raw
    /// HID input and output carrying the configuration RPC, report ID 4 the
    /// 13-byte overflow key bitmap, as described by `BLE_HID_REPORT_MAP`.
    ///
    /// There is no Service Changed characteristic, so bonded hosts may keep
    /// an old attribute table: new characteristics go last, where they move
    /// no handle of this service.
    #[gatt_service(uuid = "1812")]
    pub(super) struct Hid {
        #[characteristic(uuid = "2a4a", read, value = HID_INFORMATION, permissions(encrypted))]
        information: [u8; 4],
        #[characteristic(uuid = "2a4b", read, value = BLE_HID_REPORT_MAP, permissions(encrypted))]
        report_map: &'static [u8],
        #[characteristic(uuid = "2a4c", write_without_response, permissions(encrypted))]
        pub(super) control_point: u8,
        #[characteristic(uuid = "2a4e", read, write_without_response, value = REPORT_PROTOCOL, permissions(encrypted))]
        pub(super) protocol_mode: u8,
        // The input reports are notified, never stored: a read returns the
        // initial all-zero value on every link.
        #[descriptor(uuid = "2908", read = encrypted, value = [KEYBOARD_REPORT_ID, INPUT_REPORT])]
        #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
        pub(super) keyboard: [u8; HidReport::KEYBOARD_REPORT_LEN],
        #[descriptor(uuid = "2908", read = encrypted, value = [KEYBOARD_REPORT_ID, OUTPUT_REPORT])]
        #[characteristic(
            uuid = "2a4d",
            read,
            write,
            write_without_response,
            permissions(encrypted)
        )]
        pub(super) leds: u8,
        #[descriptor(uuid = "2908", read = encrypted, value = [CONSUMER_REPORT_ID, INPUT_REPORT])]
        #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
        pub(super) consumer: [u8; HidReport::CONSUMER_REPORT_LEN],
        // RPC chunks, one per report, the same as on USB Raw HID. The output
        // report is never stored either: writes are reassembled per link.
        #[descriptor(uuid = "2908", read = encrypted, value = [RAW_HID_REPORT_ID, INPUT_REPORT])]
        #[characteristic(
            uuid = "2a4d",
            read,
            notify,
            value = [0; USB_RAW_HID_REPORT_SIZE],
            permissions(encrypted)
        )]
        pub(super) raw_hid_in: [u8; USB_RAW_HID_REPORT_SIZE],
        #[descriptor(uuid = "2908", read = encrypted, value = [RAW_HID_REPORT_ID, OUTPUT_REPORT])]
        #[characteristic(
            uuid = "2a4d",
            read,
            write,
            write_without_response,
            value = [0; USB_RAW_HID_REPORT_SIZE],
            permissions(encrypted)
        )]
        pub(super) raw_hid_out: [u8; USB_RAW_HID_REPORT_SIZE],
        #[descriptor(uuid = "2908", read = encrypted, value = [OVERFLOW_REPORT_ID, INPUT_REPORT])]
        #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
        pub(super) overflow: [u8; HidReport::OVERFLOW_REPORT_LEN],
    }

    #[gatt_service(uuid = CONFIG_SERVICE)]
    pub(super) struct Config {
        #[characteristic(uuid = CONFIG_RX, write, write_without_response, permissions(encrypted))]
        pub(super) rx: Vec<u8, BLE_MAX_CHUNK_SIZE>,
        #[characteristic(uuid = CONFIG_TX, notify, permissions(encrypted))]
        pub(super) tx: Vec<u8, BLE_MAX_CHUNK_SIZE>,
    }

    /// The attribute permissions make the stack demand encryption; [`Guard`]
    /// decides on top of that whether the peer is the bonded host. One table
    /// of subscriptions per host profile.
    #[gatt_server(
        connections_max = 4,
        attribute_table_size = trouble_host::gap::GAP_SERVICE_ATTRIBUTE_COUNT
            + crate::ble::PPCP_ATTRIBUTES
            + DeviceInformation::ATTRIBUTE_COUNT
            + Battery::ATTRIBUTE_COUNT
            + PeripheralBattery::ATTRIBUTE_COUNT
            + Hid::ATTRIBUTE_COUNT
            + Config::ATTRIBUTE_COUNT
    )]
    pub(super) struct HostServer {
        pub(super) device: DeviceInformation,
        pub(super) battery: Battery,
        pub(super) peripheral_battery: PeripheralBattery,
        pub(super) hid: Hid,
        pub(super) config: Config,
    }
}
use server::HostServer;

// ---------------------------------------------------------------------------
// Link parameters.
// ---------------------------------------------------------------------------

/// Asked of every host once it is trusted, whether its profile is active or
/// in the background: a short interval for latency, and enough peripheral
/// latency to idle cheaply. A background link sends no reports, so it
/// already sleeps through up to 30 intervals at a time, and switching
/// profiles needs no renegotiation that a host may take seconds over.
/// `rung` indexes [`TUNE_RUNGS_US`].
fn host_params(rung: usize) -> RequestedConnParams {
    RequestedConnParams {
        min_connection_interval: Duration::from_micros(TUNE_RUNGS_US[rung]),
        max_connection_interval: TUNE_MAX_INTERVAL,
        max_latency: HOST_LATENCY,
        min_event_length: Duration::from_micros(0),
        max_event_length: Duration::from_micros(0),
        supervision_timeout: HOST_SUPERVISION,
    }
}

/// The link runs at an interval the ladder asks for.
fn interval_ok(params: ConnParams) -> bool {
    params.conn_interval <= TUNE_MAX_INTERVAL
}

/// The link runs as the ladder asks for, idling included.
fn params_ok(params: ConnParams) -> bool {
    interval_ok(params) && params.peripheral_latency > 0
}

/// How a finished negotiation left the link.
fn tune_state(params: ConnParams) -> ParamTuneState {
    if params_ok(params) {
        ParamTuneState::Optimal
    } else if interval_ok(params) {
        ParamTuneState::IntervalOnlyNoLatency
    } else {
        ParamTuneState::HostSlowOverride
    }
}

/// Climbs the parameter ladder until the link has a short interval and
/// nonzero latency, or every rung was tried. A rung that only gets the
/// interval does not end the climb: the next, narrower one may get the
/// latency too. Rungs are at least `TUNE_WAIT` apart. `params_updated` is
/// signalled for every completed update of the link parameters.
async fn request_host_params(
    stack: &BleStack<'_>,
    gatt: &Gatt<'_, '_>,
    params_updated: &Wake,
    index: u8,
) {
    let mut rung_tried = 0;
    if !params_ok(gatt.raw().params()) {
        for rung in 0..TUNE_RUNGS_US.len() {
            rung_tried = rung as u8 + 1;
            diag::host(index, |h| {
                h.tune_state = ParamTuneState::Negotiating;
                h.tune_rung = rung_tried;
            });
            params_updated.reset();
            let mut sent_at = Instant::now();
            let mut requested = gatt
                .raw()
                .update_connection_params(stack, &host_params(rung))
                .await
                .is_ok();
            if !requested {
                // The controller is still busy with an earlier procedure.
                Timer::after(TUNE_DELAY).await;
                params_updated.reset();
                sent_at = Instant::now();
                requested = gatt
                    .raw()
                    .update_connection_params(stack, &host_params(rung))
                    .await
                    .is_ok();
            }
            // Rungs go out at least `TUNE_WAIT` apart.
            let deadline = Instant::now().max(sent_at + TUNE_WAIT);
            if requested {
                // The update may also complete without a word.
                select(params_updated.wait(), Timer::at(deadline)).await;
            }
            if params_ok(gatt.raw().params()) {
                break;
            }
            Timer::at(deadline).await;
        }
    }
    let state = tune_state(gatt.raw().params());
    diag::host(index, |h| {
        h.tune_state = state;
        h.tune_rung = rung_tried;
    });
}

/// Records what a host link starts with: parameters, PHY and ATT MTU.
async fn link_diag(stack: &BleStack<'_>, gatt: &Gatt<'_, '_>, index: u8) {
    let conn = gatt.raw();
    params_diag(index, conn.params());
    let phy = conn.read_phy(stack).await.ok();
    let mtu = conn.att_mtu();
    diag::host(index, |h| {
        h.connected = true;
        h.att_mtu = mtu;
        if let Some((tx, rx)) = phy {
            h.tx_phy = diag::phy(tx);
            h.rx_phy = diag::phy(rx);
        }
    });
}

fn params_diag(index: u8, params: ConnParams) {
    diag::host(index, |h| {
        h.conn_interval_us = params.conn_interval.as_micros() as u32;
        h.peripheral_latency = params.peripheral_latency;
        h.supervision_timeout_ms = params.supervision_timeout.as_millis() as u16;
        // A settled link whose host kept the short interval but changed the
        // latency is re-graded; a slow interval is the reclaim loop's call.
        let settled = matches!(
            h.tune_state,
            ParamTuneState::Optimal | ParamTuneState::IntervalOnlyNoLatency
        );
        if settled && interval_ok(params) {
            h.tune_state = tune_state(params);
        }
    });
}

/// Notifies one HID report, timing it for the diagnostics.
async fn notify_report<F: core::future::Future<Output = Result<(), trouble_host::Error>>>(
    send: impl FnMut() -> F,
) -> Result<(), trouble_host::Error> {
    let started = Instant::now();
    let result = notify_retrying(send).await;
    let took = started.elapsed().as_micros() as u32;
    diag::update(|d| {
        d.max_notify_us = d.max_notify_us.max(took);
        if result.is_ok() {
            d.hid_reports_sent = d.hid_reports_sent.saturating_add(1);
        }
    });
    result
}

// ---------------------------------------------------------------------------
// Configuration RPC plumbing.
// ---------------------------------------------------------------------------

/// Where a request came in, and so where its response goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RpcChannel {
    /// The `Config` service: chunks sized to the link's MTU.
    ConfigGatt,
    /// HID report ID 3: one 64-byte chunk per report, as on USB.
    RawHid,
}

struct Request {
    slot: u8,
    link: u32,
    channel: RpcChannel,
    msg_id: u8,
    payload: Bytes,
}

struct Response {
    link: u32,
    channel: RpcChannel,
    msg_id: u8,
    reply: RpcReply,
}

/// Carries configuration requests from the links to the coordinator and the
/// replies back. The coordinator takes one request at a time, so the links
/// share one queue. It outlives the links, so a reset into the bootloader
/// that the coordinator granted still happens if the host hangs up first.
struct Rpc {
    requests: Channel<NoopRawMutex, Request, 2>,
    responses: [Channel<NoopRawMutex, Response, 1>; HOST_SLOTS],
    /// Per slot, the link that may receive responses; 0 while there is none.
    live: [Cell<u32>; HOST_SLOTS],
}

impl Rpc {
    /// Initializes an `Rpc` at `place`, one field at a time, so the
    /// response buffers are never assembled on the stack.
    ///
    /// # Safety
    ///
    /// `place` must be valid for writes and properly aligned.
    unsafe fn init(place: *mut Self) {
        // SAFETY: the caller guarantees `place`; every field is written once.
        unsafe {
            (&raw mut (*place).requests).write(Channel::new());
            for i in 0..HOST_SLOTS {
                (&raw mut (*place).responses[i]).write(Channel::new());
                (&raw mut (*place).live[i]).write(Cell::new(0));
            }
        }
    }

    /// Executes requests one at a time. Never returns.
    async fn work(&self) {
        loop {
            let request = self.requests.receive().await;
            let slot = usize::from(request.slot);
            if self.live[slot].get() != request.link {
                // Asked over a link that has ended since.
                continue;
            }
            let reply = bus::rpc(Transport::Ble, &request.payload).await;
            let response = Response {
                link: request.link,
                channel: request.channel,
                msg_id: request.msg_id,
                reply,
            };
            let undelivered = if self.live[slot].get() == response.link {
                // Never blocks: a host that outruns its own responses loses
                // the surplus.
                self.responses[slot]
                    .try_send(response)
                    .err()
                    .map(|TrySendError::Full(response)| response)
            } else {
                Some(response)
            };
            if undelivered.is_some_and(|response| response.reply.bootloader) {
                enter_bootloader();
            }
        }
    }

    /// Stops delivery to the link of `slot` that just ended and discards
    /// its backlog. Requests it still has queued are skipped by `work`.
    fn retire(&self, slot: usize) {
        self.live[slot].set(0);
        while let Ok(response) = self.responses[slot].try_receive() {
            if response.reply.bootloader {
                enter_bootloader();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// State shared by the profiles.
// ---------------------------------------------------------------------------

type Wake = Signal<NoopRawMutex, ()>;

/// What a slot is told to do with its link and its bond.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotCmd {
    /// Drop the link, keep the bond.
    Disconnect,
    /// Drop the link and forget the bond.
    Clear,
}

/// One profile, as seen by everything but the task that owns its bond.
struct HostSlot<'a> {
    /// A link is being served, or the slot is not ready for one.
    busy: Cell<bool>,
    /// Mirrors of the slot's [`Guard`], for the advertiser.
    open: Cell<bool>,
    locked: Cell<bool>,
    identity: Cell<Option<Identity>>,
    /// The host's last trusted link came from a private address, as far as
    /// the store knows; see [`wren_core::reconnect`].
    private: Cell<Option<bool>>,
    /// This is the profile that gets the keys.
    active: Cell<bool>,
    /// The slot left active while a report may have been held or in flight;
    /// cleared once an empty report has been flushed to the host.
    release_pending: Cell<bool>,
    /// The link is trusted, so reports may be queued for it.
    up: Cell<bool>,
    /// A new link, handed over by the advertiser.
    link: Signal<NoopRawMutex, Conn<'a>>,
    /// The latest command, with `Clear` outliving `Disconnect`.
    cmd: Signal<NoopRawMutex, SlotCmd>,
    /// Reports for the host, while the profile is active and its link up.
    /// As deep as `bus::BLE_HID`, so that a burst of typing or a few radio
    /// retries do not overflow it.
    hid: Channel<NoopRawMutex, HidReport, { bus::HID_QUEUE }>,
    /// A pairing on another link replaced this slot's bond in the stack.
    mend: Wake,
    /// The pairing window open on this profile, by its id: a new host may
    /// pair in place of the bonded one.
    window: Cell<Option<u16>>,
    /// `window` changed, for the task that owns the bond.
    window_wake: Wake,
    // One per waiter, so that a change wakes each of them. Every waiter
    // reads the state it waits for, so a wake-up without a change is fine.
    /// `active` changed, for whoever decides to drop the link.
    stop_wake: Wake,
    /// `active` changed, for the reports.
    reports_wake: Wake,
    /// The transmit power changed.
    power_wake: Wake,
    /// A battery level changed.
    battery_wake: Wake,
}

impl HostSlot<'_> {
    fn new() -> Self {
        Self {
            // Until the slot's task has taken stock.
            busy: Cell::new(true),
            open: Cell::new(false),
            locked: Cell::new(true),
            identity: Cell::new(None),
            private: Cell::new(None),
            active: Cell::new(false),
            release_pending: Cell::new(false),
            up: Cell::new(false),
            link: Signal::new(),
            cmd: Signal::new(),
            hid: Channel::new(),
            mend: Signal::new(),
            window: Cell::new(None),
            window_wake: Signal::new(),
            stop_wake: Signal::new(),
            reports_wake: Signal::new(),
            power_wake: Signal::new(),
            battery_wake: Signal::new(),
        }
    }

    /// Publishes what `guard` currently allows.
    fn sync(&self, guard: &Guard) {
        self.open.set(guard.open());
        self.locked.set(guard.locked());
        self.identity.set(guard.identity());
    }

    /// The slot is bonded to `peer`.
    fn bonded_to(&self, peer: &Identity) -> bool {
        self.identity
            .get()
            .is_some_and(|identity| identity.match_identity(peer))
    }

    /// Makes this the profile that gets the keys, or takes that away.
    fn activate(&self, active: bool) {
        self.active.set(active);
        // Reports are meant for whoever was active when they were made.
        self.hid.clear();
        // A battery update held back while in the background goes out now.
        self.battery_wake.signal(());
        if !active {
            // Latched so a rapid switch away and back still flushes all-keys-up
            // before sending reports from the new session.
            self.release_pending.set(true);
        }
        self.stop_wake.signal(());
        self.reports_wake.signal(());
    }

    fn command(&self, cmd: SlotCmd) {
        // A `Clear` that was not acted on yet must not get lost.
        let pending = self.cmd.try_take();
        let clear = cmd == SlotCmd::Clear || pending == Some(SlotCmd::Clear);
        self.cmd.signal(if clear {
            SlotCmd::Clear
        } else {
            SlotCmd::Disconnect
        });
    }
}

struct Hosts<'a> {
    slots: [HostSlot<'a>; HOST_SLOTS],
    /// The active profile; its slot has `active` set.
    active: Cell<u8>,
    /// The latest choice of profile acted on.
    seen: Cell<ProfileChoice>,
    /// Transmit power of every host link.
    tx_dbm: Cell<i8>,
    /// Last valid battery level, if there was one.
    battery: Cell<Option<u8>>,
    /// Last valid battery level of the other half, if there was one.
    peripheral_battery: Cell<Option<u8>>,
    /// The keyboard is in use (`PowerState::Active`): background links keep
    /// their battery updates until it idles, so as not to take radio time
    /// from the active host's reports.
    typing: Cell<bool>,
    /// Something the advertiser decides on has changed.
    adv_wake: Wake,
    /// Profile owed one directed attempt, cleared on use or at burst end.
    directed_for: Cell<Option<u8>>,
    /// Number of the latest link. Never 0 once there was one.
    links: Cell<u32>,
    rpc: Rpc,
}

impl<'a> Hosts<'a> {
    /// Builds the hosts in `place`, field by field. Built by value, the
    /// 6.5 KB struct and its parts went through three stack temporaries on
    /// the deepest path of the central's stack.
    ///
    /// `place` is never dropped. Nothing in `Hosts` needs to be: a link left
    /// in a slot's `link` signal is closed by the controller with the stack.
    fn init(place: &mut MaybeUninit<Self>, choice: ProfileChoice, tx_dbm: i8) -> &Self {
        let active = choice.slot();
        let p = place.as_mut_ptr();
        // SAFETY: `p` comes from a live `MaybeUninit<Self>`, and every field
        // is written exactly once before the reference is formed.
        unsafe {
            for i in 0..HOST_SLOTS {
                (&raw mut (*p).slots[i]).write(HostSlot::new());
            }
            (&raw mut (*p).active).write(Cell::new(active));
            (&raw mut (*p).seen).write(Cell::new(choice));
            (&raw mut (*p).tx_dbm).write(Cell::new(tx_dbm));
            (&raw mut (*p).battery).write(Cell::new(None));
            (&raw mut (*p).peripheral_battery).write(Cell::new(None));
            (&raw mut (*p).typing).write(Cell::new(true));
            (&raw mut (*p).adv_wake).write(Signal::new());
            (&raw mut (*p).directed_for).write(Cell::new(None));
            (&raw mut (*p).links).write(Cell::new(0));
            Rpc::init(&raw mut (*p).rpc);
            let hosts = place.assume_init_ref();
            hosts.active_slot().active.set(true);
            hosts
        }
    }

    fn active_slot(&self) -> &HostSlot<'a> {
        &self.slots[usize::from(self.active.get())]
    }

    /// Switches to the profile `choice` names. Nothing is disconnected: the
    /// hosts only trade places.
    fn select(&self, choice: ProfileChoice) {
        // Every host switched away from, even one switched back to since,
        // is told that every key was released.
        let left = choice.left_since(&self.seen.replace(choice));
        let next = choice.slot();
        if left == 0 {
            return;
        }
        for (i, slot) in self.slots.iter().enumerate() {
            if left & 1 << i != 0 {
                slot.activate(false);
            }
        }
        self.active.set(next);
        self.slots[usize::from(next)].activate(true);
        // Its host is likely in reach and about to be used.
        self.directed_for.set(Some(next));
        self.adv_wake.signal(());
    }

    /// Queues `report` for the active profile's host.
    fn route(&self, report: HidReport) {
        let slot = self.active_slot();
        if !slot.up.get() {
            return;
        }
        // The link does not keep up: at most the oldest report goes. A
        // report holds the whole state, so no key is left stuck.
        bus::push_report(&slot.hid, report);
    }

    fn set_power_state(&self, state: PowerState) {
        self.typing.set(state == PowerState::Active);
        for slot in &self.slots {
            slot.battery_wake.signal(());
        }
    }

    fn command(&self, slot: u8, cmd: SlotCmd) {
        if let Some(slot) = self.slots.get(usize::from(slot)) {
            slot.command(cmd);
        }
    }

    /// Opens `window` on its slot and closes any other.
    fn pair(&self, window: Option<OpenWindow>) {
        for (index, host) in (0..).zip(&self.slots) {
            let id = window.filter(|w| w.slot == index).map(|w| w.id);
            if host.window.replace(id) == id {
                continue;
            }
            host.window_wake.signal(());
            host.stop_wake.signal(());
            if id.is_some() && host.identity.get().is_some() {
                // Makes room for the new host.
                host.command(SlotCmd::Disconnect);
            }
        }
        self.adv_wake.signal(());
    }

    /// Publishes what the guard of `index` allows.
    fn sync(&self, index: u8, guard: &Guard) {
        self.slots[usize::from(index)].sync(guard);
        #[cfg(feature = "screen")]
        bus::screen::BONDS.signal(
            (0..)
                .zip(&self.slots)
                .filter(|(_, slot)| slot.identity.get().is_some())
                .fold(0, |mask, (index, _)| mask | 1 << index),
        );
    }

    fn set_tx_power(&self, dbm: i8) {
        self.tx_dbm.set(dbm);
        for slot in &self.slots {
            slot.power_wake.signal(());
        }
    }

    /// Unknown levels are skipped; the last valid one stays readable.
    fn set_battery(&self, server: &HostServer<'_>, level: u8) {
        if level > BATTERY_FULL {
            return;
        }
        let _ = server.battery.level.set(&server.server, &level);
        self.battery.set(Some(level));
        for slot in &self.slots {
            slot.battery_wake.signal(());
        }
    }

    /// As [`Hosts::set_battery`], for the other half. It reports 0 once
    /// that half is gone.
    fn set_peripheral_battery(&self, server: &HostServer<'_>, level: u8) {
        if level > BATTERY_FULL {
            return;
        }
        let _ = server.peripheral_battery.level.set(&server.server, &level);
        self.peripheral_battery.set(Some(level));
        for slot in &self.slots {
            slot.battery_wake.signal(());
        }
    }

    fn next_link(&self) -> u32 {
        let id = self.links.get().wrapping_add(1).max(1);
        self.links.set(id);
        id
    }
}

/// What every future of the host links works on.
struct Ctx<'a, 's, 'h> {
    stack: &'a BleStack<'s>,
    store: &'h SharedStore,
    server: &'h HostServer<'s>,
    hosts: &'h Hosts<'a>,
}

/// Runs the BLE host links of the central half. Never returns unless the
/// GATT table cannot be built.
pub async fn run(stack: &BleStack<'static>, store: &SharedStore) {
    // Static rather than in this future: the central runs this once per
    // boot, and building it here put the 3 KB table through the deepest
    // stack frame.
    static SERVER: static_cell::StaticCell<HostServer<'static>> = static_cell::StaticCell::new();
    let Some(server) = SERVER.try_init_with(|| {
        HostServer::new(crate::ble::gap_table(
            PRODUCT,
            &appearance::human_interface_device::KEYBOARD,
        ))
    }) else {
        return;
    };
    let server = &*server;
    let (
        Some(adv),
        Some(mut profile),
        Some(mut tx_power),
        Some(mut battery),
        Some(mut peripheral_battery),
        Some(power),
    ) = (
        bus::ADV.receiver(),
        bus::PROFILE.receiver(),
        bus::HOST_TX.receiver(),
        bus::BATTERY.receiver(),
        bus::PERIPHERAL_BATTERY.receiver(),
        bus::POWER_STATE.receiver(),
    )
    else {
        return;
    };
    // Every profile's bond is known to the stack, and every profile's
    // subscriptions are at hand, before any host can connect. A bond only
    // leaves the stack again when its profile is cleared.
    let guards = [
        Guard::load(stack, store, 0, WINDOW_ONLY).await,
        Guard::load(stack, store, 1, WINDOW_ONLY).await,
        Guard::load(stack, store, 2, WINDOW_ONLY).await,
        Guard::load(stack, store, 3, WINDOW_ONLY).await,
    ];
    let masks = [
        stored_subscriptions(store, 0).await,
        stored_subscriptions(store, 1).await,
        stored_subscriptions(store, 2).await,
        stored_subscriptions(store, 3).await,
    ];
    let mut private = [None; HOST_SLOTS];
    for (slot, private) in (0..).zip(&mut private) {
        *private = store.lock().await.load_host_private(slot).await;
    }
    let choice = profile.try_get().unwrap_or(ProfileChoice::START);
    let mut place = MaybeUninit::uninit();
    let hosts = Hosts::init(&mut place, choice, tx_power.try_get().unwrap_or(0));
    for (slot, private) in hosts.slots.iter().zip(private) {
        slot.private.set(private);
    }
    if let Some(level) = battery.try_get() {
        hosts.set_battery(server, level);
    }
    if let Some(level) = peripheral_battery.try_get() {
        hosts.set_peripheral_battery(server, level);
    }
    let ctx = Ctx {
        stack,
        store,
        server,
        hosts,
    };
    let inputs = Inputs {
        profile,
        tx_power,
        battery,
        peripheral_battery,
        power,
    };
    let [guard0, guard1, guard2, guard3] = guards;
    let slots = join4(
        slot_task(&ctx, 0, guard0, masks[0]),
        slot_task(&ctx, 1, guard1, masks[1]),
        slot_task(&ctx, 2, guard2, masks[2]),
        slot_task(&ctx, 3, guard3, masks[3]),
    );
    join4(
        hosts.rpc.work(),
        router(&ctx, inputs),
        advertiser(&ctx, adv),
        slots,
    )
    .await;
}

/// What the host bonded to `slot` subscribed to. Unreadable means nothing.
async fn stored_subscriptions(store: &SharedStore, slot: u8) -> u8 {
    let stored = store.lock().await.try_load_host_cccd(slot).await;
    stored.ok().flatten().unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Routing.
// ---------------------------------------------------------------------------

/// Bus inputs that concern more than one link. Each receiver is taken once.
struct Inputs {
    profile: StateRx<ProfileChoice>,
    tx_power: StateRx<i8>,
    battery: StateRx<u8>,
    peripheral_battery: StateRx<u8>,
    power: StateRx<PowerState>,
}

/// Passes what arrives on the bus on to the slots it is meant for. Nothing
/// else reads these inputs. Never returns.
async fn router(ctx: &Ctx<'_, '_, '_>, mut inputs: Inputs) {
    let hosts = ctx.hosts;
    loop {
        let levels = select4(
            inputs.tx_power.changed(),
            inputs.battery.changed(),
            inputs.peripheral_battery.changed(),
            inputs.power.changed(),
        );
        // A profile switch comes first: the reports queued behind it are
        // meant for the new profile.
        let input = select4(
            inputs.profile.changed(),
            select(bus::HOST_CMD.receive(), pairing()),
            bus::BLE_HID.receive(),
            levels,
        );
        match input.await {
            Either4::First(next) => hosts.select(next),
            Either4::Second(Either::First(HostCmd::Clear(slot))) => {
                hosts.command(slot, SlotCmd::Clear);
            }
            Either4::Second(Either::First(HostCmd::Disconnect(slot))) => {
                hosts.command(slot, SlotCmd::Disconnect);
            }
            Either4::Second(Either::Second(slot)) => hosts.pair(slot),
            Either4::Third(report) => hosts.route(report),
            Either4::Fourth(Either4::First(dbm)) => hosts.set_tx_power(dbm),
            Either4::Fourth(Either4::Second(level)) => hosts.set_battery(ctx.server, level),
            Either4::Fourth(Either4::Third(level)) => {
                hosts.set_peripheral_battery(ctx.server, level);
            }
            Either4::Fourth(Either4::Fourth(state)) => hosts.set_power_state(state),
        }
    }
}

/// The pairing window the coordinator opened, whenever that changes. Only
/// a dongle with a screen has windows.
async fn pairing() -> Option<OpenWindow> {
    #[cfg(feature = "screen")]
    return bus::screen::PAIRING.wait().await;
    #[cfg(not(feature = "screen"))]
    pending().await
}

// ---------------------------------------------------------------------------
// Advertising.
// ---------------------------------------------------------------------------

/// How to advertise.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Plan {
    interval: Duration,
    /// Discoverable, because the active profile can be paired.
    open: bool,
    /// At the burst interval, for a bonded host.
    burst: bool,
    /// Directed at this bonded host first, instead of undirected.
    directed: Option<Address>,
}

/// Advertising is for the active profile: only while that has no link, and
/// can have one.
///
/// A [`AdvMode::Burst`] is only worth its airtime for a bonded host, which
/// is likely in reach and listening: an open profile advertises at the
/// `Fast` interval instead, discoverable and undirected as always. The
/// bonded host also gets the one directed advertisement it is owed, if
/// [`wren_core::reconnect::direct_to`] says it would answer one.
fn plan(hosts: &Hosts<'_>, mode: AdvMode) -> Option<Plan> {
    let slot = hosts.active_slot();
    if slot.busy.get() || slot.locked.get() {
        return None;
    }
    let open = slot.open.get();
    let bonded = slot.identity.get().filter(|_| !open);
    if !open && bonded.is_none() {
        // An empty profile that waits for its pairing window: no host
        // could connect.
        return None;
    }
    let mode = match mode {
        AdvMode::Burst if bonded.is_none() => AdvMode::Fast,
        mode => mode,
    };
    let interval = Duration::from_millis(u64::from(mode.interval_ms()?));
    let owed = mode == AdvMode::Burst && hosts.directed_for.get() == Some(hosts.active.get());
    let directed = bonded
        .filter(|identity| {
            owed && wren_core::reconnect::direct_to(
                identity.addr.kind.as_raw(),
                identity.addr.addr.into_inner(),
                identity.irk.is_some(),
                slot.private.get(),
            )
        })
        .map(|identity| identity.addr);
    Some(Plan {
        interval,
        open,
        burst: mode == AdvMode::Burst,
        directed,
    })
}

/// A burst that starts is owed a directed advertisement; a mode other
/// than `Burst` ends what is owed.
fn note_mode(hosts: &Hosts<'_>, previous: Option<AdvMode>, mode: AdvMode) {
    if mode != AdvMode::Burst {
        hosts.directed_for.set(None);
    } else if previous != Some(AdvMode::Burst) {
        hosts.directed_for.set(Some(hosts.active.get()));
    }
}

/// How one round of advertising ended.
enum Advertised<'a> {
    /// A host connected to the undirected advertising.
    Undirected(Conn<'a>),
    /// The host connected to the directed advertising.
    Directed(Conn<'a>),
    /// The controller refused to advertise.
    Refused,
    /// The directed advertising ended without a link.
    DirectedOver(DirectedOutcome),
}

/// Advertises as [`plan`] says and hands each new link to the slot it
/// belongs to. Never returns.
async fn advertiser<'a>(ctx: &Ctx<'a, '_, '_>, mut adv: StateRx<AdvMode>) {
    let hosts = ctx.hosts;
    let mut radio = ctx.stack.peripheral();
    let mut mode = adv.get().await;
    // Start the 20 ms undirected burst immediately on System OFF wake.
    // Later mode changes and explicit profile selections still use note_mode.
    if wren_core::reconnect::direct_first_burst(
        crate::panic::woke_from_off(),
        cfg!(feature = "fast-reconnect"),
    ) {
        note_mode(hosts, None, mode);
    } else {
        hosts.directed_for.set(None);
    }
    loop {
        let Some(current) = plan(hosts, mode) else {
            if let Either::First(next) = select(adv.changed(), hosts.adv_wake.wait()).await {
                note_mode(hosts, Some(mode), next);
                mode = next;
            }
            continue;
        };
        diag::host_advertising(current.directed.is_none() && current.burst);
        let ended = {
            let radio = &mut radio;
            let mut advertising = pin!(async {
                let dbm = hosts.tx_dbm.get();
                match current.directed {
                    Some(peer) => match advertise_directed(ctx.stack, dbm, radio, peer).await {
                        Ok(conn) => Advertised::Directed(conn),
                        Err(outcome) => Advertised::DirectedOver(outcome),
                    },
                    None => match advertise(ctx.stack, dbm, radio, current.interval, current.open)
                        .await
                    {
                        Some(conn) => Advertised::Undirected(conn),
                        None => Advertised::Refused,
                    },
                }
            });
            loop {
                let woken = select3(&mut advertising, adv.changed(), hosts.adv_wake.wait());
                match woken.await {
                    Either3::First(ended) => break Some(ended),
                    Either3::Second(next) => {
                        note_mode(hosts, Some(mode), next);
                        mode = next;
                    }
                    Either3::Third(()) => {}
                }
                // Most changes leave the advertising as it is.
                if plan(hosts, mode) != Some(current) {
                    break None;
                }
            }
        };
        if current.directed.is_some() {
            // Whatever became of it, it is not repeated for this profile,
            // unless a switch to it asks again.
            let outcome = match &ended {
                None => DirectedOutcome::Cancelled,
                Some(Advertised::Directed(_)) => DirectedOutcome::Connected,
                Some(Advertised::DirectedOver(outcome)) => *outcome,
                Some(Advertised::Undirected(_) | Advertised::Refused) => DirectedOutcome::Cancelled,
            };
            diag::host_directed(outcome);
            if ended.is_some() && hosts.directed_for.get() == Some(hosts.active.get()) {
                hosts.directed_for.set(None);
            }
        }
        let backoff = match ended {
            // A changed plan, or directed advertising that went unanswered:
            // undirected advertising takes over at once.
            None | Some(Advertised::DirectedOver(_)) => continue,
            Some(Advertised::Refused) => RETRY_BACKOFF,
            Some(Advertised::Undirected(conn)) => {
                if admit(ctx, conn, ReconnectPath::Undirected).await {
                    continue;
                }
                WRONG_HOST_BACKOFF
            }
            Some(Advertised::Directed(conn)) => {
                if admit(ctx, conn, ReconnectPath::Directed).await {
                    continue;
                }
                WRONG_HOST_BACKOFF
            }
        };
        // A peer that keeps being turned away must not keep the radio busy.
        let paused = select3(Timer::after(backoff), adv.changed(), hosts.adv_wake.wait());
        if let Either3::Second(next) = paused.await {
            note_mode(hosts, Some(mode), next);
            mode = next;
        }
    }
}

/// Hands a new link to the slot it belongs to. `false` if the peer was
/// turned away instead.
async fn admit<'a>(ctx: &Ctx<'a, '_, '_>, conn: Conn<'a>, path: ReconnectPath) -> bool {
    let hosts = ctx.hosts;
    let peer = conn.peer_identity();
    let index = if let Some(index) = hosts.slots.iter().position(|slot| slot.bonded_to(&peer)) {
        // A bonded host belongs to its own profile, active or not.
        Some(index)
    } else if ctx
        .stack
        .with_bond_information(|bonds| bonds.iter().any(|bond| bond.identity.match_identity(&peer)))
    {
        // Bonded, but not as the host of a profile.
        None
    } else {
        // A stranger can only pair, and only into the active profile.
        Some(usize::from(hosts.active.get())).filter(|&index| hosts.slots[index].open.get())
    };
    match index.map(|index| (index, &hosts.slots[index])) {
        Some((index, slot)) if !slot.busy.get() && !slot.locked.get() => {
            slot.busy.set(true);
            slot.link.signal(conn);
            diag::host_connected(index as u8, path);
            true
        }
        _ => {
            close(&conn).await;
            false
        }
    }
}

/// Advertises until a host connects. `None` if the controller refused.
async fn advertise<'a>(
    stack: &BleStack<'_>,
    dbm: i8,
    radio: &mut Peripheral<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool>,
    interval: Duration,
    open: bool,
) -> Option<Conn<'a>> {
    // Only a profile that can be paired shows up in a host's device list;
    // a bonded host reconnects by address.
    let flags = if open {
        LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED
    } else {
        BR_EDR_NOT_SUPPORTED
    };
    let identity = [
        AdStructure::Flags(flags),
        AdStructure::CompleteServiceUuids16(&[HID_SERVICE_LE]),
        AdStructure::Unknown {
            ty: AD_APPEARANCE,
            data: &APPEARANCE_KEYBOARD,
        },
    ];
    let name = [AdStructure::CompleteLocalName(PRODUCT.as_bytes())];
    let config = [AdStructure::CompleteServiceUuids128(&[CONFIG_SERVICE])];
    let mut adv = [0; 31];
    let mut scan = [0; 31];
    let adv_len = AdStructure::encode_slice(&identity, &mut adv).ok()?;
    // The name goes next to the identity when it fits, so passive scanners
    // see it too, and into the scan response otherwise.
    let (adv_len, scan_len) = match AdStructure::encode_slice(&name, &mut adv[adv_len..]) {
        Ok(name_len) => (adv_len + name_len, 0),
        Err(_) => (
            adv_len,
            AdStructure::encode_slice(&name, &mut scan).unwrap_or(0),
        ),
    };
    // Active scanners, such as a Web Bluetooth chooser filtering on the
    // configuration service, find it in the scan response. Left out when a
    // longer name leaves no room.
    let scan_len =
        scan_len + AdStructure::encode_slice(&config, &mut scan[scan_len..]).unwrap_or(0);
    let params = AdvertisementParameters {
        interval_min: interval,
        interval_max: interval,
        ..Default::default()
    };
    set_adv_tx_power(stack, dbm).await;
    let advertiser = radio
        .advertise(
            &params,
            Advertisement::ConnectableScannableUndirected {
                adv_data: &adv[..adv_len],
                scan_data: &scan[..scan_len],
            },
        )
        .await
        .ok();
    advertiser?.accept().await.ok()
}

/// One high-duty directed advertisement to the bonded host at `peer`, its
/// identity address: the controller ends it after 1.28 s at most. With the
/// host's IRK in the resolving list (see [`crate::ble::prime_resolving_list`])
/// the controller aims it at a fresh private address of the host, which
/// takes a resolvable own address type; without an entry it uses the
/// identity address, and both use the keyboard's own static address.
async fn advertise_directed<'a>(
    stack: &BleStack<'_>,
    dbm: i8,
    radio: &mut Peripheral<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool>,
    peer: Address,
) -> Result<Conn<'a>, DirectedOutcome> {
    let params = AdvertisementParameters {
        own_addr_kind: Some(AddrKind::RESOLVABLE_PRIVATE_OR_RANDOM),
        ..Default::default()
    };
    set_adv_tx_power(stack, dbm).await;
    let advertiser = radio
        .advertise(
            &params,
            Advertisement::ConnectableNonscannableDirectedHighDuty { peer },
        )
        .await
        .map_err(|_| DirectedOutcome::Refused)?;
    advertiser
        .accept()
        .await
        .map_err(|_| DirectedOutcome::TimedOut)
}

type Gatt<'a, 'b> = GattConnection<'a, 'b, DefaultPacketPool>;

/// The key reports this link's host is subscribed to.
fn enabled(server: &HostServer<'_>, gatt: &Gatt<'_, '_>) -> ReportsEnabled {
    ReportsEnabled {
        keyboard: server.hid.keyboard.should_notify(gatt),
        overflow: server.hid.overflow.should_notify(gatt),
        consumer: server.hid.consumer.should_notify(gatt),
    }
}

/// Handles of the subscription descriptors, with their `SUB_*` bits.
fn subscription_handles(server: &HostServer<'_>) -> [(u8, Option<u16>); 7] {
    [
        (SUB_KEYBOARD, server.hid.keyboard.cccd_handle),
        (SUB_CONSUMER, server.hid.consumer.cccd_handle),
        (SUB_BATTERY, server.battery.level.cccd_handle),
        (SUB_CONFIG, server.config.tx.cccd_handle),
        (
            SUB_PERIPHERAL_BATTERY,
            server.peripheral_battery.level.cccd_handle,
        ),
        (SUB_RAW_HID, server.hid.raw_hid_in.cccd_handle),
        (SUB_OVERFLOW, server.hid.overflow.cccd_handle),
    ]
}

/// The `SUB_*` bits this link's host currently has enabled.
fn subscriptions(server: &HostServer<'_>, gatt: &Gatt<'_, '_>) -> u8 {
    let enabled = [
        (SUB_KEYBOARD, server.hid.keyboard.should_notify(gatt)),
        (SUB_CONSUMER, server.hid.consumer.should_notify(gatt)),
        (SUB_BATTERY, server.battery.level.should_notify(gatt)),
        (SUB_CONFIG, server.config.tx.should_notify(gatt)),
        (
            SUB_PERIPHERAL_BATTERY,
            server.peripheral_battery.level.should_notify(gatt),
        ),
        (SUB_RAW_HID, server.hid.raw_hid_in.should_notify(gatt)),
        (SUB_OVERFLOW, server.hid.overflow.should_notify(gatt)),
    ];
    enabled
        .into_iter()
        .filter(|(_, on)| *on)
        .fold(0, |mask, (bit, _)| mask | bit)
}

/// Makes this link's subscriptions exactly `mask`: what the bonded host
/// enabled earlier, and nothing it did not.
fn restore_subscriptions(server: &HostServer<'_>, gatt: &Gatt<'_, '_>, mask: u8) {
    let Some(mut table) = server.server.get_client_att_table(gatt.raw()) else {
        return;
    };
    for (bit, cccd) in subscription_handles(server) {
        if let Some(cccd) = cccd {
            // Client Characteristic Configuration, bit 0: notifications.
            let value = u16::from(mask & bit != 0);
            let _ = table.write(cccd, 0, &value.to_le_bytes());
        }
    }
    server
        .server
        .set_client_att_table(gatt.raw(), &table.view());
}

/// A [`Guard::check`] in progress. It can be saving a new bond, and a
/// bond in the stack that no profile owns would turn its host away until
/// a reboot, so nothing may drop the link meanwhile.
#[derive(Default)]
struct Checking {
    busy: Cell<bool>,
    done: Wake,
}

/// [`Guard::check`], unless the peer is `taken`: known by now to be the host
/// of another profile, which this link must not be trusted as. `window` is
/// the profile's pairing window, read right before a new bond is saved.
async fn check(
    guard: &mut Guard,
    stack: &BleStack<'_>,
    store: &SharedStore,
    conn: &Conn<'_>,
    taken: &impl Fn() -> bool,
    checking: &Checking,
    window: &Cell<Option<u16>>,
) -> Trust {
    if taken() {
        return Trust::Failed;
    }
    checking.busy.set(true);
    let trust = guard.check(stack, store, conn, || window.get()).await;
    checking.busy.set(false);
    checking.done.signal(());
    trust
}

/// Like [`check`], but gives a pairing that is still distributing keys a
/// bounded moment to finish.
async fn settle(
    guard: &mut Guard,
    stack: &BleStack<'_>,
    store: &SharedStore,
    conn: &Conn<'_>,
    taken: &impl Fn() -> bool,
    checking: &Checking,
    window: &Cell<Option<u16>>,
) -> Trust {
    for _ in 0..SETTLE_STEPS {
        let trust = check(guard, stack, store, conn, taken, checking, window).await;
        if trust != Trust::Pending || !conn.is_connected() {
            return trust;
        }
        Timer::after(SETTLE_STEP).await;
    }
    check(guard, stack, store, conn, taken, checking, window).await
}

// ---------------------------------------------------------------------------
// One profile and its link.
// ---------------------------------------------------------------------------

/// Why a link ended.
enum End {
    /// The link is gone; `usable` tells whether it ever carried reports.
    Dropped { usable: bool },
    /// It was dropped on purpose.
    Stopped,
}

/// Owns the bond of profile `index` and serves one link after the other to
/// its host. Never returns.
async fn slot_task<'a>(ctx: &Ctx<'a, '_, '_>, index: u8, mut guard: Guard, mut subscribed: u8) {
    let Ctx {
        stack,
        store,
        hosts,
        ..
    } = *ctx;
    let slot = &hosts.slots[usize::from(index)];
    loop {
        guard.set_window(slot.window.get());
        hosts.sync(index, &guard);
        slot.busy.set(false);
        hosts.adv_wake.signal(());
        let conn = loop {
            let woken = select4(
                slot.mend.wait(),
                slot.link.wait(),
                slot.cmd.wait(),
                slot.window_wake.wait(),
            );
            match woken.await {
                Either4::First(()) => guard.reassert(stack),
                Either4::Second(conn) => break Some(conn),
                Either4::Third(SlotCmd::Clear) => break None,
                // There is no link to drop.
                Either4::Third(SlotCmd::Disconnect) => {}
                Either4::Fourth(()) => {
                    guard.set_window(slot.window.get());
                    hosts.sync(index, &guard);
                    hosts.adv_wake.signal(());
                }
            }
        };
        let Some(conn) = conn else {
            // Nobody gets in while the bond is on its way out.
            slot.busy.set(true);
            hosts.adv_wake.signal(());
            guard.revoke(stack, store).await;
            subscribed = 0;
            continue;
        };
        let end = serve(ctx, index, &mut guard, &mut subscribed, conn).await;
        hosts.sync(index, &guard);
        if let End::Dropped { usable: false } = end {
            // A peer that keeps failing must not keep the radio busy. The
            // slot stays taken meanwhile, unless it is needed.
            slot.stop_wake.reset();
            let paused = select3(
                Timer::after(RETRY_BACKOFF),
                slot.cmd.wait(),
                slot.stop_wake.wait(),
            );
            if let Either3::Second(SlotCmd::Clear) = paused.await {
                guard.revoke(stack, store).await;
                subscribed = 0;
            }
        }
    }
}

/// Records whether the trusted host of `index` connected from `peer`, a
/// private address, for the next directed advertising attempt. The
/// store is only written when that changes.
async fn remember_privacy(ctx: &Ctx<'_, '_, '_>, index: u8, peer: Address) {
    let private =
        wren_core::reconnect::link_was_private(peer.kind.as_raw(), peer.addr.into_inner());
    let slot = &ctx.hosts.slots[usize::from(index)];
    if slot.private.get() != Some(private) {
        slot.private.set(Some(private));
        let _ = ctx
            .store
            .lock()
            .await
            .save_host_private(index, private)
            .await;
    }
}

/// Local controller override only. Do not renegotiate the host's parameters.
async fn force_listening(stack: &BleStack<'_>, conn: &Conn<'_>, enabled: bool) -> bool {
    use nrf_sdc::vendor::{NordicPeripheralLatencyModeSet, NordicPeripheralLatencyModeSetParams};
    conn.is_connected()
        && stack
            .command(NordicPeripheralLatencyModeSet::new(
                NordicPeripheralLatencyModeSetParams {
                    handle: conn.handle(),
                    // Nordic mode 1 disables latency; mode 0 restores it.
                    mode: u8::from(enabled),
                },
            ))
            .await
            .is_ok()
}

/// Serves one host until its link goes away or is dropped on command.
/// `subscribed` holds the `SUB_*` bits the bonded host has enabled; it is
/// authoritative while powered, the copy in flash carries it over a reset.
async fn serve<'a>(
    ctx: &Ctx<'a, '_, '_>,
    index: u8,
    guard: &mut Guard,
    subscribed: &mut u8,
    conn: Conn<'a>,
) -> End {
    let Ctx {
        stack,
        store,
        server,
        hosts,
    } = *ctx;
    let slot = &hosts.slots[usize::from(index)];
    if !guard.begin(&conn) {
        close(&conn).await;
        return End::Dropped { usable: false };
    }
    // Only the active profile takes in a new host.
    let pairing = guard.open();
    // A pairing from a window that has closed since is not wanted.
    let admission = guard.admission();
    let handle = conn.handle().raw();
    let Ok(gatt) = conn.with_attribute_server(&server.server) else {
        return End::Dropped { usable: false };
    };
    let window = wren_core::reconnect::listen_window_ms(
        !pairing,
        slot.active.get(),
        cfg!(feature = "fast-reconnect"),
    );
    let restore_at = if let Some(ms) = window {
        let listening = force_listening(stack, gatt.raw(), true).await;
        if gatt.raw().is_bonded_peer()
            && matches!(gatt.raw().security_level(), Ok(SecurityLevel::NoEncryption))
        {
            // A busy security manager leaves the host-initiated path intact.
            let _ = gatt.raw().request_security();
        }
        listening.then(|| Instant::now() + Duration::from_millis(ms))
    } else {
        None
    };
    link_diag(stack, &gatt, index).await;
    // Everything from the Battery Service on is for the bonded host only.
    let protected = server.battery.handle_range().start;
    let rx = &server.config.rx;
    let tx = &server.config.tx;
    let raw_hid_out = &server.hid.raw_hid_out;
    let raw_hid_in = &server.hid.raw_hid_in;
    let limit = if pairing {
        PAIRING_TIMEOUT
    } else {
        UNTRUSTED_TIMEOUT
    };
    let up = &slot.up;
    let went_up = Wake::new();
    // The host changed what it is subscribed to.
    let resync = Wake::new();
    // The link layer finished an update of the link parameters or the PHY,
    // whoever asked for it.
    let params_updated = Wake::new();
    let phy_updated = Wake::new();
    // A reset into the bootloader was granted and must not be lost.
    let reboot = Cell::new(false);
    let id = hosts.next_link();
    hosts.rpc.live[usize::from(index)].set(id);
    // Pairing can reveal the peer to be a host that another profile is
    // bonded to. That bond stands; this pairing does not.
    let taken = || pairing && !up.get() && claimed(hosts, index, &gatt.raw().peer_identity());
    let checking = Checking::default();

    let events = async {
        let started = Instant::now();
        let mut rechecks = RECHECK_AFTER.iter().copied().chain([limit]);
        let mut recheck = rechecks.next();
        // One per channel, so that chunks on one never mix with the other's.
        let mut config_frames = FrameReassembler::<MAX_RPC_PAYLOAD>::new();
        let mut raw_hid_frames = FrameReassembler::<MAX_RPC_PAYLOAD>::new();
        loop {
            let wake = async {
                match recheck {
                    Some(after) if !up.get() => Timer::at(started + after).await,
                    _ => pending().await,
                }
            };
            let event = match select(gatt.next(), wake).await {
                Either::First(GattConnectionEvent::Disconnected { .. }) => break,
                Either::First(event) => Some(event),
                Either::Second(()) => {
                    recheck = rechecks.next();
                    None
                }
            };
            let mut trust = check(
                guard,
                stack,
                store,
                gatt.raw(),
                &taken,
                &checking,
                &slot.window,
            )
            .await;
            let gated = match &event {
                Some(GattConnectionEvent::Gatt {
                    event: GattEvent::Read(read),
                }) => read.handle() >= protected,
                Some(GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                }) => write.handle() >= protected,
                _ => false,
            };
            if gated && trust == Trust::Pending {
                // The stack only passes these on once the link is
                // encrypted, so pairing is about to complete.
                trust = settle(
                    guard,
                    stack,
                    store,
                    gatt.raw(),
                    &taken,
                    &checking,
                    &slot.window,
                )
                .await;
            }
            if trust == Trust::Failed {
                break;
            }
            if event.is_some() {
                // The stack answers an MTU exchange on its own, without an
                // event; the next event of any kind picks the new value up.
                let mtu = gatt.raw().att_mtu();
                diag::host(index, |h| h.att_mtu = mtu);
            }
            let trusted = trust == Trust::Trusted;
            if trusted && !up.get() {
                let fresh = guard.fresh();
                if fresh {
                    // A host that just paired starts without any, and its
                    // pairing window is done.
                    *subscribed = 0;
                    slot.private.set(None);
                    slot.window.set(None);
                }
                restore_subscriptions(server, &gatt, *subscribed);
                // A profile that just got its host is no longer open.
                hosts.sync(index, guard);
                hosts.adv_wake.signal(());
                // The coordinator sends its current report once it sees
                // the link; anything older is stale.
                slot.hid.clear();
                slot.release_pending.set(false);
                up.set(true);
                diag::host_trusted();
                if fresh {
                    bus::EVENTS.send(Event::Paired(index)).await;
                }
                bus::EVENTS.send(Event::Host(index, true)).await;
                went_up.signal(());
                remember_privacy(ctx, index, gatt.raw().peer_address()).await;
            }
            match event {
                Some(GattConnectionEvent::RequestConnectionParams(request)) => {
                    let _ = request.accept(None, stack).await;
                }
                Some(GattConnectionEvent::ConnectionParamsUpdated { .. }) => {
                    params_diag(index, gatt.raw().params());
                    params_updated.signal(())
                }
                Some(GattConnectionEvent::PhyUpdated { tx_phy, rx_phy }) => {
                    diag::host(index, |h| {
                        h.tx_phy = diag::phy(tx_phy);
                        h.rx_phy = diag::phy(rx_phy);
                    });
                    phy_updated.signal(())
                }
                Some(GattConnectionEvent::Gatt { event }) if gated && !trusted => {
                    if let Ok(reply) = event.reject(AttErrorCode::INSUFFICIENT_AUTHENTICATION) {
                        reply.send().await;
                    }
                }
                Some(GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                }) if write.handle() == rx.handle || write.handle() == raw_hid_out.handle => {
                    let (channel, frames) = if write.handle() == rx.handle {
                        (RpcChannel::ConfigGatt, &mut config_frames)
                    } else {
                        (RpcChannel::RawHid, &mut raw_hid_frames)
                    };
                    // Malformed and out-of-order chunks are dropped; the
                    // host starts over with a first chunk. A Raw HID report
                    // is at most 64 bytes; its padding is ignored. A link
                    // whose MTU cannot carry a whole Raw HID response gets
                    // none, so its requests are dropped before they run:
                    // a host that retries after the timeout must not apply
                    // a change twice.
                    let raw_hid_fits = gatt.raw().att_mtu() >= RAW_HID_MIN_ATT_MTU;
                    let request = write.with_data(|offset, data| {
                        if offset != 0
                            || (channel == RpcChannel::RawHid
                                && (data.len() > USB_RAW_HID_REPORT_SIZE || !raw_hid_fits))
                        {
                            return None;
                        }
                        let (msg_id, payload) = frames.push(data).ok()??;
                        Some((msg_id, Bytes::from_slice(payload).ok()?))
                    });
                    // Not stored: the table is shared by every link.
                    if let Ok(reply) = write.accept_unprocessed() {
                        reply.send().await;
                    }
                    if let Some((msg_id, payload)) = request {
                        // A host that does not wait for responses loses
                        // the requests the queue cannot hold.
                        let _ = hosts.rpc.requests.try_send(Request {
                            slot: index,
                            link: id,
                            channel,
                            msg_id,
                            payload,
                        });
                    }
                }
                Some(GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                }) if write.handle() == server.hid.protocol_mode.handle
                    || write.handle() == server.hid.control_point.handle =>
                {
                    // Only the report protocol exists, and suspend needs
                    // nothing: the link already idles on its own.
                    if let Ok(reply) = write.accept_unprocessed() {
                        reply.send().await;
                    }
                }
                Some(GattConnectionEvent::Gatt { event }) => {
                    if let Ok(reply) = event.accept() {
                        reply.send().await;
                    }
                    let now = subscriptions(server, &gatt);
                    if trusted && now != *subscribed {
                        let batteries = (now ^ *subscribed) & SUB_BATTERIES != 0;
                        *subscribed = now;
                        // If this fails, the host has to subscribe again
                        // after the next reset.
                        let _ = store.lock().await.save_host_cccd(index, now).await;
                        resync.signal(());
                        if batteries {
                            // A host that subscribes right after connecting
                            // gets the levels now, not at the next sample.
                            slot.battery_wake.signal(());
                        }
                    }
                }
                _ => {}
            }
            if recheck.is_none() && !up.get() {
                // The last deadline passed without the link becoming usable.
                break;
            }
        }
    };

    let reports = async {
        let keyboard = &server.hid.keyboard;
        let consumer = &server.hid.consumer;
        let overflow = &server.hid.overflow;
        // What the host is meant to see, and what it was last told. A host
        // starts every link with nothing pressed. A report the host is not
        // subscribed to is never told, and goes out once it subscribes.
        let mut wanted = HidReport::EMPTY;
        let mut told = HidReport::EMPTY;
        // The packet pool stayed full through every retry, so the host has
        // not seen `wanted` yet.
        let mut unsent = false;
        let mut hold = NOTIFY_HOLD_MIN;
        loop {
            // New reports are taken only while no release is owed: they
            // belong to the session that follows it. A switch away and back
            // during the wait signals `reports_wake` before its first report
            // can be queued, and `reports_wake` is polled first, so that
            // report stays queued until the release is out.
            let session = slot.active.get() && !slot.release_pending.get();
            let report = async {
                if session {
                    slot.hid.receive().await
                } else {
                    pending().await
                }
            };
            if unsent {
                // Offer the state again after a growing pause, or a newer
                // one. Never parks: a background slot owes its host an
                // all-keys-up report until the pool takes it.
                match select4(
                    slot.reports_wake.wait(),
                    resync.wait(),
                    report,
                    Timer::after(hold),
                )
                .await
                {
                    Either4::Third(report) => wanted = report,
                    Either4::Fourth(()) => hold = (hold * 2).min(NOTIFY_HOLD_MAX),
                    _ => {}
                }
            } else if session {
                // A host that subscribes late still gets the current state.
                let woken = select3(slot.reports_wake.wait(), resync.wait(), report);
                if let Either3::Third(report) = woken.await {
                    wanted = report;
                }
            }
            // In the background, or switched away and back while a notify
            // was in flight: all keys up first, without discarding newer
            // queued reports of an active slot.
            let releasing = !slot.active.get() || slot.release_pending.get();
            if releasing {
                if !slot.active.get() {
                    slot.hid.clear();
                }
                wanted = HidReport::EMPTY;
            }
            unsent = false;
            let mut gone = false;
            while let Some((kind, next)) = wanted.next_report(&told, enabled(server, &gatt)) {
                // Never stored in the table, which the other links can read.
                // A notify to a host that unsubscribed while it waited for
                // the pool returns `Ok` without sending: not told.
                let sent = match kind {
                    ReportKind::Keyboard => {
                        let bytes = next.keyboard_bytes();
                        notify_report(|| keyboard.notify(&gatt, &bytes, false))
                            .await
                            .map(|()| keyboard.should_notify(&gatt))
                    }
                    ReportKind::Overflow => {
                        let bytes = next.overflow_bytes();
                        notify_report(|| overflow.notify(&gatt, &bytes, false))
                            .await
                            .map(|()| overflow.should_notify(&gatt))
                    }
                    ReportKind::Consumer => {
                        let bytes = next.consumer_bytes();
                        notify_report(|| consumer.notify(&gatt, &bytes, false))
                            .await
                            .map(|()| consumer.should_notify(&gatt))
                    }
                };
                match sent {
                    Ok(true) => told = next,
                    Ok(false) => {}
                    // Later reports wait, so the host never sees them out of
                    // order.
                    Err(trouble_host::Error::OutOfMemory) => {
                        unsent = true;
                        break;
                    }
                    Err(_) => {
                        gone = true;
                        break;
                    }
                }
            }
            if gone {
                break;
            }
            if unsent {
                continue;
            }
            hold = NOTIFY_HOLD_MIN;
            if releasing {
                // The host has been told all keys are up (or is not
                // subscribed, and gets the current state when it does).
                slot.release_pending.set(false);
            }
            if !slot.active.get() {
                select(resync.wait(), slot.reports_wake.wait()).await;
            }
        }
    };

    let battery = async {
        let central = &server.battery.level;
        let peripheral = &server.peripheral_battery.level;
        // What this link's host was last notified of, per half. A host that
        // has not subscribed yet is told once it does.
        let mut central_told = None;
        let mut peripheral_told = None;
        loop {
            // A background host waits for the keyboard to idle (or for its
            // profile to be selected): its levels can be a few seconds late,
            // the active host's reports cannot.
            while !slot.active.get() && hosts.typing.get() {
                slot.battery_wake.wait().await;
            }
            // The table already holds both levels, for every link.
            let now = hosts.battery.get();
            if let Some(percent) = now
                && now != central_told
                && central.should_notify(&gatt)
            {
                if central.notify(&gatt, &percent, false).await.is_err() {
                    break;
                }
                central_told = now;
            }
            let now = hosts.peripheral_battery.get();
            if let Some(percent) = now
                && now != peripheral_told
                && peripheral.should_notify(&gatt)
            {
                if peripheral.notify(&gatt, &percent, false).await.is_err() {
                    break;
                }
                peripheral_told = now;
            }
            slot.battery_wake.wait().await;
        }
    };

    // Never returns, so that it never ends the session.
    let tune = async {
        Timer::after(TUNE_DELAY).await;
        // One link layer procedure at a time: the controller turns down a
        // second one while the first is in flight, and the stack does not
        // pass a failed update on, so the outcome is read off the link.
        request_host_params(stack, &gatt, &params_updated, index).await;
        let mut ladder_done = Instant::now();
        let had_fast = interval_ok(gatt.raw().params());
        // A request the host may turn down; retry once if the controller is
        // still finishing an earlier procedure after a timed-out update.
        for attempt in 0..2 {
            phy_updated.reset();
            if gatt.raw().set_phy(stack, PhyKind::Le2M).await.is_ok() {
                select(phy_updated.wait(), Timer::after(TUNE_WAIT)).await;
                break;
            }
            if attempt == 0 {
                Timer::after(TUNE_DELAY).await;
            }
        }
        // Some hosts slow a link down again on their own a while after it
        // connected. One that granted a short interval is asked to keep
        // it, a bounded number of times; one that refused is left alone.
        if had_fast {
            let mut reclaims = HOST_RECLAIM_ATTEMPTS;
            // A slowdown may have come in while the PHY was being updated.
            let mut check_now = !interval_ok(gatt.raw().params());
            let mut pause = TUNE_DELAY;
            while reclaims > 0 {
                if !check_now {
                    params_updated.wait().await;
                }
                check_now = false;
                if interval_ok(gatt.raw().params()) {
                    continue;
                }
                diag::host(index, |h| h.tune_state = ParamTuneState::HostSlowOverride);
                reclaims -= 1;
                // Gives the host a moment, in case it is about to change its
                // mind on its own, and longer each time it insists.
                Timer::at((Instant::now() + pause).max(ladder_done + HOST_RECLAIM_COOLDOWN)).await;
                pause *= 2;
                if interval_ok(gatt.raw().params()) {
                    let state = tune_state(gatt.raw().params());
                    diag::host(index, |h| h.tune_state = state);
                    continue;
                }
                request_host_params(stack, &gatt, &params_updated, index).await;
                ladder_done = Instant::now();
            }
        }
        pending::<()>().await;
    };

    // Runs only on a trusted link.
    let session = async {
        went_up.wait().await;
        select3(reports, battery, tune).await;
    };

    let responses = async {
        loop {
            let response = hosts.rpc.responses[usize::from(index)].receive().await;
            if response.reply.bootloader {
                // Remembered outside this future, which may be dropped
                // while the response is on its way out.
                reboot.set(true);
            }
            if response.link != id {
                continue;
            }
            let since = tx_completed();
            let mut sent = 0;
            if response.channel == RpcChannel::RawHid {
                // A report cut short by a small MTU would be garbage to the
                // host, so nothing is sent then; the host times out.
                if raw_hid_in.should_notify(&gatt) && gatt.raw().att_mtu() >= RAW_HID_MIN_ATT_MTU {
                    let mut error = [0; ERROR_RESPONSE_LEN];
                    let reports = framing::hid_reports(response.msg_id, &response.reply.payload)
                        .or_else(|_| {
                            let payload = wren_core::encode_response_or_error(
                                &RpcResponse::Error(RpcError::CodecError),
                                &mut error,
                            );
                            framing::hid_reports(response.msg_id, payload)
                        });
                    for report in reports.into_iter().flatten() {
                        // Never stored, like the other input reports. A
                        // momentarily full packet pool is waited out, so the
                        // response is not cut short.
                        if notify_retrying(|| raw_hid_in.notify(&gatt, &report, false))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        sent += 1;
                    }
                }
            } else if tx.should_notify(&gatt) {
                let size = framing::ble_chunk_size(usize::from(gatt.raw().att_mtu()));
                let mut error = [0; ERROR_RESPONSE_LEN];
                // A response too long for this link's MTU is replaced by an
                // error, which fits any MTU, so the host is not left waiting.
                let chunks = framing::chunks(response.msg_id, &response.reply.payload, size)
                    .or_else(|_| {
                        let payload = wren_core::encode_response_or_error(
                            &RpcResponse::Error(RpcError::CodecError),
                            &mut error,
                        );
                        framing::chunks(response.msg_id, payload, size)
                    });
                for chunk in chunks.into_iter().flatten() {
                    let mut buf = [0; BLE_MAX_CHUNK_SIZE];
                    let Ok(len) = chunk.write_to(&mut buf) else {
                        break;
                    };
                    if notify_retrying(|| tx.notify_raw(&gatt, &buf[..len], false))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    sent += 1;
                }
            }
            if reboot.get() {
                // Only after every chunk of the response has left the radio.
                tx_flushed(since, sent, BOOTLOADER_FLUSH).await;
                Timer::after(BOOTLOADER_GRACE).await;
                enter_bootloader();
            }
        }
    };

    let tx_power = async {
        loop {
            let dbm = hosts.tx_dbm.get();
            set_tx_power(stack, handle, dbm).await;
            while hosts.tx_dbm.get() == dbm {
                slot.power_wake.wait().await;
            }
        }
    };

    // A command taken from `slot.cmd`, kept here so that it is carried out
    // however the link ends.
    let cmd = Cell::new(None);
    // Ends the link for a command, or for a pairing whose profile was
    // deselected or whose window closed. Either waits for a check in
    // progress.
    let stop = async {
        loop {
            if !checking.busy.get()
                && (cmd.get().is_some()
                    || pairing
                        && !up.get()
                        && (!slot.active.get() || !admission.wanted(slot.window.get())))
            {
                break;
            }
            let woken = select3(slot.cmd.wait(), slot.stop_wake.wait(), checking.done.wait());
            if let Either3::First(next) = woken.await
                && cmd.get() != Some(SlotCmd::Clear)
            {
                cmd.set(Some(next));
            }
        }
    };

    // Neither a slow handshake nor incoming reports may extend the window.
    // Disconnect clears the override. If restoring it fails twice, end the
    // session via the usual close path rather than drain the battery.
    let restore = async {
        if let Some(deadline) = restore_at {
            Timer::at(deadline).await;
            if !force_listening(stack, gatt.raw(), false).await
                && !force_listening(stack, gatt.raw(), false).await
            {
                return;
            }
        }
        pending::<()>().await;
    };
    let ended = select4(
        events,
        select(session, responses),
        select(restore, tx_power),
        stop,
    )
    .await;
    hosts.rpc.retire(usize::from(index));
    if reboot.get() {
        enter_bootloader();
    }
    let usable = up.replace(false);
    slot.hid.clear();
    close(gatt.raw()).await;
    if pairing && !usable {
        // The link ended before a bond it made was saved.
        guard.discard(stack, gatt.raw());
    }
    diag::host_down(index);
    if usable {
        bus::EVENTS.send(Event::Host(index, false)).await;
    }
    if cmd.get() == Some(SlotCmd::Clear) {
        // While the link still holds its subscriptions, so that the stack
        // forgets them along with the bond.
        guard.revoke(stack, store).await;
        *subscribed = 0;
    }
    // A pairing that ended because its window closed is no fault of the
    // peer: the bonded host may come back at once.
    let abandoned = pairing && !usable && !admission.wanted(slot.window.get());
    match ended {
        Either4::Fourth(()) => End::Stopped,
        _ if cmd.get().is_some() || abandoned => End::Stopped,
        _ => End::Dropped { usable },
    }
}

/// `peer` is the host another profile than `index` is bonded to. That
/// profile is told to put its bond back in the stack, where a pairing with
/// `peer` has just replaced it.
fn claimed(hosts: &Hosts<'_>, index: u8, peer: &Identity) -> bool {
    let mut claimed = false;
    for (other, slot) in hosts.slots.iter().enumerate() {
        if other != usize::from(index) && slot.bonded_to(peer) {
            slot.mend.signal(());
            claimed = true;
        }
    }
    claimed
}
