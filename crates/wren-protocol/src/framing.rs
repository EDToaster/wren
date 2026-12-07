//! Chunked transport framing shared by USB Raw HID and BLE GATT.
//!
//! A `postcard`-encoded RPC message is split into chunks, each starting with
//! the same 4-byte [`ChunkHeader`]:
//!
//! ```text
//! Byte 0: msg_id       caller correlation ID echoed in the response
//! Byte 1: seq          0-based chunk index (0..total_chunks - 1)
//! Byte 2: total_chunks total chunks in this message (1..=16)
//! Byte 3: payload_len  valid payload bytes in this chunk (0..=mtu - 4)
//! Byte 4..: payload_len bytes of the message
//! ```
//!
//! - USB Raw HID: `mtu` is [`USB_RAW_HID_REPORT_SIZE`] (64) and every report
//!   is zero-padded to exactly 64 bytes. Use [`hid_reports`] or
//!   [`encode_hid_reports`].
//! - BLE GATT: `mtu` is [`ble_chunk_size`]`(att_mtu)` and chunks are sent at
//!   their natural length. Use [`chunks`] or [`encode_chunks`].
//!
//! The receiver feeds every chunk to a [`FrameReassembler`], which ignores
//! bytes after `payload_len` and therefore accepts both forms.
//!
//! A message can span at most [`MAX_CHUNKS`] chunks, so the largest message a
//! transport can carry is [`max_message_len`]`(mtu)`: 960 bytes over Raw HID,
//! but only 256 bytes at the default 23-byte ATT MTU. A BLE link needs an ATT
//! MTU of at least [`BLE_MIN_ATT_MTU_FOR_MAX_RPC_PAYLOAD`] to carry a full
//! [`MAX_RPC_PAYLOAD`] message.
//!
//! Nothing in this module allocates.

use core::fmt;
use core::iter::FusedIterator;

use crate::constants::{MAX_RPC_PAYLOAD, USB_RAW_HID_REPORT_SIZE};

/// Size of the [`ChunkHeader`] at the start of every chunk, in bytes.
pub const CHUNK_HEADER_SIZE: usize = 4;

/// Most chunks a single message may span.
pub const MAX_CHUNKS: usize = 16;

/// Most payload bytes one chunk can carry, limited by the `u8` `payload_len`.
pub const MAX_CHUNK_PAYLOAD: usize = u8::MAX as usize;

/// Largest possible chunk: header plus [`MAX_CHUNK_PAYLOAD`].
pub const MAX_CHUNK_SIZE: usize = CHUNK_HEADER_SIZE + MAX_CHUNK_PAYLOAD;

/// Payload bytes carried by one 64-byte USB Raw HID report.
pub const HID_CHUNK_PAYLOAD: usize = USB_RAW_HID_REPORT_SIZE - CHUNK_HEADER_SIZE;

/// ATT opcode and handle bytes that precede the value in a write or
/// notification.
pub const BLE_ATT_HEADER_SIZE: usize = 3;

/// Largest BLE chunk, reached at the maximum data length (ATT MTU 247).
pub const BLE_MAX_CHUNK_SIZE: usize = 244;

/// ATT MTU of a BLE link before any MTU exchange.
pub const BLE_DEFAULT_ATT_MTU: usize = 23;

/// Smallest ATT MTU whose chunks can carry a [`MAX_RPC_PAYLOAD`] message.
pub const BLE_MIN_ATT_MTU_FOR_MAX_RPC_PAYLOAD: usize =
    MAX_RPC_PAYLOAD.div_ceil(MAX_CHUNKS) + CHUNK_HEADER_SIZE + BLE_ATT_HEADER_SIZE;

/// Chunk size (`mtu`) for a BLE link: `min(att_mtu - 3, 244)`.
pub const fn ble_chunk_size(att_mtu: usize) -> usize {
    let size = att_mtu.saturating_sub(BLE_ATT_HEADER_SIZE);
    if size > BLE_MAX_CHUNK_SIZE {
        BLE_MAX_CHUNK_SIZE
    } else {
        size
    }
}

