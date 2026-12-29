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
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
use embassy_sync::blocking_mutex::raw::{NoopRawMutex, ThreadModeRawMutex};
use embassy_sync::signal::Signal;
use embassy_sync::watch::Receiver;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heapless::Vec;
use trouble_host::prelude::*;
use wren_core::split_link::{RetryBackoff, SECURITY_RETRY_FOR_MS, SECURITY_RETRY_MS};
use wren_core::{
    Admission, AdvMode, BondVerdict, MAX_SUBRATE_SPAN, SPLIT_LATENCY, ScanMode, SplitPace,
    bond_admits, bond_verdict, pace_granted, slot_open, unconfirmed_verdict,
};
use wren_protocol::{
    SplitCentralCommand, SplitPeripheralEvent, decode_split_command, decode_split_event,
    encode_split_command, encode_split_event, key_batches, reconcile_key_batch, uuid,
};

use crate::ble::{BleStack, notify_retrying, set_adv_tx_power, set_tx_power, split_interval};
use crate::bus::{self, Event};
use crate::diag;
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
const SUPERVISION_TIMEOUT: Duration = Duration::from_secs(6);
/// Bounds of the supervision timeout of a subrated link.
const MIN_SUBRATED_SUPERVISION_MS: u32 = 4_000;
const MAX_SUPERVISION_MS: u32 = 32_000;

/// Bounds for one-shot waits. None of these is a polling period.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(10);
const ENCRYPT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a peripheral-role link may stay unusable before it is dropped.
pub(super) const UNTRUSTED_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// Pause after a host link that never became usable, so a peer that keeps
/// failing cannot keep the radio busy. The split link uses [`RetryBackoff`].
pub(super) const RETRY_BACKOFF: Duration = Duration::from_secs(5);
/// How long a `SleepAck` may take to leave the radio before the half sleeps
/// regardless. The central has its own timeout for a lost ack.
const SLEEP_ACK_DRAIN: Duration = Duration::from_millis(1_000);
/// Pause before an event the packet pool refused is offered again.
const NOTIFY_HOLD: Duration = Duration::from_millis(10);
/// Most key edges a batch carries.
const BATCH: usize = 8;
/// Slack on top of the time a subrate procedure needs before it is retried.
const SUBRATE_SETTLE_MARGIN: Duration = Duration::from_millis(100);
/// Longest pause between attempts at a pace the link has not reached.
const MAX_SUBRATE_BACKOFF: Duration = Duration::from_secs(10);
/// Requests that the controller accepted but the link never reached (or
/// that were refused) before moving on to the next [`SplitPace::attempt`],
/// then to backing off.
const TIER_ATTEMPTS: u8 = 3;
/// Pause before a request the controller turned down because another link
/// layer procedure is still running.
const SUBRATE_BUSY_RETRY: Duration = Duration::from_millis(50);
/// Busy refusals in a row before one counts as a failed attempt.
const SUBRATE_BUSY_LIMIT: u8 = 20;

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
    /// The id of the pairing window open: a new peer may pair, in place of
    /// any stored one, which is kept, and turned away, until the new bond
    /// has been saved.
    window: Option<u16>,
    /// The pairing on the current link and the window it came in under.
    admission: Admission,
    /// An empty slot, too, only pairs while its window is open.
    window_only: bool,
    /// The peer has not shown yet that it saved the bond as well. Until it
    /// does, the slot trusts that peer but also pairs again, so a pairing
    /// only this side kept cannot lock it out.
    unconfirmed: bool,
}

