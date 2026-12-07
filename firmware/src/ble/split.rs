//! Split link: the keyboard halves talk over one private GATT service.
//!
//! The peripheral half advertises [`SPLIT_SERVICE`] and notifies
//! `postcard`-encoded [`SplitPeripheralEvent`]s; the central half (or the
//! dongle) scans, connects and writes [`SplitCentralCommand`]s.
//!
//! # Trust
//!
//! Key events are only exchanged over a link that was encrypted with the
//! bond stored for that slot. See [`Guard`] for how that is proven. A half
//! without a stored bond is *open*: it says so in its advertisement, and the
//! first peer that pairs with it is persisted. Everything else fails closed.
//!
//! # Power
//!
//! Nothing here polls. Every wait is an event from the stack, a bus update or
//! a one-shot deadline, and scanning/advertising follow [`bus::SCAN`] and
//! [`bus::ADV`], which the coordinator stops when the half should be quiet.

use core::cell::Cell;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use bt_hci::cmd::le::LeSubrateRequest;
use bt_hci::param::{LeAdvEventKind, LeAdvReportsIter};
#[cfg(not(feature = "dongle"))]
use embassy_futures::join::join;
#[cfg(feature = "dongle")]
use embassy_futures::join::join3;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::{NoopRawMutex, ThreadModeRawMutex};
use embassy_sync::signal::Signal;
use embassy_sync::watch::Receiver;
use embassy_time::{Duration, Timer, with_timeout};
use heapless::Vec;
use trouble_host::prelude::*;
use wren_core::{AdvMode, ScanMode};
use wren_protocol::{
    SplitCentralCommand, SplitPeripheralEvent, decode_split_command, decode_split_event,
    encode_split_command, encode_split_event, uuid,
};

use crate::ble::{BleStack, set_tx_power, split_interval};
use crate::bus::{self, Event};
use crate::storage::{SPLIT_BOND_BASE, SharedStore};

/// A link owned by the BLE host stack.
pub(super) type Conn<'a> = Connection<'a, DefaultPacketPool>;
/// Receiver of one of the [`bus`] state cells.
pub(super) type StateRx<T> = Receiver<'static, ThreadModeRawMutex, T, 4>;
type Client<'a> = GattClient<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool, 4>;

const SPLIT_UUID_LE: [u8; 16] = uuid::SPLIT_SERVICE_UUID.to_le_bytes();
const SPLIT_SERVICE: Uuid = Uuid::new_long(SPLIT_UUID_LE);
const TO_CENTRAL_LE: [u8; 16] = uuid::SPLIT_PERIPHERAL_TO_CENTRAL_UUID.to_le_bytes();
const TO_CENTRAL: Uuid = Uuid::new_long(TO_CENTRAL_LE);
const TO_PERIPHERAL_LE: [u8; 16] = uuid::SPLIT_CENTRAL_TO_PERIPHERAL_UUID.to_le_bytes();
const TO_PERIPHERAL: Uuid = Uuid::new_long(TO_PERIPHERAL_LE);

const EVENT_LEN: usize = SplitPeripheralEvent::MAX_ENCODED_LEN;
const COMMAND_LEN: usize = SplitCentralCommand::MAX_ENCODED_LEN;

/// Split links the central half maintains: the right half, plus the left
/// half when this build is the dongle.
const SLOTS: usize = if cfg!(feature = "dongle") { 2 } else { 1 };

/// Which half this peripheral build is: `0` = right half, `1` = left half
/// acting as a dongle satellite. The central binds slot `n` to half `n` only.
const HALF: u8 = cfg!(feature = "left-satellite") as u8;

/// Bluetooth SIG company identifier reserved for tests and prototypes.
const ADV_COMPANY: u16 = 0xFFFF;
/// First payload byte of the manufacturer data (`'W'` for Wren).
const ADV_MAGIC: u8 = b'W';
/// Manufacturer data flag: the half has no split bond and accepts pairing.
const ADV_OPEN: u8 = 0x01;

/// Supervision timeout of a link that uses every connection event.
const SUPERVISION_TIMEOUT: Duration = Duration::from_secs(4);
/// Longest supervision timeout a link can have.
const MAX_SUPERVISION_TIMEOUT: Duration = Duration::from_secs(32);
/// Largest subrate factor a link can have.
const MAX_SUBRATE: u16 = 500;

/// Bounds for one-shot waits. None of these is a polling period.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(10);
const ENCRYPT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a peripheral-role link may stay unusable before it is dropped.
pub(super) const UNTRUSTED_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// Pause after a link that never became usable, so a peer that keeps
/// failing cannot keep the radio busy.
pub(super) const RETRY_BACKOFF: Duration = Duration::from_secs(5);
/// How long a `SleepAck` may take to leave the radio before the half sleeps
/// regardless. The central has its own timeout for a lost ack.
const SLEEP_ACK_DRAIN: Duration = Duration::from_millis(500);