/// Why a message could not be split into chunks or reassembled from them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FrameError {
    /// Encoding: `mtu` leaves no room for payload after the header.
    MtuTooSmall,
    /// Encoding: the message needs more than [`MAX_CHUNKS`] chunks at this
    /// `mtu`.
    MessageTooLarge,
    /// Encoding: the output buffer cannot hold the chunk.
    BufferTooSmall,
    /// Decoding: the chunk is shorter than the 4-byte header.
    ChunkTooShort,
    /// Decoding: `payload_len` claims more bytes than the chunk contains.
    PayloadTruncated,
    /// Decoding: `total_chunks` is `0` or greater than [`MAX_CHUNKS`].
    InvalidTotalChunks,
    /// Decoding: `seq` is not below `total_chunks`.
    SeqOutOfRange,
    /// Decoding: the chunk is not the next one of the message in progress.
    /// `expected` is `0` when no message is in progress or the chunk belongs
    /// to a different `msg_id`.
    UnexpectedSeq {
        /// The `seq` the reassembler was waiting for.
        expected: u8,
        /// The `seq` that arrived.
        got: u8,
    },
    /// Decoding: `total_chunks` changed in the middle of a message.
    TotalChunksMismatch {
        /// `total_chunks` announced by the first chunk.
        expected: u8,
        /// `total_chunks` of the offending chunk.
        got: u8,
    },
    /// Decoding: the reassembled message exceeds the reassembler's capacity.
    PayloadOverflow,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MtuTooSmall => f.write_str("mtu leaves no room for payload"),
            Self::MessageTooLarge => f.write_str("message needs more than 16 chunks"),
            Self::BufferTooSmall => f.write_str("output buffer too small for chunk"),
            Self::ChunkTooShort => f.write_str("chunk shorter than its header"),
            Self::PayloadTruncated => f.write_str("payload_len exceeds the chunk"),
            Self::InvalidTotalChunks => f.write_str("total_chunks outside 1..=16"),
            Self::SeqOutOfRange => f.write_str("seq not below total_chunks"),
            Self::UnexpectedSeq { expected, got } => {
                write!(f, "expected chunk seq {expected}, got {got}")
            }
            Self::TotalChunksMismatch { expected, got } => {
                write!(f, "total_chunks changed from {expected} to {got}")
            }
            Self::PayloadOverflow => f.write_str("reassembled message exceeds capacity"),
        }
    }
}

impl core::error::Error for FrameError {}

/// The 4-byte header at the start of every chunk.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ChunkHeader {
    /// Caller correlation ID, echoed in the response.
    pub msg_id: u8,
    /// 0-based index of this chunk.
    pub seq: u8,
    /// Total chunks in the message, `1..=16`.
    pub total_chunks: u8,
    /// Valid payload bytes following the header.
    pub payload_len: u8,
}

impl ChunkHeader {
    /// The header in wire order.
    pub const fn to_bytes(&self) -> [u8; CHUNK_HEADER_SIZE] {
        [self.msg_id, self.seq, self.total_chunks, self.payload_len]
    }

    /// Reads a header from wire order without validating it. Use
    /// [`ChunkHeader::parse`] for untrusted input.
    pub const fn from_bytes(bytes: [u8; CHUNK_HEADER_SIZE]) -> Self {
        Self {
            msg_id: bytes[0],
            seq: bytes[1],
            total_chunks: bytes[2],
            payload_len: bytes[3],
        }
    }

    /// `true` if this is the final chunk of its message.
    pub const fn is_last(&self) -> bool {
        self.seq as usize + 1 == self.total_chunks as usize
    }

    /// Validates a received chunk and splits it into header and payload.
    ///
    /// Bytes after `payload_len`, such as USB Raw HID zero padding, are
    /// ignored.
    pub fn parse(chunk: &[u8]) -> Result<(Self, &[u8]), FrameError> {
        let (header_bytes, body) = chunk
            .split_first_chunk::<CHUNK_HEADER_SIZE>()
            .ok_or(FrameError::ChunkTooShort)?;
        let header = Self::from_bytes(*header_bytes);
        if header.total_chunks == 0 || header.total_chunks as usize > MAX_CHUNKS {
            return Err(FrameError::InvalidTotalChunks);
        }
        if header.seq >= header.total_chunks {
            return Err(FrameError::SeqOutOfRange);
        }
        let payload = body
            .get(..header.payload_len as usize)
            .ok_or(FrameError::PayloadTruncated)?;
        Ok((header, payload))
    }
}