impl Guard {
    /// Loads `slot` and hands its bond to the stack. With `window_only`,
    /// the slot never pairs outside a pairing window, even while empty.
    pub(super) async fn load(
        stack: &BleStack<'_>,
        store: &SharedStore,
        slot: u8,
        window_only: bool,
    ) -> Self {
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
            window: None,
            admission: Admission::new(false, None),
            window_only,
            unconfirmed: false,
        }
    }

    /// Marks the stored bond as not known to be kept by the peer.
    fn set_unconfirmed(&mut self) {
        self.unconfirmed = true;
    }

    /// The peer has proven that it kept the bond. Returns whether that is
    /// news.
    fn confirm(&mut self) -> bool {
        core::mem::take(&mut self.unconfirmed)
    }

    /// Takes this slot's bond away from the stack again.
    pub(super) fn unload(&mut self, stack: &BleStack<'_>) {
        if let Some(bond) = self.stored.take() {
            let _ = stack.remove_bond_information(bond.identity);
        }
        self.locked = true;
        self.window = None;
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

    /// The next peer to pair is persisted, see [`slot_open`].
    pub(super) fn open(&self) -> bool {
        !self.locked
            && (self.unconfirmed
                || slot_open(
                    self.stored.is_some(),
                    self.window.is_some(),
                    self.window_only,
                ))
    }

    /// The pairing on the current link, as [`Guard::begin`] let it in.
    pub(super) fn admission(&self) -> Admission {
        self.admission
    }

    /// Opens pairing window `window`, or closes it with `None`. Call
    /// between links only.
    pub(super) fn set_window(&mut self, window: Option<u16>) {
        self.window = window;
    }

    /// The slot can neither trust nor pair.
    pub(super) fn locked(&self) -> bool {
        self.locked
    }

    /// Prepares a new link. `false` means the peer cannot be the bonded one
    /// and the link should be dropped right away.
    pub(super) fn begin(&mut self, conn: &Conn<'_>) -> bool {
        self.fresh = false;
        // Only an open pairing window lets a new peer into a slot with a
        // bond, or into any slot with `window_only`.
        self.admission = Admission::new(self.window_only || self.stored.is_some(), self.window);
        if self.locked {
            return false;
        }
        let peer = conn.peer_identity();
        let stored = self
            .stored
            .as_ref()
            .map(|s| s.identity.match_identity(&peer));
        // An unconfirmed slot takes its peer back as well as a new one.
        if !self.unconfirmed && !bond_admits(stored, self.open()) {
            return false;
        }
        // Only an open slot creates bonds.
        conn.set_bondable(self.open()).is_ok()
    }

    /// Evaluates the link from stack state. Call after every link event.
    /// `window` reads the id of the pairing window open on the slot now.
    pub(super) async fn check(
        &mut self,
        stack: &BleStack<'_>,
        store: &SharedStore,
        conn: &Conn<'_>,
        window: impl Fn() -> Option<u16>,
    ) -> Trust {
        let Ok(level) = conn.security_level() else {
            return Trust::Failed;
        };
        if !level.encrypted() {
            return Trust::Pending;
        }
        let peer = conn.peer_identity();
        let mut held = held_bond(stack, &peer);
        if self.fresh
            && let (Some(stored), Some(bond)) = (&self.stored, &held)
            && completes(stored, bond)
            && let Some(marked) = self.complete(stack, store, bond).await
        {
            held = Some(marked);
        }
        let stored = self.stored.as_ref().map(|s| Some(s) == held.as_ref());
        // Without the marker level, the stored identity and key were
        // reached by a pairing that left no bond behind, i.e. by someone
        // borrowing the peer's address.
        let proven = self.fresh || level == SecurityLevel::EncryptedAuthenticated;
        let verdict = if self.unconfirmed {
            unconfirmed_verdict(stored == Some(true), held.is_some(), proven)
        } else {
            bond_verdict(stored, held.is_some(), self.open(), proven)
        };
        match verdict {
            BondVerdict::Pending => Trust::Pending,
            BondVerdict::Trusted => Trust::Trusted,
            BondVerdict::Adopt => match held {
                Some(held) => self.adopt(stack, store, held, window).await,
                None => Trust::Failed,
            },
            BondVerdict::Failed => {
                // A bond this link made without a window is discarded, and
                // any stored one stays.
                self.discard(stack, conn);
                Trust::Failed
            }
        }
    }

    /// Takes a bond that a pairing on `conn` left in the stack, and that was
    /// never saved, out again, and puts any stored one back.
    pub(super) fn discard(&self, stack: &BleStack<'_>, conn: &Conn<'_>) {
        let held = held_bond(stack, &conn.peer_identity());
        // A saved bond is held at the marker level.
        if let Some(held) = held
            && held.security_level == SecurityLevel::Encrypted
        {
            let _ = stack.remove_bond_information(held.identity);
            self.reassert(stack);
        }
    }

    /// Persists `held`, the bond a pairing on this link left in the stack,
    /// in place of any stored one, unless the window it came in under has
    /// closed by the time the save would start.
    async fn adopt(
        &mut self,
        stack: &BleStack<'_>,
        store: &SharedStore,
        mut held: BondInformation,
        window: impl Fn() -> Option<u16>,
    ) -> Trust {
        // Only a bond this pairing just made qualifies. Anything at the
        // marker level belongs to another slot.
        if self.locked || !held.is_bonded || held.security_level != SecurityLevel::Encrypted {
            return Trust::Failed;
        }
        // Something of this pairing is in flash, even if not all of it.
        let mut written = false;
        let saved = {
            let mut store = store.lock().await;
            // Once the store is ours, nothing can come between this and
            // the save. A save that has started counts, window or not.
            let mut saved =
                self.admission.start_save(window()) && store.save_bond(self.slot, &held).await;
            // The pairing may have finished meanwhile. Its last word is
            // what must be kept, not the bond as it was before.
            while saved
                && let Some(done) = held_bond(stack, &held.identity)
                && done != held
                && completes(&held, &done)
            {
                written = true;
                saved = store.save_bond(self.slot, &done).await;
                held = done;
            }
            saved
        };
        let marked = stored_marker(&held);
        if saved && stack.add_bond_information(marked.clone()).is_ok() {
            if let Some(old) = self.stored.take()
                && !old.identity.match_identity(&held.identity)
            {
                let _ = stack.remove_bond_information(old.identity);
            }
            // Only now, so that a failure above leaves the old host its
            // subscriptions. A power cut first leaves them to the new one,
            // until it writes its own.
            store.lock().await.forget_host(self.slot).await;
            self.stored = Some(marked);
            self.fresh = true;
            self.window = None;
            return Trust::Trusted;
        }
        // Never trust a pairing that would not survive a reboot.
        let _ = stack.remove_bond_information(held.identity);
        self.reassert(stack);
        if saved || written {
            let mut store = store.lock().await;
            let restored = match &self.stored {
                Some(old) => store.save_bond(self.slot, old).await,
                None => store.clear_bond(self.slot).await,
            };
            self.locked = !restored;
        }
        Trust::Failed
    }

    /// Takes over `bond`, what the pairing that made the stored bond left
    /// in the stack when it finished. Returns the bond as now stored, or
    /// `None` if it could not be saved.
    async fn complete(
        &mut self,
        stack: &BleStack<'_>,
        store: &SharedStore,
        bond: &BondInformation,
    ) -> Option<BondInformation> {
        // Usually only the marker is gone, and flash is up to date.
        let known = self.identity() == Some(bond.identity);
        if !known && !store.lock().await.save_bond(self.slot, bond).await {
            return None;
        }
        let marked = stored_marker(bond);
        stack.add_bond_information(marked.clone()).ok()?;
        self.stored = Some(marked.clone());
        Some(marked)
    }
}