// ---------------------------------------------------------------------------
// Host event hooks shared by every link.
// ---------------------------------------------------------------------------

/// ACL packets the controller reported as sent, summed over all links.
static TX_COMPLETED: AtomicU32 = AtomicU32::new(0);
static TX_EVENT: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// Adverts the scan is looking for: bit `n` = an open half `n`, bit `4 + n`
/// = the already paired half `n`.
static WANTED: AtomicU8 = AtomicU8::new(0);
static FOUND: Signal<ThreadModeRawMutex, Found> = Signal::new();

#[derive(Clone, Copy)]
struct Found {
    addr: Address,
    half: u8,
    open: bool,
}

/// Host event handler; `app.rs` passes it to the stack runner.
pub struct ScanHandler;

impl EventHandler for ScanHandler {
    fn on_adv_reports(&self, reports: LeAdvReportsIter<'_>) {
        let wanted = WANTED.load(Ordering::Relaxed);
        if wanted == 0 {
            return;
        }
        for report in reports {
            let Ok(report) = report else { return };
            if !matches!(report.event_kind, LeAdvEventKind::AdvInd) {
                continue;
            }
            let Some((half, open)) = parse_advert(report.data) else {
                continue;
            };
            let bit = if open { 1 << half } else { 0x10 << half };
            if wanted & bit != 0 {
                FOUND.signal(Found {
                    addr: Address {
                        kind: report.addr_kind,
                        addr: report.addr,
                    },
                    half,
                    open,
                });
            }
        }
    }

    fn on_packets_completed(&self, completed: usize) {
        TX_COMPLETED.fetch_add(completed as u32, Ordering::Relaxed);
        TX_EVENT.signal(());
    }
}

/// Returns `(half, open)` for an advert of a Wren split peripheral.
fn parse_advert(data: &[u8]) -> Option<(u8, bool)> {
    let mut service = false;
    let mut tag = None;
    for ad in AdStructure::decode(data) {
        match ad.ok()? {
            AdStructure::CompleteServiceUuids128(uuids)
            | AdStructure::IncompleteServiceUuids128(uuids) => {
                service |= uuids.contains(&SPLIT_UUID_LE);
            }
            AdStructure::ManufacturerSpecificData {
                company_identifier: ADV_COMPANY,
                payload: [ADV_MAGIC, half, flags],
            } => tag = Some((*half, flags & ADV_OPEN != 0)),
            _ => {}
        }
    }
    let (half, open) = tag?;
    (service && usize::from(half) < SLOTS).then_some((half, open))
}

/// Current value of the sent-packet counter.
pub(super) fn tx_completed() -> u32 {
    TX_COMPLETED.load(Ordering::Relaxed)
}

/// Waits until `packets` more ACL packets than at `since` have left the
/// radio, or `bound` elapses. The counter covers every link of this device,
/// so the bound, not the count, is the guarantee. One waiter at a time.
pub(super) async fn tx_flushed(since: u32, packets: u32, bound: Duration) {
    let drained = async {
        while tx_completed().wrapping_sub(since) < packets {
            TX_EVENT.wait().await;
        }
    };
    let _ = with_timeout(bound, drained).await;
}

/// Requests disconnection and waits, bounded, for the link to be gone.
pub(super) async fn close(conn: &Conn<'_>) {
    if !conn.is_connected() {
        return;
    }
    conn.disconnect();
    let gone =
        async { while !matches!(conn.next().await, ConnectionEvent::Disconnected { .. }) {} };
    let _ = with_timeout(CLOSE_TIMEOUT, gone).await;
}

// ---------------------------------------------------------------------------
// Trust.
// ---------------------------------------------------------------------------

/// Outcome of [`Guard::check`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Trust {
    /// Not encrypted yet, or pairing has not finished.
    Pending,
    /// Encrypted with the bond persisted for this slot.
    Trusted,
    /// The peer is not the bonded one. Disconnect.
    Failed,
}

/// Copy of `bond` carrying the stored-bond marker.
///
/// **This is a sentinel, not MITM protection.** Wren has no display or
/// keypad (`IoCapabilities::NoInputNoOutput`, set in `ble/mod.rs`), so every
/// pairing is Just Works and yields `SecurityLevel::Encrypted` at best. The
/// stack copies a bond's level onto any link it encrypts with that bond's
/// key. Bonds loaded from flash are therefore handed to the stack marked
/// `EncryptedAuthenticated`, which makes that level on a live link mean
/// exactly "encrypted with a key we persisted", something a fresh pairing
/// can never reach. It is read back with `Connection::security_level()`, so
/// it does not depend on the stack's two-entry, lossy connection event queue.
///
/// This breaks if the IO capabilities change or if bonds are added to the
/// stack anywhere but through [`Guard`].
fn stored_marker(bond: &BondInformation) -> BondInformation {
    let mut marked = bond.clone();
    marked.security_level = SecurityLevel::EncryptedAuthenticated;
    marked
}

