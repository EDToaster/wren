/**
 * Chunked RPC transport framing shared by USB Raw HID and BLE GATT.
 *
 * ```text
 * Byte 0: msg_id       (u8)  caller correlation ID echoed in response
 * Byte 1: seq          (u8)  0-based chunk index
 * Byte 2: total_chunks (u8)  1..=16
 * Byte 3: payload_len  (u8)  0..=mtu-4
 * Byte 4..: payload slice
 * ```
 *
 * USB HID reports are zero-padded to exactly 64 bytes. BLE packets are sent
 * unpadded with a packet size of `min(att_mtu - 3, 244)`.
 */
import {
  BLE_MAX_CHUNK_SIZE,
  FRAME_HEADER_LEN,
  MAX_RPC_PAYLOAD,
  MAX_TOTAL_CHUNKS,
  USB_RAW_HID_REPORT_SIZE,
} from "./constants";

export class FramingError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FramingError";
  }
}

export interface FrameHeader {
  msgId: number;
  seq: number;
  totalChunks: number;
  payloadLen: number;
}

export interface FrameOptions {
  /** Full packet size including the 4-byte header (64 for HID). */
  packetSize: number;
  /** Zero-pad every packet to `packetSize` (required for HID reports). */
  pad: boolean;
}

export const HID_FRAME_OPTIONS: FrameOptions = { packetSize: USB_RAW_HID_REPORT_SIZE, pad: true };

/** BLE GATT chunk size for a negotiated ATT MTU: `min(att_mtu - 3, 244)`. */
export function bleChunkSize(attMtu: number): number {
  const size = Math.min(attMtu - 3, BLE_MAX_CHUNK_SIZE);
  if (size <= FRAME_HEADER_LEN) throw new FramingError(`ATT MTU ${attMtu} too small for framing`);
  return size;
}

export const bleFrameOptions = (attMtu: number): FrameOptions => ({
  packetSize: bleChunkSize(attMtu),
  pad: false,
});

/** Largest message that fits in `MAX_TOTAL_CHUNKS` packets of this size. */
export function maxMessageLen(packetSize: number): number {
  return Math.min(MAX_RPC_PAYLOAD, (packetSize - FRAME_HEADER_LEN) * MAX_TOTAL_CHUNKS);
}

/** Splits one postcard message into framed packets. */
export function encodeFrames(msgId: number, payload: Uint8Array, opts: FrameOptions): Uint8Array[] {
  if (!Number.isInteger(msgId) || msgId < 0 || msgId > 0xff) throw new FramingError(`bad msg_id ${msgId}`);
  const chunkPayload = opts.packetSize - FRAME_HEADER_LEN;
  if (chunkPayload <= 0 || chunkPayload > 0xff) {
    throw new FramingError(`unsupported packet size ${opts.packetSize}`);
  }
  if (payload.length > MAX_RPC_PAYLOAD) {
    throw new FramingError(`payload ${payload.length} B exceeds MAX_RPC_PAYLOAD ${MAX_RPC_PAYLOAD}`);
  }
  const total = Math.max(1, Math.ceil(payload.length / chunkPayload));
  if (total > MAX_TOTAL_CHUNKS) {
    throw new FramingError(
      `payload ${payload.length} B needs ${total} chunks at packet size ${opts.packetSize} (max ${MAX_TOTAL_CHUNKS})`,
    );
  }
  const packets: Uint8Array[] = [];
  for (let seq = 0; seq < total; seq++) {
    const slice = payload.subarray(seq * chunkPayload, (seq + 1) * chunkPayload);
    const pkt = new Uint8Array(opts.pad ? opts.packetSize : FRAME_HEADER_LEN + slice.length);
    pkt[0] = msgId;
    pkt[1] = seq;
    pkt[2] = total;
    pkt[3] = slice.length;
    pkt.set(slice, FRAME_HEADER_LEN);
    packets.push(pkt);
  }
  return packets;
}

export function parseFrameHeader(packet: Uint8Array): FrameHeader {
  if (packet.length < FRAME_HEADER_LEN) throw new FramingError(`packet too short (${packet.length} B)`);
  const header = { msgId: packet[0]!, seq: packet[1]!, totalChunks: packet[2]!, payloadLen: packet[3]! };
  if (header.totalChunks < 1 || header.totalChunks > MAX_TOTAL_CHUNKS) {
    throw new FramingError(`invalid total_chunks ${header.totalChunks}`);
  }
  if (header.seq >= header.totalChunks) {
    throw new FramingError(`seq ${header.seq} >= total_chunks ${header.totalChunks}`);
  }
  if (FRAME_HEADER_LEN + header.payloadLen > packet.length) {
    throw new FramingError(`payload_len ${header.payloadLen} exceeds packet (${packet.length} B)`);
  }
  return header;
}

export interface ReassembledMessage {
  msgId: number;
  payload: Uint8Array;
}

interface Partial {
  total: number;
  chunks: (Uint8Array | undefined)[];
  received: number;
}

/**
 * Incomplete messages a reassembler keeps at once. Hosts send one request at
 * a time, so more than this means chunks were dropped; the oldest go first.
 */
export const MAX_PARTIAL_MESSAGES = 16;

/**
 * Reassembles framed packets (from any MTU) back into whole messages.
 * Multiple messages may be interleaved by `msg_id`. A `seq = 0` packet for an
 * in-flight `msg_id` restarts that message. At most
 * {@link MAX_PARTIAL_MESSAGES} incomplete messages are kept; starting another
 * evicts the one that started longest ago.
 */
export class FrameReassembler {
  private partials = new Map<number, Partial>();

  /** Returns the completed message, or `null` while more chunks are pending. */
  push(packet: Uint8Array): ReassembledMessage | null {
    const h = parseFrameHeader(packet);
    let p = this.partials.get(h.msgId);
    if (!p || h.seq === 0 || p.total !== h.totalChunks) {
      if (p && p.total !== h.totalChunks && h.seq !== 0) {
        this.partials.delete(h.msgId);
        throw new FramingError(`total_chunks changed mid-message for msg_id ${h.msgId}`);
      }
      p = { total: h.totalChunks, chunks: new Array(h.totalChunks), received: 0 };
      // Re-inserted so the map stays in start order for eviction.
      this.partials.delete(h.msgId);
      this.partials.set(h.msgId, p);
      for (const msgId of this.partials.keys()) {
        if (this.partials.size <= MAX_PARTIAL_MESSAGES) break;
        this.partials.delete(msgId);
      }
    }
    if (p.chunks[h.seq] === undefined) p.received++;
    p.chunks[h.seq] = packet.slice(FRAME_HEADER_LEN, FRAME_HEADER_LEN + h.payloadLen);
    if (p.received < p.total) return null;

    this.partials.delete(h.msgId);
    const len = p.chunks.reduce((n, c) => n + (c?.length ?? 0), 0);
    if (len > MAX_RPC_PAYLOAD) throw new FramingError(`reassembled ${len} B exceeds MAX_RPC_PAYLOAD`);
    const payload = new Uint8Array(len);
    let off = 0;
    for (const c of p.chunks) {
      payload.set(c!, off);
      off += c!.length;
    }
    return { msgId: h.msgId, payload };
  }

  /** Drops whatever has arrived of `msgId`'s message. */
  discard(msgId: number): void {
    this.partials.delete(msgId);
  }

  reset(): void {
    this.partials.clear();
  }

  get pendingCount(): number {
    return this.partials.size;
  }
}
