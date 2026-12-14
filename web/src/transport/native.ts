import { invoke, isTauri } from "@tauri-apps/api/core";
import { BLE_DEFAULT_ATT_MTU, HID_FRAME_OPTIONS, bleFrameOptions, type RpcRequest, type RpcResponse } from "../protocol";
import { Emitter, RpcChannel } from "./channel";
import {
  NoDeviceSelectedError, TransportError,
  type ConnectionInfo, type HidLink, type RequestOptions, type TrafficEvent, type WrenTransport,
} from "./types";

export const desktop = isTauri();

export interface NativeChoice {
  id: number;
  name: string;
  link: HidLink | "gatt";
  detail: string;
}

export type PickDevice = (choices: NativeChoice[]) => Promise<NativeChoice | null>;

export class NativeTransport implements WrenTransport {
  info: ConnectionInfo | null = null;
  private channel: RpcChannel | null = null;
  private id: number | null = null;
  private disconnects = new Emitter<string>();
  private traffic = new Emitter<TrafficEvent>();

  constructor(readonly kind: "hid" | "ble", private readonly pick: PickDevice) {}

  get connected() { return this.channel !== null; }

  async connect(): Promise<ConnectionInfo> {
    const choices = await invoke<NativeChoice[]>("discover", { kind: this.kind });
    if (!choices.length) {
      throw new TransportError(this.kind === "hid"
        ? "No Wren HID interface found.\nPlug in the left half or check HID permissions. For a paired keyboard, try Direct BLE."
        : "No Wren configuration service found.\nCheck that Bluetooth is on and Wren is connected or advertising.");
    }
    const choice = choices.length === 1 ? choices[0] : await this.pick(choices);
    if (!choice) {
      await invoke("close_device", { id: choices[0]!.id });
      throw new NoDeviceSelectedError();
    }
    const { id, link, name, detail } = choice;
    await invoke("open_device", { id });
    this.id = id;
    const frame = this.kind === "hid" ? HID_FRAME_OPTIONS : bleFrameOptions(BLE_DEFAULT_ATT_MTU);
    // RpcChannel serializes requests. Batch their frames into one IPC call,
    // keeping codec, message IDs, timeouts and the wire inspector shared.
    let packets: number[][] = [];
    const channel = new RpcChannel(async (packet) => {
      packets.push(Array.from(packet));
      if (packet[1]! + 1 !== packet[2]) return;
      const batch = packets;
      packets = [];
      void invoke<number[][]>("exchange", { id, packets: batch }).then((reply) => {
        if (channel === this.channel) for (const bytes of reply) channel.receive(Uint8Array.from(bytes));
      }).catch((error) => {
        if (channel !== this.channel) return;
        const reason = String(error);
        void this.disconnect(reason);
        this.disconnects.emit(reason);
      });
    }, frame, 5_000);
    channel.onTraffic((event) => this.traffic.emit(event));
    this.channel = channel;
    this.info = { kind: this.kind, name, link: link === "gatt" ? undefined : link, packetSize: frame.packetSize, detail };
    return this.info;
  }

  async disconnect(reason = "Disconnected"): Promise<void> {
    const id = this.id;
    this.channel?.close(reason);
    this.channel = null;
    this.info = null;
    this.id = null;
    if (id !== null) await invoke("close_device", { id }).catch(() => undefined);
  }

  request(req: RpcRequest, opts?: RequestOptions): Promise<RpcResponse> {
    if (!this.channel) return Promise.reject(new TransportError("Not connected"));
    return this.channel.request(req, opts);
  }

  onDisconnect(cb: (reason: string) => void) { return this.disconnects.on(cb); }
  onTraffic(cb: (event: TrafficEvent) => void) { return this.traffic.on(cb); }
}