/// Decides whether a link may carry input or configuration, for one bond
/// slot in flash.
pub(super) struct Guard {
    slot: u8,
    /// The persisted bond, with the [`stored_marker`], as held by the stack.
    stored: Option<BondInformation>,
    /// The bond was created on the current link, which therefore is at
    /// `Encrypted` rather than at the marker level.
    fresh: bool,
    /// Flash could not be read: neither trust nor pair.
    locked: bool,
}

impl Guard {
    /// Loads `slot` and hands its bond to the stack.
    pub(super) async fn load(stack: &BleStack<'_>, store: &SharedStore, slot: u8) -> Self {
        let loaded = store.lock().await.try_load_bond(slot).await;
        let (stored, locked) = match loaded {
            Ok(Some(bond)) => {
                let marked = stored_marker(&bond);
                match stack.add_bond_information(marked.clone()) {
                    Ok(()) => (Some(marked), false),
                    Err(_) => (None, true),
                }
            }
            Ok(None) => (None, false),
            Err(_) => (None, true),
        };
        Self {
            slot,
            stored,
            fresh: false,
            locked,
        }
    }

    /// Takes this slot's bond away from the stack again.
    pub(super) fn unload(&mut self, stack: &BleStack<'_>) {
        if let Some(bond) = self.stored.take() {
            let _ = stack.remove_bond_information(bond.identity);
        }
        self.locked = true;
    }

    /// Hands the persisted bond to the stack again, after a pairing on
    /// another link replaced it there.
    pub(super) fn reassert(&self, stack: &BleStack<'_>) {
        if let Some(stored) = &self.stored {
            let _ = stack.add_bond_information(stored.clone());
        }
    }

    /// Forgets the bond in flash and in the stack. A slot whose flash entry
    /// could not be erased stays locked instead of reopening for pairing.
    pub(super) async fn revoke(&mut self, stack: &BleStack<'_>, store: &SharedStore) {
        let slot = self.slot;
        self.unload(stack);
        self.locked = !store.lock().await.clear_bond(slot).await;
    }

    /// The bond was made on the current link rather than loaded from flash.
    pub(super) fn fresh(&self) -> bool {
        self.fresh
    }

    /// Identity of the peer this slot is bonded to.
    pub(super) fn identity(&self) -> Option<Identity> {
        self.stored.as_ref().map(|bond| bond.identity)
    }

    /// No bond is stored, so the next peer to pair is persisted.
    pub(super) fn open(&self) -> bool {
        !self.locked && self.stored.is_none()
    }

    /// The slot can neither trust nor pair.
    pub(super) fn locked(&self) -> bool {
        self.locked
    }

    /// Prepares a new link. `false` means the peer cannot be the bonded one
    /// and the link should be dropped right away.
    pub(super) fn begin(&mut self, conn: &Conn<'_>) -> bool {
        self.fresh = false;
        if self.locked {
            return false;
        }
        if let Some(stored) = &self.stored
            && !stored.identity.match_identity(&conn.peer_identity())
        {
            return false;
        }
        // Only an open slot creates bonds.
        conn.set_bondable(self.stored.is_none()).is_ok()
    }

