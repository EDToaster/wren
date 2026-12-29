//! Pure keyboard engine of the Wren firmware.
//!
//! Everything in this crate is `no_std`, allocation-free, free of `unsafe`
//! and free of hardware dependencies. Every state machine is deterministic
//! and tickless: it is driven by explicit `now_ms` timestamps and reports the
//! next instant it needs to run through a `next_deadline_ms` method, so the
//! firmware can sleep on interrupts and one-shot timers instead of polling.
//!
//! - [`computer`]: [`KeyTarget`], which follows the computer that gets the
//!   keys and lets go of the keys held when it changes.
//! - [`config`]: [`DynamicConfig`], the runtime-editable keymap, hold-tap
//!   profiles, combos and power policy, with validation and flash
//!   serialization.
//! - [`corne`]: the factory Corne 42-key layout and [`CorneMatrixMap`].
//! - [`debounce`]: [`Debouncer`], an eager-press / deferred-release matrix
//!   debouncer.
//! - [`hid`]: the USB and BLE HID report descriptors and report IDs those
//!   reports are sent with.
//! - [`keymap`]: [`KeymapEngine`], which turns debounced key events into HID
//!   reports: layers, chorded keys, ZMK-style bilateral hold-taps and combos.
//! - [`power`]: [`PowerManager`], the tiered idle / coordinated sleep state
//!   machine with bounded scan and advertising backoff.
//! - [`reconnect`]: whether a bonded BLE host is worth a directed
//!   advertisement.
//! - [`rpc_handler`]: [`handle_rpc_request`], which applies configurator RPC
//!   requests to a [`DynamicConfig`].
//! - [`split_link`]: when to retry the link between the halves.
//!
//! # Firmware integration sketch
//!
//! ```text
//! matrix scan --> Debouncer::update --> CorneMatrixMap::key_index
//!                                              |
//!       split KeyEvent { row, col } -----------+
//!                                              v
//!                         KeymapEngine::handle_key_event / tick
//!                                              |
//!                 EngineOutputs { reports, system_events, .. }
//!                                              |
//!        PowerManager::on_activity ... --> PowerCommand (radio, MCU)
//! ```

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(test)]
extern crate std;

pub mod computer;
pub mod config;
pub mod corne;
pub mod debounce;
pub mod hid;
pub mod keymap;
pub mod pairing;
pub mod power;
pub mod profile;
pub mod reconnect;
pub mod rpc_handler;
pub mod satellite;
pub mod split_link;

/// Re-export of the wire protocol crate the engine is built on.
pub use wren_protocol as protocol;

pub use computer::{Computer, KeyTarget};
pub use config::{ConfigError, DynamicConfig, Layers};
pub use corne::{CorneMatrixMap, SplitHalf};
pub use debounce::{DebounceEvent, DebounceEvents, Debouncer};
pub use keymap::{EngineOutputs, HidReport, KeymapEngine, ReportKind, ReportsEnabled, SystemEvent};
pub use pairing::{
    Admission, BondVerdict, OpenWindow, PAIRING_WINDOW_MS, PairingWindow, bond_admits,
    bond_verdict, slot_open, unconfirmed_verdict,
};
pub use power::{
    ActiveTransport, AdvMode, PowerCommand, PowerCommands, PowerManager, PowerResidency, PowerRole,
    ScanMode, resolve_output_target, sleep_ack_grace_ms,
};
pub use profile::ProfileChoice;
pub use rpc_handler::{
    RpcRuntimeState, RpcSideEffect, encode_response_or_error, handle_rpc_payload,
    handle_rpc_request,
};
pub use satellite::{
    MAX_SUBRATE_SPAN, SPLIT_LATENCY, SatellitePower, Search, SplitPace, pace_granted,
};