/// Payload bytes each chunk can carry at `mtu`.
pub const fn max_chunk_payload(mtu: usize) -> Result<usize, FrameError> {
    if mtu <= CHUNK_HEADER_SIZE {
        return Err(FrameError::MtuTooSmall);
    }
    let room = mtu - CHUNK_HEADER_SIZE;
    if room > MAX_CHUNK_PAYLOAD {
        Ok(MAX_CHUNK_PAYLOAD)
    } else {
        Ok(room)
    }
}

/// Largest message that fits in [`MAX_CHUNKS`] chunks at `mtu`.
pub const fn max_message_len(mtu: usize) -> Result<usize, FrameError> {
    match max_chunk_payload(mtu) {
        Ok(per_chunk) => Ok(per_chunk * MAX_CHUNKS),
        Err(error) => Err(error),
    }
}

/// Number of chunks needed for a `payload_len`-byte message at `mtu`.
///
/// An empty message still takes one chunk.
pub const fn chunk_count(payload_len: usize, mtu: usize) -> Result<usize, FrameError> {
    let per_chunk = match max_chunk_payload(mtu) {
        Ok(per_chunk) => per_chunk,
        Err(error) => return Err(error),
    };
    let count = if payload_len == 0 {
        1
    } else {
        payload_len.div_ceil(per_chunk)
    };
    if count > MAX_CHUNKS {
        Err(FrameError::MessageTooLarge)
    } else {
        Ok(count)
    }
}

/// One chunk of a message: its header and the payload slice it carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chunk<'a> {
    /// Header describing this chunk.
    pub header: ChunkHeader,
    /// Payload bytes; `header.payload_len` long.
    pub payload: &'a [u8],
}

impl Chunk<'_> {
    /// Length of the chunk on the wire, without padding.
    pub const fn encoded_len(&self) -> usize {
        CHUNK_HEADER_SIZE + self.payload.len()
    }

    /// Writes header and payload to the start of `out` and returns the number
    /// of bytes written. The rest of `out` is left untouched.
    pub fn write_to(&self, out: &mut [u8]) -> Result<usize, FrameError> {
        let len = self.encoded_len();
        let dest = out.get_mut(..len).ok_or(FrameError::BufferTooSmall)?;
        let (header, payload) = dest.split_at_mut(CHUNK_HEADER_SIZE);
        header.copy_from_slice(&self.header.to_bytes());
        payload.copy_from_slice(self.payload);
        Ok(len)
    }

    /// Writes the chunk to `out` and fills the rest of `out` with `0x00`, for
    /// fixed-size transports.
    pub fn write_padded(&self, out: &mut [u8]) -> Result<(), FrameError> {
        let len = self.write_to(out)?;
        out[len..].fill(0);
        Ok(())
    }

    /// The chunk as a zero-padded 64-byte USB Raw HID report.
    ///
    /// Fails with [`FrameError::BufferTooSmall`] if the chunk was produced for
    /// an `mtu` above 64.
    pub fn to_hid_report(&self) -> Result<[u8; USB_RAW_HID_REPORT_SIZE], FrameError> {
        let mut report = [0u8; USB_RAW_HID_REPORT_SIZE];
        self.write_to(&mut report)?;
        Ok(report)
    }
}

/// Iterator over the chunks of one message. Created by [`chunks`].
#[derive(Clone, Debug)]
pub struct Chunks<'a> {
    msg_id: u8,
    payload: &'a [u8],
    per_chunk: usize,
    total_chunks: u8,
    next_seq: u8,
}