    /// Evaluates the link from stack state. Call after every link event.
    pub(super) async fn check(
        &mut self,
        stack: &BleStack<'_>,
        store: &SharedStore,
        conn: &Conn<'_>,
    ) -> Trust {
        let Ok(level) = conn.security_level() else {
            return Trust::Failed;
        };
        if !level.encrypted() {
            return Trust::Pending;
        }
        let peer = conn.peer_identity();
        let held = stack.with_bond_information(|bonds| {
            bonds
                .iter()
                .find(|bond| bond.identity.match_identity(&peer))
                .cloned()
        });
        match (self.stored.clone(), held) {
            (Some(stored), Some(held)) if stored == held => {
                // Same identity and key as persisted. Without the marker
                // level the link was encrypted by a pairing that left no
                // bond behind, i.e. by someone borrowing the peer's address.
                if self.fresh || level == SecurityLevel::EncryptedAuthenticated {
                    Trust::Trusted
                } else {
                    Trust::Failed
                }
            }
            (Some(stored), Some(held)) => {
                // The peer paired again. Keep the persisted bond.
                let _ = stack.remove_bond_information(held.identity);
                let _ = stack.add_bond_information(stored);
                Trust::Failed
            }
            (Some(_), None) => Trust::Failed,
            // Keys are still being distributed, or the peer refused to bond.
            (None, None) => Trust::Pending,
            (None, Some(held)) => {
                // Only a bond this pairing just made qualifies. Anything at
                // the marker level belongs to another slot.
                if self.locked || !held.is_bonded || held.security_level != SecurityLevel::Encrypted
                {
                    return Trust::Failed;
                }
                let marked = stored_marker(&held);
                let saved = store.lock().await.save_bond(self.slot, &held).await;
                if saved && stack.add_bond_information(marked.clone()).is_ok() {
                    self.stored = Some(marked);
                    self.fresh = true;
                    Trust::Trusted
                } else {
                    // Never trust a pairing that would not survive a reboot.
                    let _ = stack.remove_bond_information(held.identity);
                    if saved {
                        self.locked = !store.lock().await.clear_bond(self.slot).await;
                    }
                    Trust::Failed
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Peripheral half.
// ---------------------------------------------------------------------------

mod server {
    // The service macros emit items this module does not use by name.
    #![allow(dead_code, missing_docs)]

    use super::*;

    /// Encrypted on the wire by the attribute permissions; [`Guard`] decides
    /// on top of that whether the peer is the bonded one.
    #[gatt_service(uuid = SPLIT_UUID_LE)]
    pub(super) struct SplitService {
        #[characteristic(uuid = TO_CENTRAL_LE, notify, permissions(encrypted))]
        pub(super) to_central: Vec<u8, EVENT_LEN>,
        #[characteristic(uuid = TO_PERIPHERAL_LE, write, write_without_response, permissions(encrypted))]
        pub(super) to_peripheral: Vec<u8, COMMAND_LEN>,
    }

    #[gatt_server(connections_max = 1)]
    pub(super) struct SplitServer {
        pub(super) split: SplitService,
    }
}
use server::SplitServer;

/// Runs the peripheral half's side of the split link. Never returns unless
/// the GATT table cannot be built.
pub async fn peripheral(stack: &BleStack<'_>, store: &SharedStore) {
    let Ok(server) = SplitServer::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: crate::usb::PRODUCT,
        appearance: &appearance::human_interface_device::KEYBOARD,
    })) else {
        return;
    };
    let (Some(mut adv_rx), Some(mut tx_rx)) = (bus::ADV.receiver(), bus::SPLIT_TX.receiver())
    else {
        return;
    };
    let mut guard = Guard::load(stack, store, SPLIT_BOND_BASE).await;
    let mut radio = stack.peripheral();

    loop {
        let mode = adv_rx.get().await;
        let Some(interval) = advertising_interval(mode, &guard) else {
            adv_rx.changed().await;
            continue;
        };
        let advertised = select(
            advertise(&mut radio, interval, guard.open()),
            adv_rx.changed(),
        )
        .await;
        match advertised {
            Either::First(Some(conn)) => {
                let usable = peripheral_link(stack, store, &server, &mut guard, &mut tx_rx, conn);
                if !usable.await {
                    Timer::after(RETRY_BACKOFF).await;
                }
            }
            // The controller refused; wait for the mode to change or retry
            // once after a pause.
            Either::First(None) => {
                select(Timer::after(RETRY_BACKOFF), adv_rx.changed()).await;
            }
            Either::Second(_) => {}
        }
    }
}

fn advertising_interval(mode: AdvMode, guard: &Guard) -> Option<Duration> {
    if guard.locked() {
        return None;
    }
    mode.interval_ms()
        .map(|ms| Duration::from_millis(u64::from(ms)))
}

async fn advertise<'a>(
    radio: &mut Peripheral<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool>,
    interval: Duration,
    open: bool,
) -> Option<Conn<'a>> {
    let mut adv = [0; 31];
    let mut scan = [0; 31];
    let flags = if open { ADV_OPEN } else { 0 };
    let adv_len = AdStructure::encode_slice(
        &[
            AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
            AdStructure::CompleteServiceUuids128(&[SPLIT_UUID_LE]),
            AdStructure::ManufacturerSpecificData {
                company_identifier: ADV_COMPANY,
                payload: &[ADV_MAGIC, HALF, flags],
            },
        ],
        &mut adv,
    )
    .ok()?;
    let scan_len = AdStructure::encode_slice(
        &[AdStructure::CompleteLocalName(
            crate::usb::PRODUCT.as_bytes(),
        )],
        &mut scan,
    )
    .ok()?;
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

/// Serves one central. Returns whether the link ever carried data.
async fn peripheral_link(
    stack: &BleStack<'_>,
    store: &SharedStore,
    server: &SplitServer<'_>,
    guard: &mut Guard,
    tx_rx: &mut StateRx<i8>,
    conn: Conn<'_>,
) -> bool {
    if !guard.begin(&conn) {
        close(&conn).await;
        return false;
    }
    let handle = conn.handle().raw();
    let Ok(gatt) = conn.with_attribute_server(&server.server) else {
        return false;
    };
    let to_central = &server.split.to_central;
    let to_peripheral = &server.split.to_peripheral;

    let trusted = Cell::new(false);
    let up = Cell::new(false);
    let went_up = Signal::<NoopRawMutex, ()>::new();

    let events = async {
        // The central enables notifications on every connection, once it
        // is listening. Nothing is sent before that.
        let mut subscribed = false;
        loop {
            let event = gatt.next().await;
            if matches!(event, GattConnectionEvent::Disconnected { .. }) {
                break;
            }
            match guard.check(stack, store, gatt.raw()).await {
                Trust::Trusted => trusted.set(true),
                Trust::Pending => trusted.set(false),
                Trust::Failed => break,
            }
            match event {
                GattConnectionEvent::RequestConnectionParams(request) => {
                    let _ = request.accept(None, stack).await;
                }
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } if write.handle() == to_peripheral.handle => {
                    let command = write.with_data(|offset, data| {
                        (offset == 0)
                            .then(|| decode_split_command(data).ok())
                            .flatten()
                    });
                    let reply = if trusted.get() {
                        write.accept_unprocessed()
                    } else {
                        write.reject(AttErrorCode::INSUFFICIENT_AUTHENTICATION)
                    };
                    if let Ok(reply) = reply {
                        reply.send().await;
                    }
                    if let (true, Some(command)) = (trusted.get(), command) {
                        bus::EVENTS.send(Event::Command(command)).await;
                    }
                }
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } if Some(write.handle()) == to_central.cccd_handle => {
                    let enable =
                        write.with_data(|_, data| data.first().is_some_and(|b| b & 1 != 0));
                    let reply = if trusted.get() {
                        subscribed = enable;
                        write.accept()
                    } else {
                        write.reject(AttErrorCode::INSUFFICIENT_AUTHENTICATION)
                    };
                    if let Ok(reply) = reply {
                        reply.send().await;
                    }
                }
                GattConnectionEvent::Gatt { event } => {
                    if let Ok(reply) = event.accept() {
                        reply.send().await;
                    }
                }
                _ => {}
            }
            if trusted.get() && subscribed && !up.get() {
                // Whatever was queued while the link was down is stale; the
                // coordinator resends its state when it sees the link.
                while bus::SPLIT_OUT.try_receive().is_ok() {}
                up.set(true);
                bus::EVENTS.send(Event::Split(0, true)).await;
                went_up.signal(());
            }
        }
    };

    let outbound = async {
        went_up.wait().await;
        // Notifications sent that the controller has not reported as sent.
        let mut unsent = 0u32;
        let mut seen = tx_completed();
        loop {
            let event = bus::SPLIT_OUT.receive().await;
            let mut buf = [0; EVENT_LEN];
            let Ok(bytes) = encode_split_event(&event, &mut buf) else {
                continue;
            };
            let now = tx_completed();
            unsent = unsent.saturating_sub(now.wrapping_sub(seen));
            seen = now;
            if to_central.notify_raw(&gatt, bytes, false).await.is_err() {
                break;
            }
            unsent += 1;
            if matches!(event, SplitPeripheralEvent::SleepAck) {
                // Let the ack reach the air before the coordinator powers
                // the radio down.
                tx_flushed(seen, unsent, SLEEP_ACK_DRAIN).await;
                bus::EVENTS.send(Event::SleepAckSent).await;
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

    let deadline = async {
        Timer::after(UNTRUSTED_TIMEOUT).await;
        if up.get() {
            core::future::pending::<()>().await;
        }
    };

    select(select(events, outbound), select(tx_power, deadline)).await;
    close(gatt.raw()).await;
    if up.get() {
        bus::EVENTS.send(Event::Split(0, false)).await;
    }
    up.get()
}

// ---------------------------------------------------------------------------
// Central half and dongle.
// ---------------------------------------------------------------------------

struct Slot<'a> {
    /// Connected, connecting, or not ready to be connected.
    busy: Cell<bool>,
    /// Address of the paired half, if any.
    peer: Cell<Option<Address>>,
    /// Link handed from the connector to the slot's task.
    link: Signal<NoopRawMutex, Conn<'a>>,
}

/// Runs the central side of every split link. Never returns.
pub async fn central(stack: &BleStack<'_>, store: &SharedStore) {
    let slots: [Slot<'_>; SLOTS] = core::array::from_fn(|_| Slot {
        busy: Cell::new(true),
        peer: Cell::new(None),
        link: Signal::new(),
    });
    let freed = Signal::<NoopRawMutex, ()>::new();
    let connect = connector(stack, &slots, &freed);
    // Joined, not selected: a slot that cannot be used (unreadable flash)
    // parks itself without taking the other slot down.
    #[cfg(not(feature = "dongle"))]
    join(connect, slot_task(stack, store, 0, &slots[0], &freed)).await;
    #[cfg(feature = "dongle")]
    join3(
        connect,
        slot_task(stack, store, 0, &slots[0], &freed),
        slot_task(stack, store, 1, &slots[1], &freed),
    )
    .await;
}

