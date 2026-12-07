import type { RpcRequest, RpcResponse } from "../protocol";

export type TransportKind = "usb" | "ble" | "mock";

export interface ConnectionInfo {
  kind: TransportKind;
  /** Product / device name reported by the browser. */
  name: string;
  /** Framed packet size used for outgoing packets (64 for HID). */
  packetSize: number;
  /** Extra human-readable detail (VID:PID, BLE id, …). */
  detail?: string;
}

export interface TrafficEvent {
  direction: "out" | "in";
  msgId: number;
  /** Whole reassembled postcard message. */
  payload: Uint8Array;
  /** Number of framed packets carrying the message. */
  packets: number;
  summary: string;
  at: number;
}

export interface RequestOptions {
  timeoutMs?: number;
}

export interface WrenTransport {
  readonly kind: TransportKind;
  readonly connected: boolean;
  readonly info: ConnectionInfo | null;
  connect(): Promise<ConnectionInfo>;
  disconnect(): Promise<void>;
  /** Encode, frame, send, reassemble and decode one RPC round-trip. */
  request(req: RpcRequest, opts?: RequestOptions): Promise<RpcResponse>;
  /** Subscribe to unexpected disconnects. Returns an unsubscribe function. */
  onDisconnect(cb: (reason: string) => void): () => void;
  /** Subscribe to decoded wire traffic (for the wire inspector). */
  onTraffic(cb: (e: TrafficEvent) => void): () => void;
}

export class TransportError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "TransportError";
  }
}

export class TransportUnsupportedError extends TransportError {
  constructor(message: string) {
    super(message);
    this.name = "TransportUnsupportedError";
  }
}
