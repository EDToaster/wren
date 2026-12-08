/**
 * Raw HID transport (WebHID, Chromium-based desktop browsers).
 *
 * One transport covers both links the firmware exposes the vendor collection
 * (`0xFF60 / 0x61`) on:
 *
 * - **USB** — a dedicated interface whose 64-byte reports carry no report ID
 *   (WebHID report ID 0).
 * - **Bluetooth (HOGP)** — the same collection inside the keyboard's composite
 *   HID report map, next to Keyboard / Consumer, as 64-byte reports with
 *   report ID 3. The OS owns the pairing; WebHID sees it as a regular
 *   `HIDDevice` with the same VID / PID (from the BLE PnP ID).
 *
 * Report IDs and sizes are read from the device's report descriptor rather
 * than assumed, so either link works unchanged.
 */
import {
  FRAME_HEADER_LEN,
  HID_FRAME_OPTIONS,
  USB_PID,
  USB_RAW_HID_REPORT_SIZE,
  USB_RAW_HID_USAGE,
  USB_RAW_HID_USAGE_PAGE,
  USB_VID,
  type FrameOptions,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import { DEFAULT_TIMEOUT_MS, Emitter, RpcChannel } from "./channel";
import {
  NoDeviceSelectedError,
  TransportError,
  TransportUnsupportedError,
  type ConnectionInfo,
  type HidLink,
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

const GENERIC_DESKTOP_USAGE_PAGE = 0x01;
const KEYBOARD_USAGE = 0x06;
/** Largest packet the 1-byte `payload_len` frame header can describe. */
const MAX_FRAME_PACKET_SIZE = FRAME_HEADER_LEN + 0xff;
/** HOGP round-trips ride the host's BLE connection interval, so allow more slack than USB. */
const BLUETOOTH_HID_TIMEOUT_MS = 4_000;

export function isWebHidSupported(): boolean {
  return typeof navigator !== "undefined" && "hid" in navigator && !!navigator.hid;
}

const isRawHidCollection = (c: HIDCollectionInfo): boolean =>
  c.usagePage === USB_RAW_HID_USAGE_PAGE && c.usage === USB_RAW_HID_USAGE;

function isRpcInterface(device: HIDDevice): boolean {
  return device.collections.some(isRawHidCollection);
}

/** Where the Wren RPC reports live inside a `HIDDevice`'s report descriptor. */
export interface RawHidEndpoint {
  /** Report ID of keyboard -> host RPC reports (0 = descriptor uses no report IDs). */
  inputReportId: number;
  /** Report ID of host -> keyboard RPC reports. */
  outputReportId: number;
  /** Output report length in bytes, excluding the report ID. */
  outputReportSize: number;
  /** The device also carries a Generic Desktop / Keyboard collection. */
  hasKeyboardCollection: boolean;
  /** Wired USB interface, or a composite Bluetooth (HOGP) keyboard. */
  link: HidLink;
}

function reportByteLength(report: HIDReportInfo | undefined): number {
  const bits = (report?.items ?? []).reduce((n, item) => n + (item.reportSize ?? 0) * (item.reportCount ?? 0), 0);
  return Math.ceil(bits / 8);
}

/**
 * Locates the vendor Raw HID collection and reads its report IDs and output
 * report size. USB uses a dedicated interface without report IDs; Bluetooth
 * shares one report map with the keyboard, so its reports are ID-prefixed.
 */
export function describeRawHid(device: Pick<HIDDevice, "collections">): RawHidEndpoint {
  const collection = device.collections.find(isRawHidCollection);
  const inputReportId = collection?.inputReports?.[0]?.reportId ?? 0;
  const outputReportId = collection?.outputReports?.[0]?.reportId ?? 0;
  const declaredSize = reportByteLength(collection?.outputReports?.[0]);
  const outputReportSize = declaredSize > FRAME_HEADER_LEN ? declaredSize : USB_RAW_HID_REPORT_SIZE;
  const hasKeyboardCollection = device.collections.some(
    (c) => c.usagePage === GENERIC_DESKTOP_USAGE_PAGE && c.usage === KEYBOARD_USAGE,
  );
  const link: HidLink = hasKeyboardCollection || inputReportId !== 0 || outputReportId !== 0 ? "bluetooth" : "usb";
  return { inputReportId, outputReportId, outputReportSize, hasKeyboardCollection, link };
}

/** Frames are chunked at the output report size and zero-padded to fill each report. */
function frameOptionsFor(outputReportSize: number): FrameOptions {
  if (outputReportSize === USB_RAW_HID_REPORT_SIZE) return HID_FRAME_OPTIONS;
  return { packetSize: Math.min(outputReportSize, MAX_FRAME_PACKET_SIZE), pad: true };
}

function isMacOS(): boolean {
  if (typeof navigator === "undefined") return false;
  const uaData = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData;
  return /mac/i.test(uaData?.platform ?? "") || /mac/i.test(navigator.platform ?? "") || /Mac OS X/i.test(navigator.userAgent ?? "");
}

/** `device.open()` rejections that mean the OS (or another program) is holding the device. */
const OPEN_BLOCKED_ERRORS = new Set(["NotAllowedError", "NetworkError", "SecurityError"]);

/**
 * A paired Bluetooth keyboard is a single OS HID device shared with its
 * Keyboard collection. macOS therefore gates it behind Input Monitoring, and
 * key remappers that seize the keyboard (Karabiner-Elements, Kanata) lock the
 * browser out. Turn that opaque failure into next steps; pass anything else
 * through untouched.
 */
function describeOpenFailure(device: HIDDevice, endpoint: RawHidEndpoint, cause: unknown): unknown {
  const name = cause instanceof Error ? cause.name : "";
  if (!OPEN_BLOCKED_ERRORS.has(name)) return cause;
  if (endpoint.link !== "bluetooth" && !isMacOS()) return cause;
  const detail = cause instanceof Error ? cause.message.trim().replace(/\.$/, "") : "";
  return new TransportError(
    [
      `Couldn't open ${device.productName || "the keyboard"}${detail ? ` (${detail})` : ""}.`,
      "On macOS, enable this browser in System Settings → Privacy & Security → Input Monitoring, then fully quit and reopen the browser.",
      "If Karabiner-Elements or Kanata is running, pause it or turn off event modification for Wren while configuring.",
    ].join("\n"),
    { cause },
  );
}

export class WebHidTransport implements WrenTransport {
  readonly kind = "hid" as const;
  private device: HIDDevice | null = null;
  private channel: RpcChannel | null = null;
  private endpoint: RawHidEndpoint | null = null;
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
      throw new TransportUnsupportedError("WebHID is not available in this browser. Use Chrome, Edge, or Opera on desktop over HTTPS.");
    }
    let device = this.preselected;
    if (!device) {
      const picked = await navigator.hid.requestDevice({ filters: [WREN_HID_FILTER] });
      device = picked.find(isRpcInterface) ?? picked[0];
    }
    if (!device) throw new NoDeviceSelectedError("No Wren keyboard selected.");

    const endpoint = describeRawHid(device);
    if (!device.opened) {
      try {
        await device.open();
      } catch (e) {
        throw describeOpenFailure(device, endpoint, e);
      }
    }

    this.device = device;
    this.endpoint = endpoint;
    const frame = frameOptionsFor(endpoint.outputReportSize);
    const channel = new RpcChannel(
      (pkt) => this.sendReport(pkt),
      frame,
      endpoint.link === "bluetooth" ? BLUETOOTH_HID_TIMEOUT_MS : DEFAULT_TIMEOUT_MS,
    );
    channel.onTraffic((e) => this.traffic.emit(e));
    this.channel = channel;
    device.addEventListener("inputreport", this.onInputReport);
    navigator.hid.addEventListener("disconnect", this.onHidDisconnect);

    const bluetooth = endpoint.link === "bluetooth";
    this.info = {
      kind: "hid",
      link: endpoint.link,
      name: device.productName || (bluetooth ? "Wren (Bluetooth)" : "Wren (USB)"),
      packetSize: frame.packetSize,
      detail: [
        `${bluetooth ? "Bluetooth HID" : "USB"} ${hex4(device.vendorId)}:${hex4(device.productId)}`,
        `Raw HID ${hex4(USB_RAW_HID_USAGE_PAGE)}/${hex2(USB_RAW_HID_USAGE)}`,
        ...(endpoint.outputReportId !== 0 || endpoint.inputReportId !== 0 ? [`report ID ${endpoint.outputReportId}`] : []),
      ].join(" · "),
    };
    return this.info;
  }

  /** Writes one framed packet as an output report on the vendor collection. */
  private async sendReport(pkt: Uint8Array): Promise<void> {
    const { device, endpoint } = this;
    if (!device?.opened || !endpoint) throw new TransportError("HID device closed");
    let report = pkt;
    if (pkt.length !== endpoint.outputReportSize) {
      // Only reachable for descriptors larger than one frame can describe: zero-fill the tail.
      report = new Uint8Array(endpoint.outputReportSize);
      report.set(pkt);
    }
    await device.sendReport(endpoint.outputReportId, report as Uint8Array<ArrayBuffer>);
  }

  private onInputReport = (e: HIDInputReportEvent): void => {
    // A Bluetooth keyboard delivers Keyboard / Consumer reports on the same device.
    if (!this.endpoint || e.reportId !== this.endpoint.inputReportId) return;
    const view = e.data;
    this.channel?.receive(new Uint8Array(view.buffer, view.byteOffset, view.byteLength).slice());
  };

  private onHidDisconnect = (e: HIDConnectionEvent): void => {
    if (e.device !== this.device) return;
    this.teardown(this.endpoint?.link === "bluetooth" ? "Bluetooth keyboard disconnected" : "USB device unplugged");
  };

  private release(reason: string): void {
    this.channel?.close(reason);
    this.channel = null;
    this.device?.removeEventListener("inputreport", this.onInputReport);
    if (isWebHidSupported()) navigator.hid.removeEventListener("disconnect", this.onHidDisconnect);
    this.device = null;
    this.endpoint = null;
    this.info = null;
  }

  private teardown(reason: string): void {
    const wasConnected = !!this.channel;
    this.release(reason);
    if (wasConnected) this.disconnects.emit(reason);
  }

  async disconnect(): Promise<void> {
    const device = this.device;
    this.release("disconnected by user");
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
