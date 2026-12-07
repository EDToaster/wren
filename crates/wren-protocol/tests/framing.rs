//! Chunked framing: exact chunk bytes, round trips over USB Raw HID and BLE
//! sized links, and every reassembly error.

use wren_protocol::framing::{
    BLE_DEFAULT_ATT_MTU, BLE_MAX_CHUNK_SIZE, BLE_MIN_ATT_MTU_FOR_MAX_RPC_PAYLOAD,
    CHUNK_HEADER_SIZE, Chunk, ChunkHeader, FrameError, FrameReassembler, HID_CHUNK_PAYLOAD,
    MAX_CHUNK_PAYLOAD, MAX_CHUNK_SIZE, MAX_CHUNKS, ble_chunk_size, chunk_count, chunks,
    encode_chunks, encode_hid_reports, hid_reports, max_chunk_payload, max_message_len,
};
use wren_protocol::{
    Action, KeyCode, LayerKeys, MAX_RPC_PAYLOAD, RpcRequest, RpcResponse, USB_RAW_HID_REPORT_SIZE,
    decode_rpc_request, decode_rpc_response, encode_rpc_request, encode_rpc_response,
};

/// Chunk size on a BLE link that never exchanged MTU (ATT MTU 23).
const BLE_MTU: usize = 20;

/// `len` bytes that differ at every position and never look like padding.
fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 + 1).collect()
}

/// A raw chunk with an arbitrary, possibly invalid, header.
fn raw_chunk(msg_id: u8, seq: u8, total_chunks: u8, payload: &[u8]) -> Vec<u8> {
    let mut chunk = vec![msg_id, seq, total_chunks, payload.len() as u8];
    chunk.extend_from_slice(payload);
    chunk
}

fn collect_chunks(msg_id: u8, payload: &[u8], mtu: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let count = encode_chunks(msg_id, payload, mtu, |chunk| out.push(chunk.to_vec())).unwrap();
    assert_eq!(count, out.len());
    out
}

fn collect_hid_reports(msg_id: u8, payload: &[u8]) -> Vec<[u8; USB_RAW_HID_REPORT_SIZE]> {
    let mut out = Vec::new();
    let count = encode_hid_reports(msg_id, payload, |report| out.push(*report)).unwrap();
    assert_eq!(count, out.len());
    out
}

/// Feeds `chunks` to a fresh reassembler and returns the completed message,
/// asserting that only the final chunk completes it.
fn reassemble<C: AsRef<[u8]>>(chunks: &[C]) -> (u8, Vec<u8>) {
    let mut reassembler = FrameReassembler::<MAX_RPC_PAYLOAD>::new();
    let (last, head) = chunks.split_last().expect("at least one chunk");
    for chunk in head {
        assert_eq!(reassembler.push(chunk.as_ref()), Ok(None));
        assert!(reassembler.in_progress());
    }
    let (msg_id, payload) = reassembler
        .push(last.as_ref())
        .expect("final chunk is valid")
        .expect("final chunk completes the message");
    let message = (msg_id, payload.to_vec());
    assert!(!reassembler.in_progress());
    message
}

#[test]
fn sizing_constants() {
    assert_eq!(CHUNK_HEADER_SIZE, 4);
    assert_eq!(MAX_CHUNKS, 16);
    assert_eq!(HID_CHUNK_PAYLOAD, 60);
    assert_eq!(MAX_CHUNK_PAYLOAD, 255);
    assert_eq!(MAX_CHUNK_SIZE, 259);
    assert_eq!(BLE_MAX_CHUNK_SIZE, 244);
    assert_eq!(BLE_DEFAULT_ATT_MTU, 23);
}

#[test]
fn ble_chunk_size_is_att_mtu_minus_three_capped_at_244() {
    assert_eq!(ble_chunk_size(23), BLE_MTU);
    assert_eq!(ble_chunk_size(185), 182);
    assert_eq!(ble_chunk_size(247), 244);
    assert_eq!(ble_chunk_size(517), 244);
    assert_eq!(ble_chunk_size(2), 0);
}

