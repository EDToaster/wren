/**
 * Transport-agnostic RPC channel: encodes `RpcRequest`s with postcard, splits
 * them into framed packets, and matches reassembled `RpcResponse`s back to
 * callers by `msg_id`. Requests are serialized (one in flight at a time) so
 * firmware never has to juggle concurrent reassembly buffers.
 */
import {
  FrameReassembler,
  decodeRpcResponse,
  encodeFrames,
  encodeRpcRequest,
  type FrameOptions,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import { TransportError, type RequestOptions, type TrafficEvent } from "./types";

interface Pending {
  resolve: (r: RpcResponse) => void;
  reject: (e: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

export const DEFAULT_TIMEOUT_MS = 2_000;

export function describeRequest(req: RpcRequest): string {
  const { kind, ...rest } = req;
  const keys = Object.keys(rest);
  if (keys.length === 0) return kind;
  if (kind === "SetKey") return `SetKey L${req.layer} #${req.key_index} ${req.action.kind}`;
  if (kind === "SetHoldTapProfile") return `SetHoldTapProfile id=${req.profile.id}`;
  if (kind === "SetCombo") return `SetCombo id=${req.combo.id}`;
  if (kind === "SetPowerPolicy" || kind === "SetDonglePower") return kind;
  return `${kind} ${keys.map((k) => `${k}=${String((rest as Record<string, unknown>)[k])}`).join(" ")}`;
}

export function describeResponse(res: RpcResponse): string {
  switch (res.kind) {
    case "Pong":
      return `Pong ${res.value}`;
    case "Layer":
      return `Layer ${res.layer} (${res.keys.length} keys)`;
    case "Error":
      return `Error ${res.error}`;
    case "HoldTapProfile":
      return `HoldTapProfile id=${res.profile.id}`;
    case "Combo":
      return `Combo id=${res.combo.id}`;
    case "Diagnostics": {
      const d = res.diagnostics;
      const hosts = d.hosts.filter((h) => h.connected).length;
      return `Diagnostics ${hosts} host${hosts === 1 ? "" : "s"} · split ${d.split.connected ? `×${d.split.subrate_factor}` : "down"}`;
    }
    case "ReconnectDiagnostics": {
      const d = res.reconnect;
      return `ReconnectDiagnostics ${d.path} · trusted ${d.trusted_ms ? `${d.trusted_ms} ms` : "pending"}`;
    }
    default:
      return res.kind;
  }
}

export class RpcChannel {
  private reassembler = new FrameReassembler();
  private pending = new Map<number, Pending>();
  private nextId = 1;
  private tail: Promise<unknown> = Promise.resolve();
  private trafficListeners = new Set<(e: TrafficEvent) => void>();
  private closed = false;
  private inPackets = new Map<number, number>();

  constructor(
    private readonly sendPacket: (packet: Uint8Array) => Promise<void>,
    private readonly frame: FrameOptions,
    private readonly defaultTimeoutMs = DEFAULT_TIMEOUT_MS,
  ) {}

  get packetSize(): number {
    return this.frame.packetSize;
  }

  /** Responses partly received and still buffered. */
  get partialResponses(): number {
    return this.reassembler.pendingCount;
  }

  onTraffic(cb: (e: TrafficEvent) => void): () => void {
    this.trafficListeners.add(cb);
    return () => this.trafficListeners.delete(cb);
  }

  private emit(e: TrafficEvent): void {
    for (const cb of this.trafficListeners) cb(e);
  }

  private allocId(): number {
    // 1..=255; 0 is avoided to make captures easier to read.
    for (let i = 0; i < 255; i++) {
      const id = this.nextId;
      this.nextId = this.nextId >= 255 ? 1 : this.nextId + 1;
      if (!this.pending.has(id)) {
        // Chunks of a response that came too late must not join this one.
        this.forget(id);
        return id;
      }
    }
    throw new TransportError("no free msg_id");
  }

  /** Drops what has arrived of `msgId`'s response. */
  private forget(msgId: number): void {
    this.inPackets.delete(msgId);
    this.reassembler.discard(msgId);
  }

  request(req: RpcRequest, opts: RequestOptions = {}): Promise<RpcResponse> {
    const run = () => this.send(req, opts.timeoutMs ?? this.defaultTimeoutMs);
    const p = this.tail.then(run, run);
    this.tail = p.catch(() => undefined);
    return p;
  }

  private async send(req: RpcRequest, timeoutMs: number): Promise<RpcResponse> {
    if (this.closed) throw new TransportError("channel closed");
    const payload = encodeRpcRequest(req);
    const msgId = this.allocId();
    const packets = encodeFrames(msgId, payload, this.frame);
    const response = new Promise<RpcResponse>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(msgId);
        this.forget(msgId);
        reject(new TransportError(`${req.kind} timed out after ${timeoutMs} ms`));
      }, timeoutMs);
      this.pending.set(msgId, { resolve, reject, timer });
    });
    this.emit({ direction: "out", msgId, payload, packets: packets.length, summary: describeRequest(req), at: Date.now() });
    try {
      for (const pkt of packets) await this.sendPacket(pkt);
    } catch (e) {
      const p = this.pending.get(msgId);
      if (p) {
        clearTimeout(p.timer);
        this.pending.delete(msgId);
      }
      this.forget(msgId);
      throw e instanceof Error ? e : new TransportError(String(e));
    }
    return response;
  }

  /** Feed one inbound packet (HID input report / BLE notification). */
  receive(packet: Uint8Array): void {
    if (packet.length >= 1) this.inPackets.set(packet[0]!, (this.inPackets.get(packet[0]!) ?? 0) + 1);
    let msg;
    try {
      msg = this.reassembler.push(packet);
    } catch (e) {
      console.warn("[wren] dropping malformed packet", e);
      return;
    }
    if (!msg) return;
    const packetCount = this.inPackets.get(msg.msgId) ?? 1;
    this.inPackets.delete(msg.msgId);
    const p = this.pending.get(msg.msgId);
    if (!p) {
      console.warn(`[wren] unsolicited response for msg_id ${msg.msgId}`);
      return;
    }
    clearTimeout(p.timer);
    this.pending.delete(msg.msgId);
    try {
      const res = decodeRpcResponse(msg.payload);
      this.emit({
        direction: "in",
        msgId: msg.msgId,
        payload: msg.payload,
        packets: packetCount,
        summary: describeResponse(res),
        at: Date.now(),
      });
      p.resolve(res);
    } catch (e) {
      p.reject(e instanceof Error ? e : new TransportError(String(e)));
    }
  }

  close(reason = "disconnected"): void {
    this.closed = true;
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      p.reject(new TransportError(reason));
    }
    this.pending.clear();
    this.inPackets.clear();
    this.reassembler.reset();
  }
}

export class Emitter<T> {
  private listeners = new Set<(v: T) => void>();
  on(cb: (v: T) => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }
  emit(v: T): void {
    for (const cb of this.listeners) cb(v);
  }
}