impl Chunks<'_> {
    /// Total chunks in the message, as written to every header.
    pub const fn total_chunks(&self) -> usize {
        self.total_chunks as usize
    }
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_seq >= self.total_chunks {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let start = seq as usize * self.per_chunk;
        let end = self.payload.len().min(start + self.per_chunk);
        let payload = &self.payload[start..end];
        Some(Chunk {
            header: ChunkHeader {
                msg_id: self.msg_id,
                seq,
                total_chunks: self.total_chunks,
                // `per_chunk` is capped at `MAX_CHUNK_PAYLOAD`, so this fits.
                payload_len: payload.len() as u8,
            },
            payload,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = (self.total_chunks - self.next_seq) as usize;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for Chunks<'_> {}

impl FusedIterator for Chunks<'_> {}

/// Splits `payload` into chunks of at most `mtu` bytes, header included.
///
/// This is the zero-copy form: each [`Chunk`] borrows its payload slice, so it
/// suits async and fallible transports that write each chunk themselves.
///
/// # Errors
///
/// - [`FrameError::MtuTooSmall`] if `mtu` is 4 or less.
/// - [`FrameError::MessageTooLarge`] if `payload` needs more than
///   [`MAX_CHUNKS`] chunks.
pub fn chunks(msg_id: u8, payload: &[u8], mtu: usize) -> Result<Chunks<'_>, FrameError> {
    let per_chunk = max_chunk_payload(mtu)?;
    let total_chunks = chunk_count(payload.len(), mtu)?;
    Ok(Chunks {
        msg_id,
        payload,
        per_chunk,
        // `chunk_count` is at most `MAX_CHUNKS`, so this fits.
        total_chunks: total_chunks as u8,
        next_seq: 0,
    })
}

/// Splits `payload` into chunks of at most `mtu` bytes and passes each one,
/// header included and unpadded, to `emit_chunk`. Returns the chunk count.
///
/// Suited to variable-length transports such as BLE GATT. Nothing is emitted
/// if an error is returned. Uses a [`MAX_CHUNK_SIZE`]-byte stack buffer; use
/// [`chunks`] to avoid it.
///
/// # Errors
///
/// Same as [`chunks`].
pub fn encode_chunks<F>(
    msg_id: u8,
    payload: &[u8],
    mtu: usize,
    mut emit_chunk: F,
) -> Result<usize, FrameError>
where
    F: FnMut(&[u8]),
{
    let chunks = chunks(msg_id, payload, mtu)?;
    let total_chunks = chunks.total_chunks();
    let mut scratch = [0u8; MAX_CHUNK_SIZE];
    for chunk in chunks {
        let len = chunk.write_to(&mut scratch)?;
        emit_chunk(&scratch[..len]);
    }
    Ok(total_chunks)
}

/// Iterator over the zero-padded 64-byte USB Raw HID reports of one message.
/// Created by [`hid_reports`].
#[derive(Clone, Debug)]
pub struct HidReports<'a> {
    chunks: Chunks<'a>,
}

impl HidReports<'_> {
    /// Total reports in the message.
    pub const fn total_chunks(&self) -> usize {
        self.chunks.total_chunks()
    }
}

impl Iterator for HidReports<'_> {
    type Item = [u8; USB_RAW_HID_REPORT_SIZE];

    fn next(&mut self) -> Option<Self::Item> {
        let chunk = self.chunks.next()?;
        let mut report = [0u8; USB_RAW_HID_REPORT_SIZE];
        let (header, body) = report.split_at_mut(CHUNK_HEADER_SIZE);
        header.copy_from_slice(&chunk.header.to_bytes());
        // `chunks` was built for a 64-byte mtu, so the payload always fits.
        body[..chunk.payload.len()].copy_from_slice(chunk.payload);
        Some(report)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.chunks.size_hint()
    }
}

impl ExactSizeIterator for HidReports<'_> {}

impl FusedIterator for HidReports<'_> {}

/// Splits `payload` into zero-padded 64-byte USB Raw HID reports.
///
/// # Errors
///
/// [`FrameError::MessageTooLarge`] if `payload` exceeds 960 bytes.
pub fn hid_reports(msg_id: u8, payload: &[u8]) -> Result<HidReports<'_>, FrameError> {
    Ok(HidReports {
        chunks: chunks(msg_id, payload, USB_RAW_HID_REPORT_SIZE)?,
    })
}

/// Splits `payload` into zero-padded 64-byte USB Raw HID reports and passes
/// each one to `emit_report`. Returns the report count.
///
/// Nothing is emitted if an error is returned.
///
/// # Errors
///
/// Same as [`hid_reports`].
pub fn encode_hid_reports<F>(
    msg_id: u8,
    payload: &[u8],
    mut emit_report: F,
) -> Result<usize, FrameError>
where
    F: FnMut(&[u8; USB_RAW_HID_REPORT_SIZE]),
{
    let reports = hid_reports(msg_id, payload)?;
    let total_chunks = reports.total_chunks();
    for report in reports {
        emit_report(&report);
    }
    Ok(total_chunks)
}