#[test]
fn message_capacity_per_transport() {
    assert_eq!(max_chunk_payload(USB_RAW_HID_REPORT_SIZE), Ok(60));
    assert_eq!(max_chunk_payload(BLE_MTU), Ok(16));
    assert_eq!(max_chunk_payload(5), Ok(1));
    assert_eq!(max_chunk_payload(1000), Ok(255));
    assert_eq!(max_chunk_payload(4), Err(FrameError::MtuTooSmall));
    assert_eq!(max_chunk_payload(0), Err(FrameError::MtuTooSmall));

    assert_eq!(max_message_len(USB_RAW_HID_REPORT_SIZE), Ok(960));
    assert_eq!(max_message_len(BLE_MTU), Ok(256));
    assert_eq!(max_message_len(BLE_MAX_CHUNK_SIZE), Ok(3840));
    assert_eq!(max_message_len(4), Err(FrameError::MtuTooSmall));

    // The smallest ATT MTU that carries a full RPC payload, and the one below.
    assert_eq!(BLE_MIN_ATT_MTU_FOR_MAX_RPC_PAYLOAD, 39);
    assert_eq!(max_message_len(ble_chunk_size(39)), Ok(MAX_RPC_PAYLOAD));
    assert!(max_message_len(ble_chunk_size(38)).unwrap() < MAX_RPC_PAYLOAD);
}

#[test]
fn chunk_count_rounds_up_and_enforces_the_limit() {
    assert_eq!(chunk_count(0, 64), Ok(1));
    assert_eq!(chunk_count(1, 64), Ok(1));
    assert_eq!(chunk_count(60, 64), Ok(1));
    assert_eq!(chunk_count(61, 64), Ok(2));
    assert_eq!(chunk_count(960, 64), Ok(16));
    assert_eq!(chunk_count(961, 64), Err(FrameError::MessageTooLarge));
    assert_eq!(chunk_count(256, BLE_MTU), Ok(16));
    assert_eq!(chunk_count(257, BLE_MTU), Err(FrameError::MessageTooLarge));
    assert_eq!(chunk_count(10, 4), Err(FrameError::MtuTooSmall));
}

#[test]
fn header_layout_is_msg_id_seq_total_len() {
    let header = ChunkHeader {
        msg_id: 0xA5,
        seq: 2,
        total_chunks: 7,
        payload_len: 60,
    };
    assert_eq!(header.to_bytes(), [0xA5, 0x02, 0x07, 0x3C]);
    assert_eq!(ChunkHeader::from_bytes([0xA5, 0x02, 0x07, 0x3C]), header);
    assert!(!header.is_last());
    assert!(ChunkHeader { seq: 6, ..header }.is_last());
}

#[test]
fn header_parse_validates_and_strips_padding() {
    let (header, payload) = ChunkHeader::parse(&[9, 0, 1, 2, 0xAA, 0xBB, 0, 0, 0]).unwrap();
    assert_eq!(
        header,
        ChunkHeader {
            msg_id: 9,
            seq: 0,
            total_chunks: 1,
            payload_len: 2
        }
    );
    assert_eq!(payload, [0xAA, 0xBB]);

    assert_eq!(ChunkHeader::parse(&[]), Err(FrameError::ChunkTooShort));
    assert_eq!(
        ChunkHeader::parse(&[9, 0, 1]),
        Err(FrameError::ChunkTooShort)
    );
    assert_eq!(
        ChunkHeader::parse(&[9, 0, 0, 0]),
        Err(FrameError::InvalidTotalChunks)
    );
    assert_eq!(
        ChunkHeader::parse(&[9, 0, 17, 0]),
        Err(FrameError::InvalidTotalChunks)
    );
    assert_eq!(
        ChunkHeader::parse(&[9, 1, 1, 0]),
        Err(FrameError::SeqOutOfRange)
    );
    assert_eq!(
        ChunkHeader::parse(&[9, 0, 1, 3, 0xAA, 0xBB]),
        Err(FrameError::PayloadTruncated)
    );
}

#[test]
fn golden_single_hid_report_for_ping() {
    let mut buf = [0u8; 8];
    let payload = encode_rpc_request(&RpcRequest::Ping(42), &mut buf).unwrap();
    let reports = collect_hid_reports(7, payload);

    let mut expected = [0u8; USB_RAW_HID_REPORT_SIZE];
    expected[..6].copy_from_slice(&[0x07, 0x00, 0x01, 0x02, 0x00, 0x2A]);
    assert_eq!(reports, [expected]);

    let (msg_id, message) = reassemble(&reports);
    assert_eq!(msg_id, 7);
    assert_eq!(decode_rpc_request(&message), Ok(RpcRequest::Ping(42)));
}

