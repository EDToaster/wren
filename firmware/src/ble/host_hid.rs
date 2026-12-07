//! BLE host link: a HID over GATT keyboard, the battery level and the Wren
//! configuration service, served to the host of the active profile.
//!
//! # Trust
//!
//! Reports, battery level and configuration are only exchanged over a link
//! that was encrypted with the bond stored for the active profile; see
//! [`Guard`]. Only that one bond is known to the stack. A profile without a
//! bond is *open*: it advertises as discoverable and persists the first host
//! that pairs. A profile with a bond accepts that host only, so pairing a
//! different host needs the profile to be cleared first.
//!
//! Every profile uses the same device address. A host bonded to another
//! profile can therefore still connect; it is dropped at once.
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
//! is a stack event, a bus update or a one-shot deadline on a link that is
//! connected but not yet usable.

use core::cell::Cell;
use core::future::pending;

use embassy_futures::join::join;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heapless::Vec;
use trouble_host::prelude::*;
use wren_core::{AdvMode, HidReport};
use wren_protocol::framing::{self, BLE_MAX_CHUNK_SIZE, FrameReassembler};
use wren_protocol::{MAX_RPC_PAYLOAD, RpcError, RpcResponse, USB_PID, USB_VID, uuid};

use super::split::{
    Conn, Guard, RETRY_BACKOFF, StateRx, Trust, UNTRUSTED_TIMEOUT, close, tx_completed, tx_flushed,
};
use crate::ble::{BleStack, set_tx_power};
use crate::board::corne::enter_bootloader;
use crate::bus::{self, Bytes, Event, RpcReply, Transport};
use crate::storage::SharedStore;
use crate::usb::{CONSUMER_REPORT_ID, HID_REPORT_MAP, KEYBOARD_REPORT_ID, MANUFACTURER, PRODUCT};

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

/// Highest valid Battery Level. [`bus::BATTERY`] holds 255 while the level is
/// unknown, which the Battery Service cannot express.
const BATTERY_FULL: u8 = 100;

/// A host pairing for the first time may have to confirm a dialog.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(30);
/// One-shot trust checks on a link that is not usable yet. The stack can
/// drop link events, so the events alone are not relied on.
const RECHECK_AFTER: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// Bounded wait for key distribution to finish when a host sends a request
/// in the middle of pairing: `SETTLE_STEPS` one-shot waits of `SETTLE_STEP`.
const SETTLE_STEP: Duration = Duration::from_millis(25);
const SETTLE_STEPS: u8 = 40;
/// Pause after dropping a host that belongs to another profile.
const WRONG_HOST_BACKOFF: Duration = Duration::from_millis(500);
/// Lets service discovery finish before the link is slowed down.
const TUNE_DELAY: Duration = Duration::from_secs(1);
/// How long the last response may take to leave the radio before a reset
/// into the bootloader, and a margin for the host to act on it.
/// Room for an encoded `RpcResponse::Error`, small enough for one chunk at
/// the default MTU.
const ERROR_RESPONSE_LEN: usize = 8;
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

    #[gatt_service(uuid = "180f")]
    pub(super) struct Battery {
        #[characteristic(uuid = "2a19", read, notify, value = BATTERY_FULL, permissions(encrypted))]
        pub(super) level: u8,
    }

    /// Report ID 1 is the keyboard (8-byte input, 1-byte LED output), report
    /// ID 2 the 2-byte consumer input, as described by `HID_REPORT_MAP`.
    #[gatt_service(uuid = "1812")]
    pub(super) struct Hid {
        #[characteristic(uuid = "2a4a", read, value = HID_INFORMATION, permissions(encrypted))]
        information: [u8; 4],
        #[characteristic(uuid = "2a4b", read, value = HID_REPORT_MAP, permissions(encrypted))]
        report_map: &'static [u8],
        #[characteristic(uuid = "2a4c", write_without_response, permissions(encrypted))]
        pub(super) control_point: u8,
        #[characteristic(uuid = "2a4e", read, write_without_response, value = REPORT_PROTOCOL, permissions(encrypted))]
        pub(super) protocol_mode: u8,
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
    }

    #[gatt_service(uuid = CONFIG_SERVICE)]
    pub(super) struct Config {
        #[characteristic(uuid = CONFIG_RX, write, write_without_response, permissions(encrypted))]
        pub(super) rx: Vec<u8, BLE_MAX_CHUNK_SIZE>,
        #[characteristic(uuid = CONFIG_TX, notify, permissions(encrypted))]
        pub(super) tx: Vec<u8, BLE_MAX_CHUNK_SIZE>,
    }

    /// The attribute permissions make the stack demand encryption; [`Guard`]
    /// decides on top of that whether the peer is the bonded host.
    #[gatt_server(connections_max = 1)]
    pub(super) struct HostServer {
        pub(super) device: DeviceInformation,
        pub(super) battery: Battery,
        pub(super) hid: Hid,
        pub(super) config: Config,
    }
}
use server::HostServer;