/// Reassembles a message from its chunks.
///
/// Feed every received chunk (USB report or GATT write / notification) to
/// [`FrameReassembler::push`]. `MAX_PAYLOAD` is the largest message accepted
/// and the size of the internal buffer; it defaults to [`MAX_RPC_PAYLOAD`].
///
/// # State machine
///
/// - A chunk with `seq == 0` always starts a new message, silently discarding
///   any message still in progress. This is how a sender recovers from a lost
///   chunk: it retries or moves on to a new `msg_id`.
/// - Any other chunk must continue the message in progress: same `msg_id`,
///   same `total_chunks`, and `seq` exactly one above the previous chunk.
/// - Any error discards the message in progress. Later chunks of that message
///   are then rejected with [`FrameError::UnexpectedSeq`] until the next
///   `seq == 0` chunk.
#[derive(Clone, Debug)]
pub struct FrameReassembler<const MAX_PAYLOAD: usize = MAX_RPC_PAYLOAD> {
    buf: [u8; MAX_PAYLOAD],
    len: usize,
    msg_id: u8,
    next_seq: u8,
    /// `total_chunks` of the message in progress, or `0` when idle.
    total_chunks: u8,
}

impl<const MAX_PAYLOAD: usize> FrameReassembler<MAX_PAYLOAD> {
    /// Creates an idle reassembler.
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_PAYLOAD],
            len: 0,
            msg_id: 0,
            next_seq: 0,
            total_chunks: 0,
        }
    }

    /// Largest message this reassembler accepts.
    pub const fn capacity(&self) -> usize {
        MAX_PAYLOAD
    }

    /// `true` if a multi-chunk message has started but not finished.
    pub const fn in_progress(&self) -> bool {
        self.total_chunks != 0
    }

    /// Discards any message in progress.
    pub const fn reset(&mut self) {
        self.len = 0;
        self.next_seq = 0;
        self.total_chunks = 0;
    }

    /// Consumes one chunk.
    ///
    /// Returns `Ok(Some((msg_id, payload)))` when `chunk` completes a message,
    /// and `Ok(None)` when more chunks are needed. The payload borrows the
    /// reassembler and stays valid until the next call.
    ///
    /// # Errors
    ///
    /// Any [`FrameError`] documented as "Decoding". The message in progress,
    /// if any, is discarded.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<(u8, &[u8])>, FrameError> {
        match self.accept(chunk) {
            Ok(true) => {
                self.total_chunks = 0;
                Ok(Some((self.msg_id, &self.buf[..self.len])))
            }
            Ok(false) => Ok(None),
            Err(error) => {
                self.reset();
                Err(error)
            }
        }
    }

    /// Validates and stores one chunk. Returns `true` if the message is now
    /// complete.
    fn accept(&mut self, chunk: &[u8]) -> Result<bool, FrameError> {
        let (header, payload) = ChunkHeader::parse(chunk)?;
        if header.seq == 0 {
            self.msg_id = header.msg_id;
            self.total_chunks = header.total_chunks;
            self.next_seq = 0;
            self.len = 0;
        } else if !self.in_progress() || header.msg_id != self.msg_id {
            return Err(FrameError::UnexpectedSeq {
                expected: 0,
                got: header.seq,
            });
        } else if header.seq != self.next_seq {
            return Err(FrameError::UnexpectedSeq {
                expected: self.next_seq,
                got: header.seq,
            });
        } else if header.total_chunks != self.total_chunks {
            return Err(FrameError::TotalChunksMismatch {
                expected: self.total_chunks,
                got: header.total_chunks,
            });
        }
        let end = self.len + payload.len();
        self.buf
            .get_mut(self.len..end)
            .ok_or(FrameError::PayloadOverflow)?
            .copy_from_slice(payload);
        self.len = end;
        self.next_seq = header.seq + 1;
        Ok(self.next_seq == self.total_chunks)
    }
}

impl<const MAX_PAYLOAD: usize> Default for FrameReassembler<MAX_PAYLOAD> {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = {
    // A full-size RPC message must fit in the chunk budget of a Raw HID link.
    assert!(MAX_RPC_PAYLOAD <= HID_CHUNK_PAYLOAD * MAX_CHUNKS);
    // `total_chunks` and `seq` are `u8`.
    assert!(MAX_CHUNKS <= u8::MAX as usize);
};