#[test]
fn golden_single_ble_chunk_for_ping_is_not_padded() {
    let mut buf = [0u8; 8];
    let payload = encode_rpc_request(&RpcRequest::Ping(42), &mut buf).unwrap();
    let chunks = collect_chunks(7, payload, BLE_MTU);
    assert_eq!(chunks, [vec![0x07, 0x00, 0x01, 0x02, 0x00, 0x2A]]);
}

#[test]
fn golden_multi_chunk_layout_over_ble() {
    // 40 payload bytes at 16 per chunk: 16 + 16 + 8.
    let payload = pattern(40);
    let chunks = collect_chunks(0x21, &payload, BLE_MTU);
    assert_eq!(chunks.len(), 3);
    assert_eq!(chunks[0][..4], [0x21, 0, 3, 16]);
    assert_eq!(chunks[0][4..], payload[..16]);
    assert_eq!(chunks[1][..4], [0x21, 1, 3, 16]);
    assert_eq!(chunks[1][4..], payload[16..32]);
    assert_eq!(chunks[2][..4], [0x21, 2, 3, 8]);
    assert_eq!(chunks[2][4..], payload[32..]);
    assert_eq!(chunks[0].len(), BLE_MTU);
    assert_eq!(chunks[2].len(), 12);
}

#[test]
fn golden_multi_chunk_layout_over_hid() {
    // 130 payload bytes at 60 per report: 60 + 60 + 10, last report padded.
    let payload = pattern(130);
    let reports = collect_hid_reports(0x42, &payload);
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[0][..4], [0x42, 0, 3, 60]);
    assert_eq!(reports[0][4..], payload[..60]);
    assert_eq!(reports[1][..4], [0x42, 1, 3, 60]);
    assert_eq!(reports[1][4..], payload[60..120]);
    assert_eq!(reports[2][..4], [0x42, 2, 3, 10]);
    assert_eq!(reports[2][4..14], payload[120..]);
    assert_eq!(reports[2][14..], [0u8; 50]);
}

#[test]
fn empty_message_is_one_empty_chunk() {
    assert_eq!(collect_chunks(3, &[], BLE_MTU), [vec![3, 0, 1, 0]]);
    let reports = collect_hid_reports(3, &[]);
    let mut expected = [0u8; USB_RAW_HID_REPORT_SIZE];
    expected[..4].copy_from_slice(&[3, 0, 1, 0]);
    assert_eq!(reports, [expected]);
    assert_eq!(reassemble(&reports), (3, vec![]));
}

#[test]
fn round_trip_every_length_over_hid() {
    for len in 0..=MAX_RPC_PAYLOAD {
        let payload = pattern(len);
        let reports = collect_hid_reports(len as u8, &payload);
        assert_eq!(reports.len(), chunk_count(len, 64).unwrap());
        assert_eq!(reassemble(&reports), (len as u8, payload), "length {len}");
    }
}

#[test]
fn round_trip_every_length_over_default_ble_mtu() {
    for len in 0..=max_message_len(BLE_MTU).unwrap() {
        let payload = pattern(len);
        let chunks = collect_chunks(len as u8, &payload, BLE_MTU);
        assert_eq!(chunks.len(), chunk_count(len, BLE_MTU).unwrap());
        assert!(chunks.iter().all(|chunk| chunk.len() <= BLE_MTU));
        assert_eq!(reassemble(&chunks), (len as u8, payload), "length {len}");
    }
}

#[test]
fn round_trip_across_mtus() {
    let payload = pattern(MAX_RPC_PAYLOAD);
    for mtu in [36, 64, 100, 182, BLE_MAX_CHUNK_SIZE, MAX_CHUNK_SIZE, 1000] {
        let chunks = collect_chunks(1, &payload, mtu);
        assert!(chunks.iter().all(|chunk| chunk.len() <= mtu), "mtu {mtu}");
        assert_eq!(reassemble(&chunks), (1, payload.clone()), "mtu {mtu}");
    }
    // The smallest usable mtu carries one payload byte per chunk.
    let tiny = pattern(MAX_CHUNKS);
    let chunks = collect_chunks(1, &tiny, CHUNK_HEADER_SIZE + 1);
    assert_eq!(chunks.len(), MAX_CHUNKS);
    assert_eq!(reassemble(&chunks), (1, tiny));
}

