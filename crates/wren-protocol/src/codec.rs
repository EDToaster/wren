//! Strict `postcard` encode / decode helpers for every wire message.
//!
//! Encoding writes into a caller-provided buffer and returns the used prefix.
//! Decoding is strict: the input must contain exactly one message, so bytes
//! left over after the message are an error rather than being ignored.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::rpc::{RpcRequest, RpcResponse};
use crate::split::{SplitCentralCommand, SplitPeripheralEvent};

/// Why a message could not be encoded or decoded.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CodecError {
    /// The output buffer is too small for the encoded message.
    BufferTooSmall,
    /// The input ended before the message was complete.
    UnexpectedEnd,
    /// The input has bytes left over after a complete message.
    TrailingBytes,
    /// The input is not a valid encoding: unknown enum discriminant, invalid
    /// `bool`, over-long varint or a list longer than its capacity.
    Malformed,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BufferTooSmall => "output buffer too small",
            Self::UnexpectedEnd => "input ended before the message was complete",
            Self::TrailingBytes => "input has trailing bytes after the message",
            Self::Malformed => "input is not a valid message",
        })
    }
}

impl core::error::Error for CodecError {}

impl From<postcard::Error> for CodecError {
    fn from(error: postcard::Error) -> Self {
        match error {
            postcard::Error::SerializeBufferFull => Self::BufferTooSmall,
            postcard::Error::DeserializeUnexpectedEnd => Self::UnexpectedEnd,
            _ => Self::Malformed,
        }
    }
}

/// Encodes any wire type into `buf` and returns the encoded prefix.
pub fn encode<'a, T>(value: &T, buf: &'a mut [u8]) -> Result<&'a mut [u8], CodecError>
where
    T: Serialize + ?Sized,
{
    Ok(postcard::to_slice(value, buf)?)
}

/// Decodes any wire type from `bytes`, which must hold exactly one message.
pub fn decode<'a, T>(bytes: &'a [u8]) -> Result<T, CodecError>
where
    T: Deserialize<'a>,
{
    let (value, rest) = postcard::take_from_bytes(bytes)?;
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(CodecError::TrailingBytes)
    }
}

/// Encodes an [`RpcRequest`]. A buffer of
/// [`MAX_RPC_PAYLOAD`](crate::constants::MAX_RPC_PAYLOAD) bytes always fits.
pub fn encode_rpc_request<'a>(
    request: &RpcRequest,
    buf: &'a mut [u8],
) -> Result<&'a mut [u8], CodecError> {
    encode(request, buf)
}

/// Decodes an [`RpcRequest`] from a reassembled payload.
pub fn decode_rpc_request(bytes: &[u8]) -> Result<RpcRequest, CodecError> {
    decode(bytes)
}

/// Encodes an [`RpcResponse`].
///
/// Returns [`CodecError::BufferTooSmall`] if the response does not fit; a
/// [`RpcResponse::Layer`] with many multi-byte actions can exceed
/// [`MAX_RPC_PAYLOAD`](crate::constants::MAX_RPC_PAYLOAD).
pub fn encode_rpc_response<'a>(
    response: &RpcResponse,
    buf: &'a mut [u8],
) -> Result<&'a mut [u8], CodecError> {
    encode(response, buf)
}

/// Decodes an [`RpcResponse`] from a reassembled payload.
pub fn decode_rpc_response(bytes: &[u8]) -> Result<RpcResponse, CodecError> {
    decode(bytes)
}

/// Encodes a [`SplitPeripheralEvent`]. A buffer of
/// [`SplitPeripheralEvent::MAX_ENCODED_LEN`] bytes always fits.
pub fn encode_split_event<'a>(
    event: &SplitPeripheralEvent,
    buf: &'a mut [u8],
) -> Result<&'a mut [u8], CodecError> {
    encode(event, buf)
}

/// Decodes a [`SplitPeripheralEvent`] from a split notification.
pub fn decode_split_event(bytes: &[u8]) -> Result<SplitPeripheralEvent, CodecError> {
    decode(bytes)
}

/// Encodes a [`SplitCentralCommand`]. A buffer of
/// [`SplitCentralCommand::MAX_ENCODED_LEN`] bytes always fits.
pub fn encode_split_command<'a>(
    command: &SplitCentralCommand,
    buf: &'a mut [u8],
) -> Result<&'a mut [u8], CodecError> {
    encode(command, buf)
}

/// Decodes a [`SplitCentralCommand`] from a split write.
pub fn decode_split_command(bytes: &[u8]) -> Result<SplitCentralCommand, CodecError> {
    decode(bytes)
}