/// Scan interval and window for `mode`, or `None` when scanning is off.
fn scan_timing(mode: ScanMode) -> Option<(Duration, Duration)> {
    let interval_ms = match mode {
        ScanMode::Fast => 160,
        ScanMode::Slow => 1280,
        ScanMode::Stopped => return None,
    };
    let window_ms = (interval_ms * u64::from(mode.duty_percent()) / 100).max(3);
    Some((
        Duration::from_millis(interval_ms),
        Duration::from_millis(window_ms),
    ))
}

fn link_params() -> RequestedConnParams {
    RequestedConnParams {
        // 7.5 ms, or 15 ms on a dongle whose controller could not shorten
        // its connection events enough to fit two links.
        min_connection_interval: split_interval(),
        max_connection_interval: split_interval(),
        max_latency: 0,
        min_event_length: Duration::from_micros(0),
        max_event_length: Duration::from_micros(0),
        supervision_timeout: SUPERVISION_TIMEOUT,
    }
}

/// Finds and connects the halves of every idle slot, following [`bus::SCAN`].
async fn connector<'a>(
    stack: &'a BleStack<'_>,
    slots: &[Slot<'a>; SLOTS],
    freed: &Signal<NoopRawMutex, ()>,
) {
    let Some(mut scan_rx) = bus::SCAN.receiver() else {
        return;
    };
    let mut radio = stack.central();
    let mut mode = scan_rx.get().await;
    loop {
        let mut known = Vec::<Address, SLOTS>::new();
        let mut wanted = 0u8;
        for (index, slot) in slots.iter().enumerate() {
            if slot.busy.get() {
                continue;
            }
            match slot.peer.get() {
                Some(addr) => {
                    let _ = known.push(addr);
                    wanted |= 0x10 << index;
                }
                None => wanted |= 1 << index,
            }
        }
        let attempt = async {
            let Some((interval, window)) = scan_timing(mode).filter(|_| wanted != 0) else {
                return core::future::pending().await;
            };
            let conn = if wanted & 0x0f == 0 {
                // Every idle slot is paired: let the controller connect to
                // whichever of those halves advertises first.
                let config = ConnectConfig {
                    scan_config: ScanConfig {
                        active: false,
                        filter_accept_list: &known,
                        interval,
                        window,
                        ..Default::default()
                    },
                    connect_params: link_params(),
                };
                radio.connect(&config).await.ok()?
            } else {
                let found = discover(&mut radio, slots, wanted, interval, window).await?;
                let config = ConnectConfig {
                    scan_config: ScanConfig {
                        active: false,
                        filter_accept_list: &[found.addr],
                        interval: Duration::from_millis(30),
                        window: Duration::from_millis(30),
                        ..Default::default()
                    },
                    connect_params: link_params(),
                };
                let conn = with_timeout(CONNECT_TIMEOUT, radio.connect(&config))
                    .await
                    .ok()?
                    .ok()?;
                if found.open {
                    // Bind the open half to its slot for this link; the
                    // address is only persisted once pairing is saved.
                    return Some((usize::from(found.half), conn));
                }
                conn
            };
            let peer = conn.peer_address();
            match slots.iter().position(|slot| slot.peer.get() == Some(peer)) {
                Some(index) => Some((index, conn)),
                None => {
                    close(&conn).await;
                    None
                }
            }
        };
        match select3(attempt, scan_rx.changed(), freed.wait()).await {
            Either3::First(Some((index, conn))) => {
                slots[index].busy.set(true);
                slots[index].link.signal(conn);
            }
            Either3::First(None) => {
                WANTED.store(0, Ordering::Relaxed);
                if let Either::Second(next) =
                    select(Timer::after(RETRY_BACKOFF), scan_rx.changed()).await
                {
                    mode = next;
                }
            }
            Either3::Second(next) => {
                WANTED.store(0, Ordering::Relaxed);
                mode = next;
            }
            Either3::Third(()) => WANTED.store(0, Ordering::Relaxed),
        }
    }
}