#[test]
fn rpc_layer_response_round_trips_over_hid_and_ble() {
    let keys = [
        Action::key(KeyCode::Q),
        Action::hold_tap(0, KeyCode::LGUI, KeyCode::A),
        Action::layer_tap(1, 2, KeyCode::SPACE),
        Action::key(KeyCode::C_PLAY_PAUSE),
        Action::MomentaryLayer(1),
        Action::Transparent,
    ];
    let mut layer = LayerKeys::new();
    for index in 0..42 {
        layer.push(keys[index % keys.len()]).unwrap();
    }
    let response = RpcResponse::Layer {
        layer: 1,
        keys: layer,
    };
    let mut buf = [0u8; MAX_RPC_PAYLOAD];
    let payload = encode_rpc_response(&response, &mut buf).unwrap();
    assert!(
        payload.len() > HID_CHUNK_PAYLOAD,
        "must span several chunks"
    );

    let reports = collect_hid_reports(0x10, payload);
    assert!(reports.len() > 1);
    let (msg_id, message) = reassemble(&reports);
    assert_eq!(msg_id, 0x10);
    assert_eq!(decode_rpc_response(&message).as_ref(), Ok(&response));

    let chunks = collect_chunks(0x11, payload, BLE_MTU);
    assert!(chunks.len() > reports.len());
    let (msg_id, message) = reassemble(&chunks);
    assert_eq!(msg_id, 0x11);
    assert_eq!(decode_rpc_response(&message).as_ref(), Ok(&response));
}

#[test]
fn iterators_match_the_callback_encoders() {
    let payload = pattern(200);

    let iter = chunks(5, &payload, BLE_MTU).unwrap();
    assert_eq!(iter.total_chunks(), 13);
    assert_eq!(iter.len(), 13);
    let mut scratch = [0u8; BLE_MTU];
    let from_iter: Vec<Vec<u8>> = iter
        .map(|chunk| {
            let len = chunk.write_to(&mut scratch).unwrap();
            assert_eq!(len, chunk.encoded_len());
            scratch[..len].to_vec()
        })
        .collect();
    assert_eq!(from_iter, collect_chunks(5, &payload, BLE_MTU));

    let reports = hid_reports(5, &payload).unwrap();
    assert_eq!(reports.total_chunks(), 4);
    assert_eq!(reports.len(), 4);
    assert_eq!(
        reports.collect::<Vec<_>>(),
        collect_hid_reports(5, &payload)
    );

    let via_chunks: Vec<_> = chunks(5, &payload, USB_RAW_HID_REPORT_SIZE)
        .unwrap()
        .map(|chunk| chunk.to_hid_report().unwrap())
        .collect();
    assert_eq!(via_chunks, collect_hid_reports(5, &payload));

    let mut iter = chunks(5, &[1, 2, 3], BLE_MTU).unwrap();
    assert!(iter.next().is_some());
    assert!(iter.next().is_none());
    assert!(iter.next().is_none());
}

#[test]
fn chunk_write_helpers() {
    let chunk = Chunk {
        header: ChunkHeader {
            msg_id: 1,
            seq: 0,
            total_chunks: 1,
            payload_len: 3,
        },
        payload: &[0xAA, 0xBB, 0xCC],
    };
    assert_eq!(chunk.encoded_len(), 7);

    let mut exact = [0xFFu8; 7];
    assert_eq!(chunk.write_to(&mut exact), Ok(7));
    assert_eq!(exact, [1, 0, 1, 3, 0xAA, 0xBB, 0xCC]);

    let mut roomy = [0xFFu8; 9];
    assert_eq!(chunk.write_to(&mut roomy), Ok(7));
    assert_eq!(roomy, [1, 0, 1, 3, 0xAA, 0xBB, 0xCC, 0xFF, 0xFF]);

    let mut padded = [0xFFu8; 9];
    assert_eq!(chunk.write_padded(&mut padded), Ok(()));
    assert_eq!(padded, [1, 0, 1, 3, 0xAA, 0xBB, 0xCC, 0, 0]);

    let mut short = [0xFFu8; 6];
    assert_eq!(chunk.write_to(&mut short), Err(FrameError::BufferTooSmall));
    assert_eq!(
        chunk.write_padded(&mut short),
        Err(FrameError::BufferTooSmall)
    );
    assert_eq!(short, [0xFF; 6]);

    // A chunk built for a larger mtu does not fit a 64-byte HID report.
    let payload = pattern(100);
    let big = chunks(1, &payload, 128).unwrap().next().unwrap();
    assert_eq!(big.to_hid_report(), Err(FrameError::BufferTooSmall));
}