// ---------------------------------------------------------------------------
// Configuration RPC plumbing.
// ---------------------------------------------------------------------------

struct Request {
    link: u32,
    msg_id: u8,
    payload: Bytes,
}

struct Response {
    link: u32,
    msg_id: u8,
    reply: RpcReply,
}

/// Carries configuration requests from a link to the coordinator and the
/// replies back. It outlives the links, so a reset into the bootloader that
/// the coordinator granted still happens if the host hangs up first.
struct Rpc {
    requests: Channel<NoopRawMutex, Request, 2>,
    responses: Channel<NoopRawMutex, Response, 2>,
    /// Link that may receive responses; 0 while there is none.
    live: Cell<u32>,
}

impl Rpc {
    const fn new() -> Self {
        Self {
            requests: Channel::new(),
            responses: Channel::new(),
            live: Cell::new(0),
        }
    }

    /// Executes requests one at a time. Never returns.
    async fn work(&self) {
        loop {
            let request = self.requests.receive().await;
            let reply = bus::rpc(Transport::Ble, &request.payload).await;
            let response = Response {
                link: request.link,
                msg_id: request.msg_id,
                reply,
            };
            let undelivered = if self.live.get() == response.link {
                // Never blocks: a host that outruns its own responses loses
                // the surplus.
                self.responses.try_send(response).err().map(|e| match e {
                    embassy_sync::channel::TrySendError::Full(response) => response,
                })
            } else {
                Some(response)
            };
            if undelivered.is_some_and(|response| response.reply.bootloader) {
                enter_bootloader();
            }
        }
    }

    /// Stops delivery to the link that just ended and discards its backlog.
    fn retire(&self) {
        self.live.set(0);
        while self.requests.try_receive().is_ok() {}
        while let Ok(response) = self.responses.try_receive() {
            if response.reply.bootloader {
                enter_bootloader();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Advertising and profiles.
// ---------------------------------------------------------------------------

/// Bus inputs of the host link. Each receiver is taken once.
struct Inputs {
    adv: StateRx<AdvMode>,
    profile: StateRx<(u8, u32)>,
    tx_power: StateRx<i8>,
    battery: StateRx<u8>,
}

/// The active profile's host.
struct Host<'a> {
    /// Profile slot, which is also its bond slot.
    slot: u8,
    guard: &'a mut Guard,
    /// `SUB_*` bits the host has enabled. Authoritative while powered; the
    /// copy in flash carries it over a reset.
    subscriptions: u8,
}

/// Why a link ended.
enum End {
    /// The link is gone; `usable` tells whether it ever carried reports.
    Dropped { usable: bool },
    /// The peer cannot be the host of this profile.
    WrongHost,
    /// The active profile, or its bond, changed.
    Profile((u8, u32)),
}

/// Runs the BLE host link of the central half. Never returns unless the GATT
/// table cannot be built.
pub async fn run(stack: &BleStack<'_>, store: &SharedStore) {
    let Ok(server) = HostServer::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: PRODUCT,
        appearance: &appearance::human_interface_device::KEYBOARD,
    })) else {
        return;
    };
    let (Some(adv), Some(profile), Some(tx_power), Some(battery)) = (
        bus::ADV.receiver(),
        bus::PROFILE.receiver(),
        bus::HOST_TX.receiver(),
        bus::BATTERY.receiver(),
    ) else {
        return;
    };
    let mut inputs = Inputs {
        adv,
        profile,
        tx_power,
        battery,
    };
    let rpc = Rpc::new();
    join(rpc.work(), serve(stack, store, &server, &mut inputs, &rpc)).await;
}