/// The bond the stack holds for `peer`.
fn held_bond(stack: &BleStack<'_>, peer: &Identity) -> Option<BondInformation> {
    stack.with_bond_information(|bonds| {
        bonds
            .iter()
            .find(|bond| bond.identity.match_identity(peer))
            .cloned()
    })
}

/// Whether `bond` is what the pairing that made `early` ended with.
///
/// The stack puts a bond in place when the link is encrypted and again once
/// the identity keys have been exchanged, now with the peer's identity and
/// without the [`stored_marker`]. The key is the same in both, and only that
/// one pairing knows it.
fn completes(early: &BondInformation, bond: &BondInformation) -> bool {
    bond.is_bonded && bond.security_level == SecurityLevel::Encrypted && bond.ltk == early.ltk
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

/// The pause to take after a failed attempt at the split link.
fn pause(backoff: &mut RetryBackoff) -> Duration {
    Duration::from_millis(backoff.failed().into())
}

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
    let mut guard = Guard::load(stack, store, SPLIT_BOND_BASE, false).await;
    // The central saves its side of a pairing before it subscribes, and the
    // peer address is saved here once it has. A bond without one may be
    // held by this half alone.
    {
        let mut store = store.lock().await;
        let confirmed = !matches!(store.try_load_peer(0).await, Ok(None));
        if guard.identity().is_none() && confirmed {
            // Left over from a bond that is gone.
            let _ = store.clear_peer(0).await;
        }
        if guard.identity().is_none() || !confirmed {
            guard.set_unconfirmed();
        }
    }
    let mut radio = stack.peripheral();
    let mut backoff = RetryBackoff::new();

    loop {
        let mode = adv_rx.get().await;
        let Some(interval) = advertising_interval(mode, &guard) else {
            adv_rx.changed().await;
            continue;
        };
        if let Some(dbm) = tx_rx.try_get() {
            set_adv_tx_power(stack, dbm).await;
        }
        let advertised = select(
            advertise(&mut radio, interval, guard.open()),
            adv_rx.changed(),
        )
        .await;
        match advertised {
            Either::First(Some(conn)) => {
                let usable = peripheral_link(stack, store, &server, &mut guard, &mut tx_rx, conn);
                if usable.await {
                    backoff.succeeded();
                } else {
                    Timer::after(pause(&mut backoff)).await;
                }
            }
            // The controller refused; wait for the mode to change or retry
            // once after a pause.
            Either::First(None) => {
                select(Timer::after(pause(&mut backoff)), adv_rx.changed()).await;
            }
            Either::Second(_) => {}
        }
    }
}

