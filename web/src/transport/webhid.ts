/** USB Raw HID transport (WebHID, Chromium-based browsers). */
import {
  HID_FRAME_OPTIONS,
  USB_PID,
  USB_RAW_HID_USAGE,
  USB_RAW_HID_USAGE_PAGE,
  USB_VID,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import { Emitter, RpcChannel } from "./channel";
import {
  TransportError,
  TransportUnsupportedError,
  type ConnectionInfo,
  type RequestOptions,
  type TrafficEvent,
  type WrenTransport,
} from "./types";

export const WREN_HID_FILTER: HIDDeviceFilter = {
  vendorId: USB_VID,
  productId: USB_PID,
  usagePage: USB_RAW_HID_USAGE_PAGE,
  usage: USB_RAW_HID_USAGE,
};

/** Raw HID reports carry no report ID. */
const RAW_HID_REPORT_ID = 0;

export function isWebHidSupported(): boolean {
  return typeof navigator !== "undefined" && "hid" in navigator && !!navigator.hid;
}

function isRpcInterface(device: HIDDevice): boolean {
  return device.collections.some((c) => c.usagePage === USB_RAW_HID_USAGE_PAGE && c.usage === USB_RAW_HID_USAGE);
}

export class WebHidTransport implements WrenTransport {
  readonly kind = "usb" as const;
  private device: HIDDevice | null = null;
  private channel: RpcChannel | null = null;
  private disconnects = new Emitter<string>();
  private traffic = new Emitter<TrafficEvent>();
  info: ConnectionInfo | null = null;

  constructor(private readonly preselected?: HIDDevice) {}

  get connected(): boolean {
    return !!this.device?.opened && !!this.channel;
  }

  /** Previously authorized Wren devices (no permission prompt needed). */
  static async authorizedDevices(): Promise<HIDDevice[]> {
    if (!isWebHidSupported()) return [];
    const devices = await navigator.hid.getDevices();
    return devices.filter((d) => d.vendorId === USB_VID && d.productId === USB_PID && isRpcInterface(d));
  }

  async connect(): Promise<ConnectionInfo> {
    if (!isWebHidSupported()) {
      throw new TransportUnsupportedError("WebHID is not available in this browser. Use Chrome, Edge, or Opera over HTTPS.");
    }
    let device = this.preselected;
    if (!device) {
      const picked = await navigator.hid.requestDevice({ filters: [WREN_HID_FILTER] });
      device = picked.find(isRpcInterface) ?? picked[0];
    }
    if (!device) throw new TransportError("No Wren keyboard selected.");
    if (!device.opened) await device.open();

    this.device = device;
    const channel = new RpcChannel(async (pkt) => {
      if (!this.device?.opened) throw new TransportError("HID device closed");
      await this.device.sendReport(RAW_HID_REPORT_ID, pkt as Uint8Array<ArrayBuffer>);
    }, HID_FRAME_OPTIONS);
    channel.onTraffic((e) => this.traffic.emit(e));
    this.channel = channel;
    device.addEventListener("inputreport", this.onInputReport);
    navigator.hid.addEventListener("disconnect", this.onHidDisconnect);

    this.info = {
      kind: "usb",
      name: device.productName || "Wren (USB)",
      packetSize: HID_FRAME_OPTIONS.packetSize,
      detail: `USB ${hex4(device.vendorId)}:${hex4(device.productId)} · Raw HID ${hex4(USB_RAW_HID_USAGE_PAGE)}/${hex2(USB_RAW_HID_USAGE)}`,
    };
    return this.info;
  }

  private onInputReport = (e: HIDInputReportEvent): void => {
    const view = e.data;
    this.channel?.receive(new Uint8Array(view.buffer, view.byteOffset, view.byteLength).slice());
  };

  private onHidDisconnect = (e: HIDConnectionEvent): void => {
    if (e.device === this.device) this.teardown("USB device unplugged");
  };

  private teardown(reason: string): void {
    const wasConnected = !!this.channel;
    this.channel?.close(reason);
    this.channel = null;
    this.device?.removeEventListener("inputreport", this.onInputReport);
    if (isWebHidSupported()) navigator.hid.removeEventListener("disconnect", this.onHidDisconnect);
    this.device = null;
    this.info = null;
    if (wasConnected) this.disconnects.emit(reason);
  }

  async disconnect(): Promise<void> {
    const device = this.device;
    this.channel?.close("disconnected by user");
    this.channel = null;
    this.device?.removeEventListener("inputreport", this.onInputReport);
    if (isWebHidSupported()) navigator.hid.removeEventListener("disconnect", this.onHidDisconnect);
    this.device = null;
    this.info = null;
    if (device?.opened) await device.close();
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
}

const hex4 = (n: number) => `0x${n.toString(16).toUpperCase().padStart(4, "0")}`;
const hex2 = (n: number) => `0x${n.toString(16).toUpperCase().padStart(2, "0")}`;
