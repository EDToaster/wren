/**
 * Hardware stand-ins for transport tests: a `HIDDevice` and a GATT peripheral
 * that both answer through `MockFirmware`, plus the two HID report layouts the
 * Wren firmware exposes (wired USB and Bluetooth HOGP).
 */
import {
  BLE_CONFIG_RPC_RX_UUID,
  BLE_CONFIG_RPC_TX_UUID,
  FrameReassembler,
  USB_PID,
  USB_RAW_HID_USAGE,
  USB_RAW_HID_USAGE_PAGE,
  USB_VID,
  decodeRpcRequest,
  encodeFrames,
  encodeRpcResponse,
  type FrameOptions,
  type RpcResponse,
} from "../../protocol";
import { MockFirmware } from "../mockFirmware";

/** One 8-bit array field of `bytes` bytes, as Chromium parses a vendor report. */
const byteArray = (bytes: number): HIDReportItem[] => [{ reportSize: 8, reportCount: bytes }];

function rawHidCollection(reportId: number, bytes: number | null): HIDCollectionInfo {
  const report = (): HIDReportInfo => ({ reportId, items: bytes === null ? undefined : byteArray(bytes) });
  return {
    usagePage: USB_RAW_HID_USAGE_PAGE,
    usage: USB_RAW_HID_USAGE,
    type: 1,
    children: [],
    inputReports: [report()],
    outputReports: [report()],
    featureReports: [],
  };
}

/** USB interface 1: the vendor collection alone, 64-byte reports, no report IDs. */
export const usbCollections = (bytes: number | null = 64): HIDCollectionInfo[] => [rawHidCollection(0, bytes)];

/** Bluetooth HOGP report map: Keyboard (ID 1) + Consumer (ID 2) + vendor Raw HID (ID 3). */
export const bleHogpCollections = (bytes: number | null = 64): HIDCollectionInfo[] => [
  {
    usagePage: 0x01,
    usage: 0x06,
    type: 1,
    children: [],
    inputReports: [{ reportId: 1, items: byteArray(8) }],
    outputReports: [{ reportId: 1, items: byteArray(1) }],
    featureReports: [],
  },
  {
    usagePage: 0x0c,
    usage: 0x01,
    type: 1,
    children: [],
    inputReports: [{ reportId: 2, items: [{ reportSize: 16, reportCount: 1 }] }],
    outputReports: [],
    featureReports: [],
  },
  rawHidCollection(3, bytes),
];

export interface SentReport {
  reportId: number;
  data: Uint8Array;
}

export interface FakeHidOptions {
  collections: HIDCollectionInfo[];
  productName?: string;
  /** Reject `open()` with this instead of opening. */
  openError?: unknown;
  /** Answer requests from `MockFirmware` on the vendor input report (default true). */
  autoRespond?: boolean;
}

export class FakeHidDevice extends EventTarget {
  opened = false;
  readonly vendorId = USB_VID;
  readonly productId = USB_PID;
  readonly productName: string;
  readonly collections: HIDCollectionInfo[];
  readonly firmware = new MockFirmware({ simulatePower: false });
  readonly sent: SentReport[] = [];
  private readonly reassembler = new FrameReassembler();
  private readonly opts: FakeHidOptions;

  constructor(opts: FakeHidOptions) {
    super();
    this.opts = opts;
    this.collections = opts.collections;
    this.productName = opts.productName ?? "Wren Corne";
  }

  private get vendor(): HIDCollectionInfo {
    return this.collections.find((c) => c.usagePage === USB_RAW_HID_USAGE_PAGE)!;
  }

  async open(): Promise<void> {
    if (this.opts.openError !== undefined) throw this.opts.openError;
    this.opened = true;
  }

  async close(): Promise<void> {
    this.opened = false;
  }