#[test]
fn encode_rejects_oversized_messages_without_emitting() {
    let mut emitted = 0;
    assert_eq!(
        encode_hid_reports(1, &pattern(961), |_| emitted += 1),
        Err(FrameError::MessageTooLarge)
    );
    assert_eq!(
        encode_chunks(1, &pattern(257), BLE_MTU, |_| emitted += 1),
        Err(FrameError::MessageTooLarge)
    );
    assert_eq!(
        encode_chunks(1, &pattern(8), CHUNK_HEADER_SIZE, |_| emitted += 1),
        Err(FrameError::MtuTooSmall)
    );
    assert_eq!(emitted, 0);
    assert_eq!(
        chunks(1, &pattern(961), 64).err(),
        Some(FrameError::MessageTooLarge)
    );
    assert_eq!(
        hid_reports(1, &pattern(961)).err(),
        Some(FrameError::MessageTooLarge)
    );
    assert_eq!(encode_hid_reports(1, &pattern(960), |_| ()), Ok(16));
    assert_eq!(encode_chunks(1, &pattern(256), BLE_MTU, |_| ()), Ok(16));
}

#[test]
fn reassembler_handles_back_to_back_messages() {
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.capacity(), 64);
    assert!(!reassembler.in_progress());

    assert_eq!(
        reassembler.push(&raw_chunk(1, 0, 1, &[0xAA])),
        Ok(Some((1, &[0xAA][..])))
    );
    assert!(!reassembler.in_progress());

    assert_eq!(reassembler.push(&raw_chunk(2, 0, 2, &[1, 2])), Ok(None));
    assert!(reassembler.in_progress());
    assert_eq!(
        reassembler.push(&raw_chunk(2, 1, 2, &[3])),
        Ok(Some((2, &[1, 2, 3][..])))
    );

    // Reusing a msg_id for the next message is fine.
    assert_eq!(
        reassembler.push(&raw_chunk(2, 0, 1, &[9])),
        Ok(Some((2, &[9][..])))
    );
}

#[test]
fn reassembler_accepts_empty_and_short_middle_chunks() {
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&raw_chunk(1, 0, 3, &[1])), Ok(None));
    assert_eq!(reassembler.push(&raw_chunk(1, 1, 3, &[])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(1, 2, 3, &[2, 3])),
        Ok(Some((1, &[1, 2, 3][..])))
    );
}

#[test]
fn new_message_replaces_one_in_progress() {
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&raw_chunk(1, 0, 3, &[1, 1])), Ok(None));
    assert_eq!(reassembler.push(&raw_chunk(1, 1, 3, &[1, 1])), Ok(None));

    // A different msg_id starting at seq 0 abandons message 1.
    assert_eq!(reassembler.push(&raw_chunk(2, 0, 2, &[2, 2])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(2, 1, 2, &[2])),
        Ok(Some((2, &[2, 2, 2][..])))
    );

    // So does a retry of the same msg_id from seq 0.
    assert_eq!(reassembler.push(&raw_chunk(3, 0, 2, &[7, 7])), Ok(None));
    assert_eq!(reassembler.push(&raw_chunk(3, 0, 2, &[8])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(3, 1, 2, &[9])),
        Ok(Some((3, &[8, 9][..])))
    );
}

#[test]
fn chunk_for_a_different_message_is_rejected_mid_stream() {
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&raw_chunk(1, 0, 3, &[1])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(2, 1, 3, &[2])),
        Err(FrameError::UnexpectedSeq {
            expected: 0,
            got: 1
        })
    );
    assert!(!reassembler.in_progress());
}