/// A burst is only for a paired central. Its scan windows (32 ms every
/// 160 ms, or 64 ms every 1.28 s once it backed off) always catch an
/// advertisement every 20 ms (plus up to 10 ms of random delay), while one
/// every 100 ms lands in only a third to two thirds of them. A half still
/// looking for its pair advertises at the `Fast` interval. A burst is once
/// per wake and at most ~250 advertising events.
fn advertising_interval(mode: AdvMode, guard: &Guard) -> Option<Duration> {
    if guard.locked() {
        return None;
    }
    let mode = match mode {
        AdvMode::Burst if guard.open() => AdvMode::Fast,
        mode => mode,
    };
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
    link_diag(stack, 0, gatt.raw()).await;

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
            match guard.check(stack, store, gatt.raw(), || None).await {
                Trust::Trusted => trusted.set(true),
                Trust::Pending => trusted.set(false),
                Trust::Failed => break,
            }
            match event {
                GattConnectionEvent::RequestConnectionParams(request) => {
                    let _ = request.accept(None, stack).await;
                }
                GattConnectionEvent::PhyUpdated { tx_phy, rx_phy } => {
                    phy_diag(0, tx_phy, rx_phy);
                    mtu_diag(0, gatt.raw());
                }
                GattConnectionEvent::ConnectionParamsUpdated {
                    conn_interval,
                    peripheral_latency,
                    supervision_timeout,
                } => {
                    params_diag(0, conn_interval, peripheral_latency, supervision_timeout);
                    mtu_diag(0, gatt.raw());
                }
                GattConnectionEvent::SubratingParamsUpdated {
                    subrate_factor,
                    peripheral_latency,
                    continuation_number,
                    supervision_timeout,
                } => subrate_diag(
                    0,
                    subrate_factor,
                    peripheral_latency,
                    continuation_number,
                    supervision_timeout,
                ),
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
                // Only a central that kept its side gets this far. If the
                // save fails, the next start pairs or reconnects as before.
                if guard.confirm() {
                    let _ = store
                        .lock()
                        .await
                        .save_peer(0, gatt.raw().peer_address())
                        .await;
                }
            }
        }
    };

    let outbound = async {
        went_up.wait().await;
        // Notifications sent that the controller has not reported as sent.
        let mut unsent = 0u32;
        let mut seen = tx_completed();
        // Numbers the batches of this link, so the central can tell a lost
        // one from a late one.
        let mut seq = 0u8;
        // An item taken off the queue while merging, sent next.
        let mut pending = None;
        // An item the packet pool had no room for, sent again as it was.
        let mut retry = None;
        loop {
            let (mut event, fresh) = match (retry.take(), pending.take()) {
                (Some(event), held) => {
                    pending = held;
                    (event, false)
                }
                (None, Some(event)) => (event, true),
                (None, None) => (bus::SPLIT_OUT.receive().await, true),
            };
            if let (
                true,
                SplitPeripheralEvent::KeyBatch {
                    seq: stamp,
                    pressed_mask,
                    edges,
                },
            ) = (fresh, &mut event)
            {
                // Batches that queued up while the radio was busy go out as
                // one notification, carrying the newest mask.
                while !edges.is_full() {
                    match bus::SPLIT_OUT.try_receive() {
                        Ok(SplitPeripheralEvent::KeyBatch {
                            pressed_mask: mask,
                            edges: more,
                            ..
                        }) if edges.len() + more.len() <= BATCH => {
                            let _ = edges.extend_from_slice(&more);
                            *pressed_mask = mask;
                        }
                        Ok(other) => {
                            pending = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                *stamp = seq;
                seq = seq.wrapping_add(1);
            }
            let mut buf = [0; EVENT_LEN];
            let Ok(bytes) = encode_split_event(&event, &mut buf) else {
                continue;
            };
            let now = tx_completed();
            unsent = unsent.saturating_sub(now.wrapping_sub(seen));
            seen = now;
            match notify_retrying(|| to_central.notify_raw(&gatt, bytes, false)).await {
                Ok(()) => {}
                // The pool stayed empty through every retry. Key edges must
                // not be lost, so hold the event and try again shortly; the
                // link itself is fine.
                Err(trouble_host::Error::OutOfMemory) => {
                    retry = Some(event);
                    Timer::after(NOTIFY_HOLD).await;
                    continue;
                }
                Err(_) => break,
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
    // The link may have ended before a bond it made was saved.
    guard.discard(stack, gatt.raw());
    diag::split_down(0);
    if up.get() {
        bus::EVENTS.send(Event::Split(0, false)).await;
    }
    up.get()
}

/// Records what the link starts with: parameters, PHY and ATT MTU.
async fn link_diag(stack: &BleStack<'_>, slot: u8, conn: &Conn<'_>) {
    let params = conn.params();
    params_diag(
        slot,
        params.conn_interval,
        params.peripheral_latency,
        params.supervision_timeout,
    );
    if let Ok((tx, rx)) = conn.read_phy(stack).await {
        phy_diag(slot, tx, rx);
    }
    diag::split(slot, |s| {
        s.connected = true;
        s.att_mtu = conn.att_mtu();
    });
}

/// The stack answers an MTU exchange without an event, so the value is
/// refreshed on the link events that follow.
fn mtu_diag(slot: u8, conn: &Conn<'_>) {
    let mtu = conn.att_mtu();
    diag::split(slot, |s| s.att_mtu = mtu);
}

fn phy_diag(slot: u8, tx: PhyKind, rx: PhyKind) {
    diag::split(slot, |s| {
        s.tx_phy = diag::phy(tx);
        s.rx_phy = diag::phy(rx);
    });
}

fn params_diag(slot: u8, interval: Duration, latency: u16, supervision: Duration) {
    diag::split(slot, |s| {
        s.conn_interval_us = interval.as_micros() as u32;
        s.peripheral_latency = latency;
        s.supervision_timeout_ms = supervision.as_millis() as u16;
    });
}

fn subrate_diag(slot: u8, factor: u16, latency: u16, continuation: u16, supervision: Duration) {
    diag::split(slot, |s| {
        s.subrate_factor = factor;
        s.subrate_continuation = continuation;
        s.peripheral_latency = latency;
        s.supervision_timeout_ms = supervision.as_millis() as u16;
    });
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
        max_latency: SPLIT_LATENCY,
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
    let mut search = scan_rx.get().await;
    let mut backoff = RetryBackoff::new();
    loop {
        let mut known = Vec::<Address, SLOTS>::new();
        let mut wanted = 0u8;
        let (mut paired, mut open) = (false, false);
        for (index, slot) in slots.iter().enumerate() {
            if slot.busy.get() {
                continue;
            }
            match slot.peer.get() {
                Some(addr) if search.paired != ScanMode::Stopped => {
                    let _ = known.push(addr);
                    // Open as well: it may not know yet that this pairing
                    // was kept. `discover` checks the address.
                    wanted |= 0x11 << index;
                    paired = true;
                }
                None if search.open != ScanMode::Stopped => {
                    wanted |= 1 << index;
                    open = true;
                }
                _ => {}
            }
        }
        let mode = search.mode(paired, open);
        let attempt = async {
            let Some((interval, window)) = scan_timing(mode).filter(|_| wanted != 0) else {
                return core::future::pending().await;
            };
            let conn = if !open {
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
                connect(&mut radio, &config).await?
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
                let conn = with_timeout(CONNECT_TIMEOUT, connect(&mut radio, &config))
                    .await
                    .ok()??;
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
                backoff.succeeded();
                slots[index].busy.set(true);
                slots[index].link.signal(conn);
            }
            Either3::First(None) => {
                WANTED.store(0, Ordering::Relaxed);
                if let Either::Second(next) =
                    select(Timer::after(pause(&mut backoff)), scan_rx.changed()).await
                {
                    search = next;
                }
            }
            Either3::Second(next) => {
                WANTED.store(0, Ordering::Relaxed);
                search = next;
            }
            Either3::Third(()) => WANTED.store(0, Ordering::Relaxed),
        }
    }
}

/// Connects with the event length `prepare_multirole` set once for every
/// connection.
async fn connect<'a>(
    radio: &mut Central<'a, nrf_sdc::SoftdeviceController<'static>, DefaultPacketPool>,
    config: &ConnectConfig<'_>,
) -> Option<Conn<'a>> {
    radio.connect(config).await.ok()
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
    let (Some(mut tx_rx), Some(mut pace_rx)) = (bus::SPLIT_TX.receiver(), bus::PACE.receiver())
    else {
        return;
    };
    let mut guard = Guard::load(stack, store, SPLIT_BOND_BASE + id, false).await;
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

    let mut backoff = RetryBackoff::new();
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
            &mut pace_rx,
            &conn,
        )
        .await;
        close(&conn).await;
        // The link may have ended before a bond it made was saved.
        guard.discard(stack, &conn);
        drop(conn);
        if usable {
            backoff.succeeded();
        } else {
            Timer::after(pause(&mut backoff)).await;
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
    pace_rx: &mut StateRx<SplitPace>,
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
    // Raised when the controller reports a completed subrate change.
    let subrated = Signal::<NoopRawMutex, ()>::new();
    let up = Cell::new(false);
    // A trust check is running. It can be saving a pairing the half has
    // already saved, so losing the link must not cut it short.
    let checking = Cell::new(false);
    let checked = Signal::<NoopRawMutex, ()>::new();

    let events = async {
        loop {
            match select(conn.next(), recheck.wait()).await {
                Either::First(ConnectionEvent::Disconnected { .. }) => break,
                // The half no longer has the key. A paired slot takes no
                // new one, so waiting on this link is pointless.
                Either::First(ConnectionEvent::BondLost) if !pairing => break,
                // The central dictates the link parameters.
                Either::First(ConnectionEvent::RequestConnectionParams(request)) => {
                    let _ = request.reject(stack).await;
                }
                Either::First(ConnectionEvent::PhyUpdated { tx_phy, rx_phy }) => {
                    phy_diag(id, tx_phy, rx_phy);
                    mtu_diag(id, conn);
                }
                Either::First(ConnectionEvent::ConnectionParamsUpdated {
                    conn_interval,
                    peripheral_latency,
                    supervision_timeout,
                }) => {
                    params_diag(id, conn_interval, peripheral_latency, supervision_timeout);
                    mtu_diag(id, conn);
                    // A new interval resets the subrate factor to 1; let the
                    // reconciler look again.
                    subrated.signal(());
                }
                Either::First(ConnectionEvent::SubratingParamsUpdated {
                    subrate_factor,
                    peripheral_latency,
                    continuation_number,
                    supervision_timeout,
                }) => {
                    subrate_diag(
                        id,
                        subrate_factor,
                        peripheral_latency,
                        continuation_number,
                        supervision_timeout,
                    );
                    subrated.signal(());
                }
                _ => {}
            }
            checking.set(true);
            match guard.check(stack, store, conn, || None).await {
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
            checking.set(false);
            checked.signal(());
        }
    };

    let session = async {
        // Exchanges the MTU and, for a paired half, starts encryption with
        // the stored key.
        let client: Client<'_> = GattClient::new(stack, conn).await.ok()?;
        link_diag(stack, id, conn).await;
        recheck.signal(());
        let work = async {
            // For a paired half `GattClient::new` has asked already, but it
            // ignores a refusal. The stack refuses while a computer that
            // connected first is still encrypting, as when the left half
            // wakes first; ask until it is free.
            with_timeout(Duration::from_millis(SECURITY_RETRY_FOR_MS.into()), async {
                while !trusted.get() && conn.request_security().is_err() {
                    Timer::after_millis(SECURITY_RETRY_MS.into()).await;
                }
            })
            .await
            .ok()?;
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
                // Sequence number the next batch should carry; the first
                // batch of a link sets it.
                let mut expected: Option<u8> = None;
                // What the coordinator has been told is held on this half; a
                // new link starts with nothing (the old one's keys were
                // released when it went down).
                let mut held = 0u32;
                loop {
                    let notification = listener.next().await;
                    let Ok(event) = decode_split_event(notification.as_ref()) else {
                        continue;
                    };
                    match &event {
                        SplitPeripheralEvent::KeyBatch {
                            seq,
                            pressed_mask,
                            edges,
                        } => {
                            let gap = expected.is_some_and(|want| want != *seq);
                            expected = Some(seq.wrapping_add(1));
                            let count = edges.len() as u32;
                            diag::update(|d| {
                                d.split_batches_rx = d.split_batches_rx.saturating_add(1);
                                d.split_events_rx = d.split_events_rx.saturating_add(count);
                            });
                            if gap {
                                diag::split(id, |s| s.seq_gaps = s.seq_gaps.saturating_add(1));
                            }
                            let out = reconcile_key_batch(&mut held, gap, *pressed_mask, edges);
                            for chunk in key_batches(&out) {
                                let edges = Vec::from_slice(chunk).unwrap_or_default();
                                let batch = SplitPeripheralEvent::KeyBatch {
                                    seq: *seq,
                                    pressed_mask: *pressed_mask,
                                    edges,
                                };
                                bus::EVENTS.send(Event::Remote(id, batch)).await;
                            }
                            continue;
                        }
                        SplitPeripheralEvent::KeyEvent { .. } => diag::update(|d| {
                            d.split_events_rx = d.split_events_rx.saturating_add(1);
                        }),
                        _ => {}
                    }
                    bus::EVENTS.send(Event::Remote(id, event)).await;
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
                let dbm = tx_rx.get().await;
                set_tx_power(stack, conn.handle().raw(), dbm).await;
                let mut subrate = Subrate::new(id, pace_rx.get().await);
                loop {
                    let wait = subrate.step(stack, conn).await;
                    let pause = async {
                        match wait {
                            Some(pause) => Timer::after(pause).await,
                            None => core::future::pending().await,
                        }
                    };
                    match select4(tx_rx.changed(), pace_rx.changed(), subrated.wait(), pause).await
                    {
                        Either4::First(dbm) => {
                            set_tx_power(stack, conn.handle().raw(), dbm).await;
                        }
                        Either4::Second(pace) => subrate.want(pace),
                        // Converged or not, `step` checks what the link has.
                        Either4::Third(()) | Either4::Fourth(()) => {}
                    }
                }
            };
            select3(inbound, outbound, control).await;
            Some(())
        };
        select(client.task(), work).await;
        Some(())
    };
    let session = async {
        session.await;
        while checking.get() {
            checked.wait().await;
        }
    };

    select(events, session).await;
    diag::split_down(id);
    if up.get() {
        bus::EVENTS.send(Event::Split(id, false)).await;
    }
    up.get()
}

/// Arguments of an `LE Subrate Request` for `factor` on a link with the
/// given connection interval and peripheral latency:
/// `(factor, continuation, latency, supervision_ms)`.
///
/// The factor is limited so that factor x (latency + 1) stays within 500 and
/// two subrated latency windows fit in the longest supervision timeout,
/// both computed in microseconds so a fractional interval cannot round the
/// bound up. Up to three events follow each one with traffic, so a burst of
/// key edges is not spread over subrated events. The supervision timeout
/// allows three subrated latency windows, so one lost event does not drop
/// the link.
pub const fn subrate_args(interval_us: u32, factor: u16, latency: u16) -> (u16, u16, u16, u32) {
    let span = latency as u64 + 1;
    let interval_us = if interval_us < 1 {
        1
    } else {
        interval_us as u64
    };
    let mut limit = MAX_SUBRATE_SPAN as u64 / span;
    // 2 x interval x factor x span < 32 s.
    let fit = (MAX_SUPERVISION_MS as u64 * 1_000 - 1) / (2 * interval_us * span);
    if fit < limit {
        limit = fit;
    }
    let limit = if limit < 1 { 1 } else { limit as u16 };
    let f = if factor < 1 {
        1
    } else if factor > limit {
        limit
    } else {
        factor
    };
    let continuation = if f - 1 < 3 { f - 1 } else { 3 };
    let mut supervision = 3 * interval_us * f as u64 * span / 1_000;
    if supervision < MIN_SUBRATED_SUPERVISION_MS as u64 {
        supervision = MIN_SUBRATED_SUPERVISION_MS as u64;
    }
    if supervision > MAX_SUPERVISION_MS as u64 {
        supervision = MAX_SUPERVISION_MS as u64;
    }
    (f, continuation, latency, supervision as u32)
}

fn count_retry(slot: u8) {
    diag::split(slot, |s| {
        s.subrate_retries = s.subrate_retries.saturating_add(1)
    });
}

/// Drives a link's subrate factor and peripheral latency to the
/// coordinator's wish and keeps them there. A request is only a proposal: the
/// peer may take its time, refuse, or the controller may be busy with another
/// procedure, so every outcome is checked against what the link reports, and
/// a request still in flight is never mistaken for convergence.
struct Subrate {
    /// Split slot, for diagnostics.
    slot: u8,
    /// The pace the coordinator wants.
    desired: SplitPace,
    /// The factor and latency last requested, and when they should have been
    /// realized.
    in_flight: Option<((u16, u16), Instant)>,
    /// What the link ran at when that was requested.
    before: (u16, u16),
    /// A target, and the lower latency the link settled on for it.
    granted: Option<((u16, u16), (u16, u16))>,
    /// Which [`SplitPace::attempt`] of `desired` is being tried.
    tier: u8,
    /// Requests at the current tier without reaching it.
    attempts: u8,
    /// Consecutive requests turned down as busy.
    busy: u8,
    /// Every tier failed for a factor above 1; left alone until the wish
    /// changes. Never set for factor 1, which the keyboard needs to wake.
    exhausted: bool,
    /// The peer does not support subrating.
    unsupported: bool,
}

impl Subrate {
    fn new(slot: u8, desired: SplitPace) -> Self {
        Self {
            slot,
            desired,
            in_flight: None,
            before: (1, SPLIT_LATENCY),
            granted: None,
            tier: 0,
            attempts: 0,
            busy: 0,
            exhausted: false,
            unsupported: false,
        }
    }

    fn want(&mut self, pace: SplitPace) {
        if pace != self.desired {
            self.desired = pace;
            self.tier = 0;
            self.attempts = 0;
            self.exhausted = false;
        }
    }

    /// The arguments for the current tier, on a link with the given interval.
    fn args(&self, interval_us: u32) -> (u16, u16, u16, u32) {
        let (factor, latency) = self
            .desired
            .attempt(self.tier)
            .unwrap_or((self.desired.fallback, 0));
        subrate_args(interval_us, factor, latency)
    }

    /// Whether there is another tier, having moved on to it.
    fn next_tier(&mut self) -> bool {
        let more = self.desired.attempt(self.tier + 1).is_some();
        if more {
            self.tier += 1;
            self.attempts = 0;
        }
        more
    }

    /// Requests the desired pace unless the link has it and nothing else
    /// is in flight. Returns how long to wait before checking again, or `None`
    /// once there is nothing left to do until a wish or link change.
    async fn step(&mut self, stack: &BleStack<'_>, conn: &Conn<'_>) -> Option<Duration> {
        if self.unsupported || self.exhausted {
            return None;
        }
        // The link may run at a longer interval than was asked for.
        let params = conn.params();
        let interval = params.conn_interval.max(split_interval());
        let interval_us = interval.as_micros() as u32;
        let current = (
            conn.subrating_params().map_or(1, |p| p.subrate_factor),
            params.peripheral_latency,
        );
        let mut args = self.args(interval_us);
        let target = (args.0, args.2);
        // Kept until a new request is accepted: a request the controller
        // turns down as busy leaves the old one in flight.
        let earlier = self.in_flight;
        if let Some((requested, due)) = earlier {
            let now = Instant::now();
            if requested == target && current == requested {
                // Confirmed by the link.
                self.in_flight = None;
                self.attempts = 0;
                return None;
            }
            if requested == target && now < due {
                return Some(due - now);
            }
            if requested == target && pace_granted(target, self.before, current) {
                self.granted = Some((target, current));
                self.in_flight = None;
                self.attempts = 0;
                return None;
            }
            if requested == target {
                // Accepted, but never realized within its bound.
                count_retry(self.slot);
            }
            // Otherwise the wish changed under it: ask for the new pace
            // now, rather than waiting for the old one to land.
        } else if current == target || self.granted == Some((target, current)) {
            self.attempts = 0;
            return None;
        }
        if self.attempts >= TIER_ATTEMPTS {
            if self.next_tier() {
                args = self.args(interval_us);
            } else if args.0 > 1 {
                self.exhausted = true;
                return None;
            } else {
                // Factor 1 is never given up on; it is retried slowly.
                self.attempts = 0;
                return Some(MAX_SUBRATE_BACKOFF);
            }
        }
        let (factor, continuation, latency, supervision) = args;
        let result = stack
            .async_command(LeSubrateRequest::new(
                conn.handle(),
                factor,
                factor,
                latency,
                continuation,
                bt_hci::param::Duration::from_millis(supervision),
            ))
            .await;
        // The procedure takes a few subrated events at the larger of the
        // old and new paces, counting those the peer may skip.
        let span = |(factor, latency)| u32::from(factor) * (u32::from(latency) + 1);
        let slowest = span((factor, latency)).max(span(current));
        let settle = interval * 3 * slowest + SUBRATE_SETTLE_MARGIN;
        match result {
            Ok(()) => {
                self.in_flight = Some(((factor, latency), Instant::now() + settle));
                self.before = current;
                self.attempts = self.attempts.saturating_add(1);
                self.busy = 0;
                Some(settle)
            }
            Err(BleHostError::BleHost(trouble_host::Error::Hci(e))) => {
                count_retry(self.slot);
                if e == bt_hci::param::Error::UNSUPPORTED_REMOTE_FEATURE {
                    self.unsupported = true;
                    return None;
                }
                if e == bt_hci::param::Error::CMD_DISALLOWED && self.busy < SUBRATE_BUSY_LIMIT {
                    // An earlier procedure is still running; not a refusal.
                    // Whatever was in flight stays so, and is not taken
                    // for convergence while this is retried.
                    self.busy += 1;
                    self.in_flight = earlier.map(|(requested, _)| (requested, Instant::now()));
                    return Some(SUBRATE_BUSY_RETRY);
                }
                self.busy = 0;
                self.in_flight = None;
                let refused = e == bt_hci::param::Error::INVALID_HCI_PARAMETERS
                    || e == bt_hci::param::Error::UNSUPPORTED
                    || e == bt_hci::param::Error::UNSUPPORTED_LMP_LL_PARAMETER_VALUE;
                if refused && self.next_tier() {
                    return Some(Duration::from_ticks(0));
                }
                self.attempts = self.attempts.saturating_add(1);
                Some(self.backoff(settle))
            }
            Err(_) => {
                self.in_flight = None;
                self.retried();
                Some(self.backoff(settle))
            }
        }
    }

    fn retried(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
        count_retry(self.slot);
    }

    /// Doubles with every consecutive failure, up to a bound.
    fn backoff(&self, base: Duration) -> Duration {
        (base * (1u32 << self.attempts.min(6))).min(MAX_SUBRATE_BACKOFF)
    }
}
