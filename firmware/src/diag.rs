//! Live link, queue and power diagnostics for `RpcRequest::GetDiagnostics`,
//! and the boot's reconnect timings for `RpcRequest::GetReconnectDiagnostics`.
//!
//! Every producer runs on the thread-mode executor, so one blocking mutex
//! around a plain [`LinkDiagnostics`] is enough: no atomics, no allocation,
//! and a snapshot is a copy. Nothing here wakes anything up; values are only
//! written when the event they describe happens.

use core::cell::RefCell;
use embassy_sync::blocking_mutex::{Mutex, raw::ThreadModeRawMutex};
use trouble_host::prelude::PhyKind;
use wren_protocol::{
    BlePhy, DirectedOutcome, HostLinkDiag, LinkDiagnostics, ParamTuneState, ReconnectDiagnostics,
    ReconnectPath, SplitLinkDiag,
};

const HOST: HostLinkDiag = HostLinkDiag {
    connected: false,
    conn_interval_us: 0,
    peripheral_latency: 0,
    supervision_timeout_ms: 0,
    tx_phy: BlePhy::Unknown,
    rx_phy: BlePhy::Unknown,
    att_mtu: 0,
    tune_state: ParamTuneState::Idle,
    tune_rung: 0,
};

const SPLIT: SplitLinkDiag = SplitLinkDiag {
    connected: false,
    conn_interval_us: 0,
    peripheral_latency: 0,
    supervision_timeout_ms: 0,
    subrate_factor: 0,
    subrate_continuation: 0,
    tx_phy: BlePhy::Unknown,
    rx_phy: BlePhy::Unknown,
    att_mtu: 0,
    subrate_retries: 0,
    seq_gaps: 0,
};

/// The wire snapshot plus one split record per dongle satellite slot, so a
/// link dropping in one slot cannot clobber the other's record. Halves with
/// one split link only use slot 0.
struct State {
    diag: LinkDiagnostics,
    splits: [SplitLinkDiag; 2],
}

static DIAG: Mutex<ThreadModeRawMutex, RefCell<State>> = Mutex::new(RefCell::new(State {
    splits: [SPLIT; 2],
    diag: LinkDiagnostics {
        active_slot: 0,
        hosts: [HOST; 4],
        split: SPLIT,
        hid_queue_peak: 0,
        hid_queue_drops: 0,
        hid_reports_sent: 0,
        ble_notify_errors: 0,
        max_notify_us: 0,
        split_events_rx: 0,
        split_batches_rx: 0,
        active_ms: 0,
        short_idle_ms: 0,
        deep_idle_ms: 0,
        matrix_wakes: 0,
    },
}));

pub fn update<R>(f: impl FnOnce(&mut LinkDiagnostics) -> R) -> R {
    DIAG.lock(|cell| f(&mut cell.borrow_mut().diag))
}

/// The snapshot reports split slot 0 while it is connected, else slot 1:
/// on the dongle, the second satellite when the first is away.
pub fn snapshot() -> LinkDiagnostics {
    DIAG.lock(|cell| {
        let state = cell.borrow();
        let mut diag = state.diag;
        diag.split = if state.splits[0].connected || !state.splits[1].connected {
            state.splits[0]
        } else {
            state.splits[1]
        };
        diag
    })
}

/// Updates host slot `slot`; out-of-range slots are ignored.
pub fn host(slot: u8, f: impl FnOnce(&mut HostLinkDiag)) {
    update(|d| {
        if let Some(host) = d.hosts.get_mut(usize::from(slot)) {
            f(host);
        }
    });
}

/// Resets host slot `slot` to its disconnected state.
pub fn host_down(slot: u8) {
    host(slot, |h| *h = HOST);
}

/// Updates split slot `slot`; out-of-range slots are ignored.
pub fn split(slot: u8, f: impl FnOnce(&mut SplitLinkDiag)) {
    DIAG.lock(|cell| {
        if let Some(split) = cell.borrow_mut().splits.get_mut(usize::from(slot)) {
            f(split);
        }
    });
}

/// Marks split slot `slot` down; counters that span links are kept.
pub fn split_down(slot: u8) {
    split(slot, |s| {
        *s = SplitLinkDiag {
            subrate_retries: s.subrate_retries,
            seq_gaps: s.seq_gaps,
            ..SPLIT
        }
    });
}

pub fn phy(kind: PhyKind) -> BlePhy {
    match kind {
        PhyKind::Le1M => BlePhy::Le1M,
        PhyKind::Le2M => BlePhy::Le2M,
        PhyKind::LeCoded | PhyKind::LeCodedS2 => BlePhy::LeCoded,
    }
}

/// Records a queue depth `len` and whether a report had to be dropped.
pub fn hid_queue(len: usize, dropped: bool) {
    update(|d| {
        d.hid_queue_peak = d.hid_queue_peak.max(u16::try_from(len).unwrap_or(u16::MAX));
        if dropped {
            d.hid_queue_drops = d.hid_queue_drops.saturating_add(1);
        }
    });
}

pub fn matrix_wake() {
    update(|d| d.matrix_wakes = d.matrix_wakes.saturating_add(1));
}

static RECONNECT: Mutex<ThreadModeRawMutex, RefCell<ReconnectDiagnostics>> =
    Mutex::new(RefCell::new(ReconnectDiagnostics {
        woke_from_off: false,
        burst: false,
        directed: DirectedOutcome::NotAttempted,
        adv_start_ms: 0,
        connect_ms: 0,
        trusted_ms: 0,
        path: ReconnectPath::None,
        slot: 0,
    }));

fn reconnect(f: impl FnOnce(&mut ReconnectDiagnostics, u32)) {
    // At least 1, since 0 is "not yet".
    let ms = u32::try_from(embassy_time::Instant::now().as_millis())
        .unwrap_or(u32::MAX)
        .max(1);
    RECONNECT.lock(|cell| f(&mut cell.borrow_mut(), ms));
}

/// The boot's reconnect timings so far.
pub fn reconnect_snapshot() -> ReconnectDiagnostics {
    let mut diag = RECONNECT.lock(|cell| *cell.borrow());
    diag.woke_from_off = crate::panic::woke_from_off();
    diag
}

/// Host advertising started, at the burst interval if `burst`.
pub fn host_advertising(burst: bool) {
    reconnect(|r, ms| {
        if r.adv_start_ms == 0 {
            r.adv_start_ms = ms;
        }
        r.burst |= burst;
    });
}

/// The boot's first directed advertisement ended with `outcome`.
pub fn host_directed(outcome: DirectedOutcome) {
    reconnect(|r, _| {
        if r.directed == DirectedOutcome::NotAttempted {
            r.directed = outcome;
        }
    });
}

/// A host link was accepted for profile `slot` via `path`.
pub fn host_connected(slot: u8, path: ReconnectPath) {
    reconnect(|r, ms| {
        if r.connect_ms == 0 {
            r.connect_ms = ms;
            r.path = path;
            r.slot = slot;
        }
    });
}

/// A host link became trusted: encrypted with its profile's bond, or paired.
pub fn host_trusted() {
    reconnect(|r, ms| {
        if r.trusted_ms == 0 {
            r.trusted_ms = ms;
        }
    });
}