#[test]
fn out_of_order_chunks_are_rejected() {
    let payload = pattern(40);
    let chunks = collect_chunks(4, &payload, BLE_MTU);
    assert_eq!(chunks.len(), 3);

    // Chunk 2 before chunk 1.
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&chunks[0]), Ok(None));
    assert_eq!(
        reassembler.push(&chunks[2]),
        Err(FrameError::UnexpectedSeq {
            expected: 1,
            got: 2
        })
    );
    // The error discarded the message, so its remaining chunks are orphans.
    assert!(!reassembler.in_progress());
    assert_eq!(
        reassembler.push(&chunks[1]),
        Err(FrameError::UnexpectedSeq {
            expected: 0,
            got: 1
        })
    );

    // A duplicated chunk.
    assert_eq!(reassembler.push(&chunks[0]), Ok(None));
    assert_eq!(reassembler.push(&chunks[1]), Ok(None));
    assert_eq!(
        reassembler.push(&chunks[1]),
        Err(FrameError::UnexpectedSeq {
            expected: 2,
            got: 1
        })
    );

    // A message that starts in the middle.
    assert_eq!(
        reassembler.push(&chunks[1]),
        Err(FrameError::UnexpectedSeq {
            expected: 0,
            got: 1
        })
    );

    // The reassembler recovers on the next complete message.
    assert_eq!(reassemble(&chunks), (4, payload.clone()));
    for chunk in &chunks[..2] {
        assert_eq!(reassembler.push(chunk), Ok(None));
    }
    assert_eq!(reassembler.push(&chunks[2]), Ok(Some((4, &payload[..]))));
}

#[test]
fn truncated_chunks_are_rejected() {
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&[]), Err(FrameError::ChunkTooShort));
    assert_eq!(reassembler.push(&[1, 0, 1]), Err(FrameError::ChunkTooShort));

    // The header promises 16 payload bytes but the chunk lost its tail.
    let chunks = collect_chunks(4, &pattern(40), BLE_MTU);
    assert_eq!(
        reassembler.push(&chunks[0][..BLE_MTU - 1]),
        Err(FrameError::PayloadTruncated)
    );
    assert_eq!(
        reassembler.push(&chunks[0][..CHUNK_HEADER_SIZE]),
        Err(FrameError::PayloadTruncated)
    );

    // Truncation in the middle of a message discards it.
    assert_eq!(reassembler.push(&chunks[0]), Ok(None));
    assert_eq!(
        reassembler.push(&chunks[1][..10]),
        Err(FrameError::PayloadTruncated)
    );
    assert!(!reassembler.in_progress());
    assert_eq!(
        reassembler.push(&chunks[2]),
        Err(FrameError::UnexpectedSeq {
            expected: 0,
            got: 2
        })
    );
}

#[test]
fn a_message_missing_its_last_chunk_never_completes() {
    let chunks = collect_chunks(4, &pattern(40), BLE_MTU);
    let mut reassembler = FrameReassembler::<64>::new();
    assert_eq!(reassembler.push(&chunks[0]), Ok(None));
    assert_eq!(reassembler.push(&chunks[1]), Ok(None));
    assert!(reassembler.in_progress());

    reassembler.reset();
    assert!(!reassembler.in_progress());
    assert_eq!(
        reassembler.push(&chunks[2]),
        Err(FrameError::UnexpectedSeq {
            expected: 0,
            got: 2
        })
    );
}