/// Passive, duty-cycled scan for a half one of the idle slots can use.
async fn discover<'a>(
    radio: &mut Central<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool>,
    slots: &[Slot<'a>; SLOTS],
    wanted: u8,
    interval: Duration,
    window: Duration,
) -> Option<Found> {
    FOUND.reset();
    WANTED.store(wanted, Ordering::Relaxed);
    let session = Scanner::new(radio)
        .scan(&ScanConfig {
            active: false,
            interval,
            window,
            ..Default::default()
        })
        .await
        .ok()?;
    let found = loop {
        let found = FOUND.wait().await;
        let slot = slots.get(usize::from(found.half))?;
        // A paired slot only takes the half it is paired with, however
        // that half describes itself.
        if !slot.busy.get() && slot.peer.get().is_none_or(|addr| addr == found.addr) {
            break Found {
                open: slot.peer.get().is_none(),
                ..found
            };
        }
    };
    WANTED.store(0, Ordering::Relaxed);
    session.stop().await;
    Some(found)
}

/// Owns one slot: its bond, its peer address and each of its links in turn.
async fn slot_task<'a>(
    stack: &'a BleStack<'_>,
    store: &SharedStore,
    index: usize,
    slot: &Slot<'a>,
    freed: &Signal<NoopRawMutex, ()>,
) {
    let id = index as u8;
    let (Some(mut tx_rx), Some(mut subrate_rx)) =
        (bus::SPLIT_TX.receiver(), bus::SUBRATE.receiver())
    else {
        return;
    };
    let mut guard = Guard::load(stack, store, SPLIT_BOND_BASE + id).await;
    let peer = store.lock().await.try_load_peer(id).await;
    match (peer, guard.open()) {
        // Paired: a bond and the address it belongs to.
        (Ok(Some(addr)), false) if !guard.locked() => slot.peer.set(Some(addr)),
        // Never paired.
        (Ok(None), true) => {}
        // Half a pairing survived a reset; drop it and pair again. If the
        // leftovers cannot be erased the slot stays unusable.
        (Ok(Some(_)), true) => {
            if !store.lock().await.clear_peer(id).await {
                return;
            }
        }
        (Ok(None), false) if !guard.locked() => {
            guard.revoke(stack, store).await;
            if guard.locked() {
                return;
            }
        }
        // Flash could not be read. Do not guess; leave the slot busy.
        _ => return,
    }

    loop {
        slot.busy.set(false);
        freed.signal(());
        let conn = slot.link.wait().await;
        let usable = central_link(
            stack,
            store,
            id,
            slot,
            &mut guard,
            &mut tx_rx,
            &mut subrate_rx,
            &conn,
        )
        .await;
        close(&conn).await;
        drop(conn);
        if !usable {
            Timer::after(RETRY_BACKOFF).await;
        }
    }
}

