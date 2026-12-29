//! Wire protocol shared by the Wren firmware, the pure `wren-core` engine and
//! the WebHID / WebBluetooth configurator.
//!
//! This crate is the Rust half of `docs/protocol.md`. Everything here is
//! `no_std`, allocation-free and free of hardware dependencies:
//!
//! - [`constants`]: protocol version, table capacities and USB identifiers.
//! - [`uuid`]: the Wren BLE GATT service and characteristic UUIDs.
//! - [`KeyCode`] / [`Modifiers`]: key and modifier encodings.
//! - [`Action`], [`HoldTapProfile`], [`ComboDef`], [`PowerPolicy`], ...: the
//!   dynamic configuration schema.
//! - [`DisplaySettings`]: the saved settings of the dongle's screen.
//! - [`RpcRequest`] / [`RpcResponse`]: configurator RPC messages.
//! - [`SplitPeripheralEvent`] / [`SplitCentralCommand`]: split link PDUs.
//! - [`framing`]: the 4-byte chunk header transport shared by USB Raw HID and
//!   BLE GATT.
//! - [`codec`]: strict `postcard` encode / decode helpers.
//!
//! # Wire compatibility
//!
//! Every payload is `postcard`-encoded, so struct field order and enum variant
//! order are part of the wire format. Reordering, inserting or removing a field
//! or variant is a breaking change that must bump [`PROTOCOL_VERSION`] and
//! update `docs/protocol.md` and `web/src/protocol` in the same change. The
//! golden byte-vector tests in `tests/golden.rs` pin the encoding.
//!
//! Appending a variant after the last one of an enum keeps every existing
//! encoding valid, so stored configs still decode. Decoders built before the
//! variant existed reject its discriminant.

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(test)]
extern crate std;

pub mod action;
pub mod codec;
pub mod constants;
pub mod device;
pub mod display;
pub mod framing;
pub mod keycode;
pub mod modifiers;
pub mod power;
pub mod rpc;
pub mod split;
pub mod uuid;

/// Re-export of the `heapless` version used by the wire types, so dependants
/// name the same `Vec` type.
pub use heapless;

pub use action::{Action, ComboDef, ComboKeys, HoldTapFlavor, HoldTapProfile};
pub use codec::{
    CodecError, decode_rpc_request, decode_rpc_response, decode_split_command, decode_split_event,
    encode_rpc_request, encode_rpc_response, encode_split_command, encode_split_event,
};
pub use constants::*;
pub use device::{
    BATTERY_UNKNOWN, BlePhy, Component, Components, DeviceInfo, DirectedOutcome, HostLinkDiag,
    LinkDiagnostics, LiveStatus, ParamTuneState, ReconnectDiagnostics, ReconnectPath,
    SplitLinkDiag,
};
pub use display::{DisplaySettings, HOST_NAME_LEN, HOST_PLACES, LAYER_NAME_LEN};
pub use framing::{
    CHUNK_HEADER_SIZE, Chunk, ChunkHeader, Chunks, FrameError, FrameReassembler, HidReports,
    MAX_CHUNKS, encode_chunks, encode_hid_reports,
};
pub use keycode::KeyCode;
pub use modifiers::Modifiers;
pub use power::{DonglePower, OutputMode, PowerPolicy, PowerState};
pub use rpc::{LayerKeys, RpcError, RpcRequest, RpcResponse};
pub use split::{
    MAX_RECONCILED_EDGES, SplitCentralCommand, SplitKeyEdge, SplitPeripheralEvent, key_batches,
    pressed_bit, reconcile_key_batch,
};