/// Serves one profile after the other.
async fn serve(
    stack: &BleStack<'_>,
    store: &SharedStore,
    server: &HostServer<'_>,
    inputs: &mut Inputs,
    rpc: &Rpc,
) {
    let mut radio = stack.peripheral();
    let mut links = 0u32;
    let mut profile = inputs.profile.get().await;
    loop {
        // Only the active profile's bond is known to the stack.
        let mut guard = Guard::load(stack, store, profile.0).await;
        // What the bonded host subscribed to. Unreadable means nothing.
        let stored = store.lock().await.try_load_host_cccd(profile.0).await;
        let mut host = Host {
            slot: profile.0,
            guard: &mut guard,
            subscriptions: stored.ok().flatten().unwrap_or(0),
        };
        profile = loop {
            let mode = inputs.adv.get().await;
            let Some(interval) = advertising_interval(mode, host.guard) else {
                match select(inputs.adv.changed(), inputs.profile.changed()).await {
                    Either::First(_) => continue,
                    Either::Second(next) => break next,
                }
            };
            let advertised = select3(
                advertise(&mut radio, interval, host.guard.open()),
                inputs.adv.changed(),
                inputs.profile.changed(),
            )
            .await;
            let backoff = match advertised {
                Either3::First(Some(conn)) => {
                    links = links.wrapping_add(1).max(1);
                    let end = link(stack, store, server, &mut host, inputs, rpc, links, conn);
                    match end.await {
                        End::Profile(next) => break next,
                        End::Dropped { usable: true } => continue,
                        End::Dropped { usable: false } => RETRY_BACKOFF,
                        End::WrongHost => WRONG_HOST_BACKOFF,
                    }
                }
                // The controller refused to advertise.
                Either3::First(None) => RETRY_BACKOFF,
                Either3::Second(_) => continue,
                Either3::Third(next) => break next,
            };
            // A peer that keeps failing must not keep the radio busy.
            let paused = select3(
                Timer::after(backoff),
                inputs.adv.changed(),
                inputs.profile.changed(),
            );
            if let Either3::Third(next) = paused.await {
                break next;
            }
        };
        guard.unload(stack);
    }
}

fn advertising_interval(mode: AdvMode, guard: &Guard) -> Option<Duration> {
    if guard.locked() {
        return None;
    }
    mode.interval_ms()
        .map(|ms| Duration::from_millis(u64::from(ms)))
}

/// Advertises until a host connects. `None` if the controller refused.
async fn advertise<'a>(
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
    let params = AdvertisementParameters {
        interval_min: interval,
        interval_max: interval,
        ..Default::default()
    };
    let advertiser = radio
        .advertise(
            &params,
            Advertisement::ConnectableScannableUndirected {
                adv_data: &adv[..adv_len],
                scan_data: &scan[..scan_len],
            },
        )
        .await
        .ok()?;
    advertiser.accept().await.ok()
}

// ---------------------------------------------------------------------------
// One host link.
// ---------------------------------------------------------------------------

/// Link parameters asked of the host once it is trusted: a short interval
/// for latency, and enough peripheral latency to idle cheaply.
fn preferred_params() -> RequestedConnParams {
    RequestedConnParams {
        min_connection_interval: Duration::from_micros(7_500),
        // Leaves hosts that do not go below 15 ms something to accept.
        max_connection_interval: Duration::from_millis(15),
        max_latency: 30,
        min_event_length: Duration::from_micros(0),
        max_event_length: Duration::from_micros(0),
        supervision_timeout: Duration::from_secs(4),
    }
}

type Gatt<'a, 'b> = GattConnection<'a, 'b, DefaultPacketPool>;