#[test]
fn invalid_headers_are_rejected() {
    let mut reassembler = FrameReassembler::<64>::new();
    // An all-zero HID report is not a chunk.
    assert_eq!(
        reassembler.push(&[0u8; USB_RAW_HID_REPORT_SIZE]),
        Err(FrameError::InvalidTotalChunks)
    );
    assert_eq!(
        reassembler.push(&raw_chunk(1, 0, 17, &[1])),
        Err(FrameError::InvalidTotalChunks)
    );
    assert_eq!(
        reassembler.push(&raw_chunk(1, 2, 2, &[1])),
        Err(FrameError::SeqOutOfRange)
    );
    assert_eq!(
        reassembler.push(&raw_chunk(1, 16, 16, &[1])),
        Err(FrameError::SeqOutOfRange)
    );

    // total_chunks must not change within a message.
    assert_eq!(reassembler.push(&raw_chunk(1, 0, 3, &[1])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(1, 1, 4, &[1])),
        Err(FrameError::TotalChunksMismatch {
            expected: 3,
            got: 4
        })
    );
    assert!(!reassembler.in_progress());

    // The widest legal message is accepted.
    for seq in 0..15 {
        assert_eq!(reassembler.push(&raw_chunk(1, seq, 16, &[seq])), Ok(None));
    }
    let expected: Vec<u8> = (0..16).collect();
    assert_eq!(
        reassembler.push(&raw_chunk(1, 15, 16, &[15])),
        Ok(Some((1, &expected[..])))
    );
}

#[test]
fn oversized_messages_are_rejected() {
    // Exactly at capacity is fine.
    let mut reassembler = FrameReassembler::<32>::new();
    assert_eq!(reassembler.push(&raw_chunk(1, 0, 2, &[0xAA; 16])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(1, 1, 2, &[0xBB; 16])),
        Ok(Some((1, &[[0xAA; 16], [0xBB; 16]].concat()[..])))
    );

    // One byte over capacity, on the second chunk.
    assert_eq!(reassembler.push(&raw_chunk(2, 0, 2, &[0xAA; 16])), Ok(None));
    assert_eq!(
        reassembler.push(&raw_chunk(2, 1, 2, &[0xBB; 17])),
        Err(FrameError::PayloadOverflow)
    );
    assert!(!reassembler.in_progress());

    // Over capacity in a single chunk.
    assert_eq!(
        reassembler.push(&raw_chunk(3, 0, 1, &[0xCC; 33])),
        Err(FrameError::PayloadOverflow)
    );

    // A 513-byte message overflows the default RPC reassembler.
    let mut rpc: FrameReassembler = FrameReassembler::default();
    assert_eq!(rpc.capacity(), MAX_RPC_PAYLOAD);
    let oversized = pattern(MAX_RPC_PAYLOAD + 1);
    let reports = collect_hid_reports(9, &oversized);
    let (last, head) = reports.split_last().unwrap();
    for report in head {
        assert_eq!(rpc.push(report), Ok(None));
    }
    assert_eq!(rpc.push(last), Err(FrameError::PayloadOverflow));

    // It still works afterwards.
    let exact = pattern(MAX_RPC_PAYLOAD);
    let reports = collect_hid_reports(10, &exact);
    let (last, head) = reports.split_last().unwrap();
    for report in head {
        assert_eq!(rpc.push(report), Ok(None));
    }
    assert_eq!(rpc.push(last), Ok(Some((10, &exact[..]))));
}

#[test]
fn hid_padding_is_not_mistaken_for_payload() {
    // A payload of zeros must survive: only payload_len decides what is data.
    let zeros = vec![0u8; 70];
    let reports = collect_hid_reports(1, &zeros);
    assert_eq!(reassemble(&reports), (1, zeros));
}

#[test]
fn errors_display_as_text() {
    assert_eq!(
        FrameError::UnexpectedSeq {
            expected: 1,
            got: 3
        }
        .to_string(),
        "expected chunk seq 1, got 3"
    );
    assert_eq!(
        FrameError::PayloadOverflow.to_string(),
        "reassembled message exceeds capacity"
    );
}

#[test]
fn arbitrary_chunks_never_panic_or_exceed_capacity() {
    // Deterministic xorshift64 generator, so failures reproduce.
    let mut state = 0x5752_454e_0000_0002_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut reassembler = FrameReassembler::<48>::new();
    let mut completed = 0;
    for _ in 0..100_000 {
        let len = (next() % 24) as usize;
        let mut chunk: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // Bias headers toward plausible values so messages make progress.
        if len >= CHUNK_HEADER_SIZE {
            chunk[0] %= 2;
            chunk[1] %= 4;
            chunk[2] %= 5;
            chunk[3] %= 24;
        }
        if let Ok(Some((_, payload))) = reassembler.push(&chunk) {
            assert!(payload.len() <= 48);
            completed += 1;
        }
    }
    assert!(completed > 100, "generator should complete some messages");
}