/// Runs one link to a peripheral half. Returns whether it ever carried data.
#[allow(clippy::too_many_arguments)]
async fn central_link(
    stack: &BleStack<'_>,
    store: &SharedStore,
    id: u8,
    slot: &Slot<'_>,
    guard: &mut Guard,
    tx_rx: &mut StateRx<i8>,
    subrate_rx: &mut StateRx<u16>,
    conn: &Conn<'_>,
) -> bool {
    if !guard.begin(conn) {
        return false;
    }
    let pairing = guard.open();
    let trusted = Cell::new(false);
    let trust_changed = Signal::<NoopRawMutex, ()>::new();
    // Asks for a trust check that does not depend on a link event, since
    // the stack drops events when its queue is full.
    let recheck = Signal::<NoopRawMutex, ()>::new();
    let up = Cell::new(false);

    let events = async {
        loop {
            match select(conn.next(), recheck.wait()).await {
                Either::First(ConnectionEvent::Disconnected { .. }) => break,
                // The central dictates the link parameters.
                Either::First(ConnectionEvent::RequestConnectionParams(request)) => {
                    let _ = request.reject(stack).await;
                }
                _ => {}
            }
            match guard.check(stack, store, conn).await {
                Trust::Pending => {}
                Trust::Failed => break,
                Trust::Trusted if trusted.get() => {}
                Trust::Trusted => {
                    if slot.peer.get().is_none() {
                        let addr = conn.peer_address();
                        if !store.lock().await.save_peer(id, addr).await {
                            guard.revoke(stack, store).await;
                            break;
                        }
                        slot.peer.set(Some(addr));
                    }
                    trusted.set(true);
                    trust_changed.signal(());
                }
            }
        }
    };

    let session = async {
        // Exchanges the MTU and, for a paired half, starts encryption with
        // the stored key.
        let client: Client<'_> = GattClient::new(stack, conn).await.ok()?;
        recheck.signal(());
        let work = async {
            if pairing {
                conn.request_security().ok()?;
            }
            let bound = if pairing {
                PAIRING_TIMEOUT
            } else {
                ENCRYPT_TIMEOUT
            };
            with_timeout(bound, async {
                while !trusted.get() {
                    trust_changed.wait().await;
                }
            })
            .await
            .ok()?;

            let services = client.services_by_uuid(&SPLIT_SERVICE).await.ok()?;
            let service = services.first()?;
            let to_central: Characteristic<[u8]> = client
                .characteristic_by_uuid(service, &TO_CENTRAL)
                .await
                .ok()?;
            let to_peripheral: Characteristic<[u8]> = client
                .characteristic_by_uuid(service, &TO_PERIPHERAL)
                .await
                .ok()?;
            // Listen first, then enable: the peripheral starts sending as
            // soon as it sees the subscription.
            let mut listener = client.listen(&to_central).ok()?;
            client
                .write_handle(to_central.cccd_handle?, &[1, 0])
                .await
                .ok()?;
            let _ = conn.set_phy(stack, PhyKind::Le2M).await;

            // Commands queued while the link was down are stale; the
            // coordinator sends its policy again when it sees the link.
            while bus::SPLIT_CMD[usize::from(id)].try_receive().is_ok() {}
            up.set(true);
            bus::EVENTS.send(Event::Split(id, true)).await;

            let inbound = async {
                loop {
                    let notification = listener.next().await;
                    if let Ok(event) = decode_split_event(notification.as_ref()) {
                        bus::EVENTS.send(Event::Remote(id, event)).await;
                    }
                }
            };
            let outbound = async {
                loop {
                    let command = bus::SPLIT_CMD[usize::from(id)].receive().await;
                    let mut buf = [0; COMMAND_LEN];
                    let Ok(bytes) = encode_split_command(&command, &mut buf) else {
                        continue;
                    };
                    let sent = client
                        .write_characteristic_without_response(&to_peripheral, bytes)
                        .await;
                    if sent.is_err() {
                        break;
                    }
                }
            };
            let control = async {
                let mut dbm = tx_rx.get().await;
                let mut factor = subrate_rx.get().await;
                set_tx_power(stack, conn.handle().raw(), dbm).await;
                set_subrate(stack, conn, factor).await;
                loop {
                    match select(tx_rx.changed(), subrate_rx.changed()).await {
                        Either::First(next) => {
                            dbm = next;
                            set_tx_power(stack, conn.handle().raw(), dbm).await;
                        }
                        Either::Second(next) => {
                            factor = next;
                            set_subrate(stack, conn, factor).await;
                        }
                    }
                }
            };
            select3(inbound, outbound, control).await;
            Some(())
        };
        select(client.task(), work).await;
        Some(())
    };

    select(events, session).await;
    if up.get() {
        bus::EVENTS.send(Event::Split(id, false)).await;
    }
    up.get()
}