  async sendReport(reportId: number, data: BufferSource): Promise<void> {
    const bytes = new Uint8Array(ArrayBuffer.isView(data) ? data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) : data.slice(0));
    this.sent.push({ reportId, data: bytes });
    if (this.opts.autoRespond === false) return;
    // Real firmware only sees reports addressed to the vendor output report.
    if (reportId !== (this.vendor.outputReports?.[0]?.reportId ?? 0)) return;
    const msg = this.reassembler.push(bytes);
    if (!msg) return;
    const inputId = this.vendor.inputReports?.[0]?.reportId ?? 0;
    const response = this.firmware.handle(decodeRpcRequest(msg.payload));
    const frame: FrameOptions = { packetSize: bytes.length, pad: true };
    queueMicrotask(() => {
      for (const pkt of encodeFrames(msg.msgId, encodeRpcResponse(response), frame)) this.emitInput(inputId, pkt);
    });
  }

  /** Delivers one input report, as the browser would for any collection on the device. */
  emitInput(reportId: number, bytes: Uint8Array): void {
    const data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.dispatchEvent(Object.assign(new Event("inputreport"), { device: this, reportId, data }));
  }

  /** Frames `response` the way the keyboard would answer `msgId`. */
  static responseFrames(msgId: number, response: RpcResponse, packetSize = 64): Uint8Array[] {
    return encodeFrames(msgId, encodeRpcResponse(response), { packetSize, pad: true });
  }

  asHidDevice(): HIDDevice {
    return this as unknown as HIDDevice;
  }
}

/** `navigator.hid` whose picker hands back `devices`. */
export function fakeHid(devices: FakeHidDevice[]) {
  const picked = devices.map((d) => d.asHidDevice());
  const calls: (HIDDeviceRequestOptions | undefined)[] = [];
  const hid = Object.assign(new EventTarget(), {
    calls,
    requestDevice: async (options?: HIDDeviceRequestOptions) => {
      calls.push(options);
      return picked;
    },
    getDevices: async () => picked,
    /** Fires the `disconnect` event Chromium raises when a device goes away. */
    unplug(device: FakeHidDevice) {
      hid.dispatchEvent(Object.assign(new Event("disconnect"), { device }));
    },
  });
  return hid;
}

class FakeCharacteristic extends EventTarget {
  value: DataView | null = null;
  readonly properties = { writeWithoutResponse: true };
  readonly written: Uint8Array[] = [];
  onWrite: (bytes: Uint8Array) => void = () => undefined;

  constructor(readonly uuid: string) {
    super();
  }

  async writeValueWithoutResponse(data: BufferSource): Promise<void> {
    const bytes = new Uint8Array(ArrayBuffer.isView(data) ? data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) : data.slice(0));
    this.written.push(bytes);
    this.onWrite(bytes);
  }

  async writeValueWithResponse(data: BufferSource): Promise<void> {
    await this.writeValueWithoutResponse(data);
  }

  async startNotifications(): Promise<this> {
    return this;
  }

  async stopNotifications(): Promise<this> {
    return this;
  }

  notify(bytes: Uint8Array): void {
    this.value = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.dispatchEvent(new Event("characteristicvaluechanged"));
  }
}

export interface FakeBleOptions {
  name?: string;
  /** Reject `gatt.connect()` with this. */
  connectError?: unknown;
  /** Reject `requestDevice()` with this (e.g. the chooser being dismissed). */
  requestError?: unknown;
}

/** `navigator.bluetooth` exposing one Wren Config GATT peripheral backed by `MockFirmware`. */
export function fakeBluetooth(opts: FakeBleOptions = {}) {
  const firmware = new MockFirmware({ simulatePower: false });
  const reassembler = new FrameReassembler();
  const rx = new FakeCharacteristic(BLE_CONFIG_RPC_RX_UUID);
  const tx = new FakeCharacteristic(BLE_CONFIG_RPC_TX_UUID);
  rx.onWrite = (bytes) => {
    const msg = reassembler.push(bytes);
    if (!msg) return;
    const response = firmware.handle(decodeRpcRequest(msg.payload));
    queueMicrotask(() => {
      for (const pkt of encodeFrames(msg.msgId, encodeRpcResponse(response), { packetSize: 244, pad: false })) tx.notify(pkt);
    });
  };
  const services: string[] = [];
  const gatt = {
    connected: false,
    async connect() {
      if (opts.connectError !== undefined) throw opts.connectError;
      gatt.connected = true;
      return gatt;
    },
    disconnect() {
      gatt.connected = false;
    },
    async getPrimaryService(uuid: string) {
      services.push(uuid);
      return { getCharacteristic: async (id: string) => (id === BLE_CONFIG_RPC_RX_UUID ? rx : tx) };
    },
  };
  const device = Object.assign(new EventTarget(), { name: opts.name ?? "Wren Corne", gatt });
  const calls: (RequestDeviceOptions | undefined)[] = [];
  const bluetooth = {
    calls,
    services,
    rx,
    gatt,
    requestDevice: async (options?: RequestDeviceOptions) => {
      calls.push(options);
      if (opts.requestError !== undefined) throw opts.requestError;
      return device;
    },
  };
  return bluetooth;
}
