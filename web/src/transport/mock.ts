/**
 * Demo / test transport. Every request travels the REAL wire path:
 *
 *   encodeRpcRequest -> encodeFrames -> FrameReassembler -> decodeRpcRequest
 *     -> MockFirmware.handle
 *   -> encodeRpcResponse -> encodeFrames -> FrameReassembler -> decodeRpcResponse
 *
 * so demo mode and unit tests exercise the full postcard + framing codec.
 */
import {
  FrameReassembler,
  HID_FRAME_OPTIONS,
  decodeRpcRequest,
  encodeFrames,
  encodeRpcResponse,
  type FrameOptions,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import { Emitter, RpcChannel } from "./channel";
import { MockFirmware, type MockFirmwareOptions } from "./mockFirmware";
import { TransportError, type ConnectionInfo, type RequestOptions, type TrafficEvent, type WrenTransport } from "./types";

export interface MockTransportOptions extends MockFirmwareOptions {
  /** Packet framing for both directions (default: 64-byte padded HID). */
  frame?: FrameOptions;
  /** Simulated one-way latency in ms (0 = microtask). */
  latencyMs?: number;
  firmware?: MockFirmware;
}

export interface WireStats {
  packetsOut: number;
  packetsIn: number;
  bytesOut: number;
  bytesIn: number;
}

export class MockWrenTransport implements WrenTransport {
  readonly kind = "mock" as const;
  readonly firmware: MockFirmware;
  readonly stats: WireStats = { packetsOut: 0, packetsIn: 0, bytesOut: 0, bytesIn: 0 };
  /** Raw packets observed on the simulated wire (most recent last, capped). */
  readonly wireLog: { direction: "out" | "in"; packet: Uint8Array }[] = [];
  private channel: RpcChannel | null = null;
  private readonly frame: FrameOptions;
  private readonly latencyMs: number;
  private fwReassembler = new FrameReassembler();
  private disconnects = new Emitter<string>();
  private traffic = new Emitter<TrafficEvent>();
  info: ConnectionInfo | null = null;

  constructor(opts: MockTransportOptions = {}) {
    this.firmware = opts.firmware ?? new MockFirmware(opts);
    this.frame = opts.frame ?? HID_FRAME_OPTIONS;
    this.latencyMs = opts.latencyMs ?? 0;
  }

  get connected(): boolean {
    return !!this.channel;
  }

  async connect(): Promise<ConnectionInfo> {
    const channel = new RpcChannel((pkt) => this.deliverToFirmware(pkt), this.frame);
    channel.onTraffic((e) => this.traffic.emit(e));
    this.channel = channel;
    this.fwReassembler.reset();
    this.info = {
      kind: "mock",
      name: "Wren Corne (demo)",
      packetSize: this.frame.packetSize,
      detail: `Simulated ${this.frame.pad ? "USB Raw HID" : "BLE GATT"} · ${this.frame.packetSize} B packets`,
    };
    return this.info;
  }

  async disconnect(): Promise<void> {
    this.channel?.close("disconnected by user");
    this.channel = null;
    this.info = null;
  }

  request(req: RpcRequest, opts?: RequestOptions): Promise<RpcResponse> {
    if (!this.channel) return Promise.reject(new TransportError("Not connected"));
    return this.channel.request(req, opts);
  }

  onDisconnect(cb: (reason: string) => void): () => void {
    return this.disconnects.on(cb);
  }

  onTraffic(cb: (e: TrafficEvent) => void): () => void {
    return this.traffic.on(cb);
  }

  private log(direction: "out" | "in", packet: Uint8Array): void {
    this.wireLog.push({ direction, packet });
    if (this.wireLog.length > 256) this.wireLog.shift();
    if (direction === "out") {
      this.stats.packetsOut++;
      this.stats.bytesOut += packet.length;
    } else {
      this.stats.packetsIn++;
      this.stats.bytesIn += packet.length;
    }
  }

  private delay(): Promise<void> {
    return this.latencyMs > 0
      ? new Promise((r) => setTimeout(r, this.latencyMs))
      : new Promise((r) => queueMicrotask(r));
  }

  /** "Firmware" side of the simulated wire. */
  private async deliverToFirmware(packet: Uint8Array): Promise<void> {
    if (this.frame.pad && packet.length !== this.frame.packetSize) {
      throw new TransportError(`HID report must be ${this.frame.packetSize} bytes`);
    }
    this.log("out", packet);
    const msg = this.fwReassembler.push(packet.slice());
    if (!msg) return;

    let response: RpcResponse;
    try {
      response = this.firmware.handle(decodeRpcRequest(msg.payload));
    } catch {
      response = { kind: "Error", error: "CodecError" };
    }
    const packets = encodeFrames(msg.msgId, encodeRpcResponse(response), this.frame);
    void this.delay().then(() => {
      for (const pkt of packets) {
        this.log("in", pkt);
        this.channel?.receive(pkt);
      }
      if (this.firmware.rebootRequested) {
        this.firmware.reboot();
        const ch = this.channel;
        this.channel = null;
        this.info = null;
        ch?.close("Keyboard rebooted into bootloader");
        this.disconnects.emit("Keyboard rebooted into UF2 bootloader (simulated)");
      }
    });
  }
}