/// Supervision timeout for a link that uses every `factor`-th connection
/// event. The timeout has to exceed two subrated intervals; three are
/// allowed for, so that one lost event does not drop the link.
fn subrated_supervision(interval: Duration, factor: u16) -> Duration {
    (interval * u32::from(factor) * 3).clamp(SUPERVISION_TIMEOUT, MAX_SUPERVISION_TIMEOUT)
}

/// Asks the controller to use every `factor`-th connection event. A peer or
/// controller that refuses leaves the link as it was.
async fn set_subrate(stack: &BleStack<'_>, conn: &Conn<'_>, factor: u16) {
    // The link may run at a longer interval than was asked for.
    let interval = conn.params().conn_interval.max(split_interval());
    // Two subrated intervals have to fit within the longest supervision
    // timeout, which only limits the factor on an unusually slow link.
    let limit = (MAX_SUPERVISION_TIMEOUT.as_micros() - 1) / (2 * interval.as_micros());
    let limit = u16::try_from(limit)
        .unwrap_or(MAX_SUBRATE)
        .clamp(1, MAX_SUBRATE);
    let factor = factor.clamp(1, limit);
    let current = conn.subrating_params().map_or(1, |p| p.subrate_factor);
    if current == factor {
        return;
    }
    // Stay on consecutive events for one more event after traffic, so a
    // burst of key events is not spread over subrated events.
    let continuation = u16::from(factor > 1);
    let supervision = subrated_supervision(interval, factor);
    let _ = stack
        .async_command(LeSubrateRequest::new(
            conn.handle(),
            factor,
            factor,
            0,
            continuation,
            bt_hci::param::Duration::from_millis(supervision.as_millis() as u32),
        ))
        .await;
}