/// Handles of the subscription descriptors, with their `SUB_*` bits.
fn subscription_handles(server: &HostServer<'_>) -> [(u8, Option<u16>); 4] {
    [
        (SUB_KEYBOARD, server.hid.keyboard.cccd_handle),
        (SUB_CONSUMER, server.hid.consumer.cccd_handle),
        (SUB_BATTERY, server.battery.level.cccd_handle),
        (SUB_CONFIG, server.config.tx.cccd_handle),
    ]
}

/// The `SUB_*` bits this link's host currently has enabled.
fn subscriptions(server: &HostServer<'_>, gatt: &Gatt<'_, '_>) -> u8 {
    let enabled = [
        (SUB_KEYBOARD, server.hid.keyboard.should_notify(gatt)),
        (SUB_CONSUMER, server.hid.consumer.should_notify(gatt)),
        (SUB_BATTERY, server.battery.level.should_notify(gatt)),
        (SUB_CONFIG, server.config.tx.should_notify(gatt)),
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

/// Like [`Guard::check`], but gives a pairing that is still distributing
/// keys a bounded moment to finish.
async fn settle(
    guard: &mut Guard,
    stack: &BleStack<'_>,
    store: &SharedStore,
    conn: &Conn<'_>,
) -> Trust {
    for _ in 0..SETTLE_STEPS {
        let trust = guard.check(stack, store, conn).await;
        if trust != Trust::Pending || !conn.is_connected() {
            return trust;
        }
        Timer::after(SETTLE_STEP).await;
    }
    guard.check(stack, store, conn).await
}

/// Serves one host until the link or the profile goes away.
#[allow(clippy::too_many_arguments)]
async fn link(
    stack: &BleStack<'_>,
    store: &SharedStore,
    server: &HostServer<'_>,
    host: &mut Host<'_>,
    inputs: &mut Inputs,
    rpc: &Rpc,
    id: u32,
    conn: Conn<'_>,
) -> End {
    let Host {
        slot,
        guard,
        subscriptions: subscribed,
    } = host;
    if !guard.begin(&conn) {
        close(&conn).await;
        return End::WrongHost;
    }
    let handle = conn.handle().raw();
    let Ok(gatt) = conn.with_attribute_server(&server.server) else {
        return End::Dropped { usable: false };
    };
    // Everything from the Battery Service on is for the bonded host only.
    let protected = server.battery.handle_range().start;
    let rx = &server.config.rx;
    let tx = &server.config.tx;
    let limit = if guard.open() {
        PAIRING_TIMEOUT
    } else {
        UNTRUSTED_TIMEOUT
    };
    if let Some(level) = inputs.battery.try_get()
        && level <= BATTERY_FULL
    {
        let _ = server.battery.level.set(&server.server, &level);
    }
    let Inputs {
        profile: profile_rx,
        tx_power: tx_rx,
        battery: battery_rx,
        ..
    } = inputs;

    let up = Cell::new(false);
    let went_up = Signal::<NoopRawMutex, ()>::new();
    // The host changed what it is subscribed to.
    let resync = Signal::<NoopRawMutex, ()>::new();
    // A reset into the bootloader was granted and must not be lost.
    let reboot = Cell::new(false);
    rpc.live.set(id);

    let events = async {
        let started = Instant::now();
        let mut rechecks = RECHECK_AFTER.iter().copied().chain([limit]);
        let mut recheck = rechecks.next();
        let mut frames = FrameReassembler::<MAX_RPC_PAYLOAD>::new();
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
            let mut trust = guard.check(stack, store, gatt.raw()).await;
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
                trust = settle(guard, stack, store, gatt.raw()).await;
            }
            if trust == Trust::Failed {
                break;
            }
            let trusted = trust == Trust::Trusted;
            if trusted && !up.get() {
                if guard.fresh() {
                    // A host that just paired starts without any.
                    *subscribed = 0;
                }
                restore_subscriptions(server, &gatt, *subscribed);
                // The coordinator sends its current report once it sees
                // the link; anything older is stale.
                bus::BLE_HID.clear();
                up.set(true);
                bus::EVENTS.send(Event::Host(true)).await;
                went_up.signal(());
            }
            match event {
                Some(GattConnectionEvent::RequestConnectionParams(request)) => {
                    let _ = request.accept(None, stack).await;
                }
                Some(GattConnectionEvent::Gatt { event }) if gated && !trusted => {
                    if let Ok(reply) = event.reject(AttErrorCode::INSUFFICIENT_AUTHENTICATION) {
                        reply.send().await;
                    }
                }
                Some(GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                }) if write.handle() == rx.handle => {
                    // Malformed and out-of-order chunks are dropped; the
                    // host starts over with a first chunk.
                    let request = write.with_data(|offset, data| {
                        if offset != 0 {
                            return None;
                        }
                        let (msg_id, payload) = frames.push(data).ok()??;
                        Some((msg_id, Bytes::from_slice(payload).ok()?))
                    });
                    if let Ok(reply) = write.accept_unprocessed() {
                        reply.send().await;
                    }
                    if let Some((msg_id, payload)) = request {
                        // A host that does not wait for responses loses
                        // the requests the queue cannot hold.
                        let _ = rpc.requests.try_send(Request {
                            link: id,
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
                        *subscribed = now;
                        // If this fails, the host has to subscribe again
                        // after the next reset.
                        let _ = store.lock().await.save_host_cccd(*slot, now).await;
                        resync.signal(());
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
        // What the coordinator wants the host to see, and what the host was
        // last told. A host starts every link with nothing pressed.
        let mut wanted = HidReport::EMPTY;
        let mut keyboard_told = wanted.keyboard_bytes();
        let mut consumer_told = wanted.consumer_bytes();
        loop {
            // A host that subscribes late still gets the current state.
            if let Either::First(report) = select(bus::BLE_HID.receive(), resync.wait()).await {
                wanted = report;
            }
            let next = wanted.keyboard_bytes();
            let _ = keyboard.set(&server.server, &next);
            if next != keyboard_told && keyboard.should_notify(&gatt) {
                if keyboard.notify(&gatt, &next, false).await.is_err() {
                    break;
                }
                keyboard_told = next;
            }
            let next = wanted.consumer_bytes();
            let _ = consumer.set(&server.server, &next);
            if next != consumer_told && consumer.should_notify(&gatt) {
                if consumer.notify(&gatt, &next, false).await.is_err() {
                    break;
                }
                consumer_told = next;
            }
        }
    };

    let battery = async {
        let mut level = battery_rx.get().await;
        loop {
            // Unknown levels are skipped; the last valid one stays readable.
            if level <= BATTERY_FULL
                && server
                    .battery
                    .level
                    .notify(&gatt, &level, true)
                    .await
                    .is_err()
            {
                break;
            }
            level = battery_rx.changed().await;
        }
    };

    let tune = async {
        Timer::after(TUNE_DELAY).await;
        // Both are requests the host may turn down.
        let _ = gatt.raw().set_phy(stack, PhyKind::Le2M).await;
        let _ = gatt
            .raw()
            .update_connection_params(stack, &preferred_params())
            .await;
        pending::<()>().await;
    };

    // Runs only on a trusted link.
    let session = async {
        went_up.wait().await;
        select3(reports, battery, tune).await;
    };

    let responses = async {
        loop {
            let response = rpc.responses.receive().await;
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
            if tx.should_notify(&gatt) {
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
                    if tx.notify_raw(&gatt, &buf[..len], false).await.is_err() {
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
        let mut dbm = tx_rx.get().await;
        loop {
            set_tx_power(stack, handle, dbm).await;
            dbm = tx_rx.changed().await;
        }
    };

    let ended = select3(
        select(events, profile_rx.changed()),
        select(session, responses),
        tx_power,
    )
    .await;

    rpc.retire();
    if reboot.get() {
        enter_bootloader();
    }
    close(gatt.raw()).await;
    if up.get() {
        bus::EVENTS.send(Event::Host(false)).await;
    }
    match ended {
        Either3::First(Either::Second(profile)) => End::Profile(profile),
        _ => End::Dropped { usable: up.get() },
    }
}
