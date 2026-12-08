import type { RpcRequest, RpcResponse } from "../protocol";

/**
 * How the configurator reaches the keyboard:
 * - `hid`  — WebHID Raw HID, over wired USB *or* an OS-paired Bluetooth (HOGP) keyboard.
 * - `ble`  — Web Bluetooth straight to the Wren Config GATT service (unpaired BLE / Android).
 * - `mock` — in-browser simulated firmware (demo mode and tests).
 */
export type TransportKind = "hid" | "ble" | "mock";

/** Physical link underneath a `hid` connection. */
export type HidLink = "usb" | "bluetooth";

export interface ConnectionInfo {
  kind: TransportKind;
  /** Set for `hid` connections: wired USB or paired Bluetooth. */
  link?: HidLink;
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
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "TransportError";
  }
}

/** The user closed the browser's device picker without choosing a device. */
export class NoDeviceSelectedError extends TransportError {
  constructor(message = "No device selected.") {
    super(message);
    this.name = "NoDeviceSelectedError";
  }
}

/** Short badge label for a connection ("USB", "BLUETOOTH", "BLE GATT", "DEMO"). */
export function connectionLabel(info: Pick<ConnectionInfo, "kind" | "link">): string {
  switch (info.kind) {
    case "hid":
      return info.link === "bluetooth" ? "BLUETOOTH" : "USB";
    case "ble":
      return "BLE GATT";
    case "mock":
      return "DEMO";
  }
}

export class TransportUnsupportedError extends TransportError {
  constructor(message: string) {
    super(message);
    this.name = "TransportUnsupportedError";
  }
}
