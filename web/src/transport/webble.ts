/**
 * Direct BLE GATT transport (Web Bluetooth, Chromium-based browsers).
 *
 * This talks straight to the Wren Config GATT service, so it only suits a
 * keyboard the browser can discover by its advertisement: one that is not
 * already paired with this computer, or Chrome on Android. A keyboard paired
 * with a desktop OS should use `WebHidTransport` instead — on macOS Chromium
 * cannot scan for an already-connected BLE keyboard, and the system's own
 * entry for it is not GATT-connectable ("Unsupported device.").
 */
import {
  BLE_CONFIG_RPC_RX_UUID,
  BLE_CONFIG_RPC_TX_UUID,
  BLE_CONFIG_SERVICE_UUID,
  BLE_DEFAULT_ATT_MTU,
  bleFrameOptions,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import { Emitter, RpcChannel } from "./channel";
import {
  NoDeviceSelectedError,
  TransportError,
  TransportUnsupportedError,
  type ConnectionInfo,
  type RequestOptions,
  type TrafficEvent,
  type WrenTransport,
} from "./types";

export function isWebBluetoothSupported(): boolean {
  return typeof navigator !== "undefined" && "bluetooth" in navigator && !!navigator.bluetooth;
}

/**
 * Discover strictly by the advertised Wren Config service. Name-prefix filters
 * would also match the OS's entry for an already-paired keyboard, which shows
 * up in the picker but can never be opened over GATT.
 */
export const WREN_BLE_REQUEST_OPTIONS: RequestDeviceOptions = {
  filters: [{ services: [BLE_CONFIG_SERVICE_UUID] }],
  optionalServices: [BLE_CONFIG_SERVICE_UUID],
};

const GATT_CONNECT_REJECTIONS = new Set(["NotSupportedError", "NetworkError"]);

/** Explains a `gatt.connect()` rejection that points at the wrong connection path. */
function describeGattConnectFailure(cause: unknown): unknown {
  const name = cause instanceof Error ? cause.name : "";
  const detail = cause instanceof Error ? cause.message.trim() : String(cause);
  if (!GATT_CONNECT_REJECTIONS.has(name) && !/unsupported device/i.test(detail)) return cause;
  return new TransportError(
    [
      `Couldn't connect over direct BLE${detail ? ` (${detail.replace(/\.$/, "")})` : ""}.`,
      "On macOS and other desktops, a keyboard that is already paired with the computer connects through USB / Bluetooth (HID) instead.",
      "Direct BLE (GATT) is for a keyboard that isn't paired here, or for Android.",
    ].join("\n"),
    { cause },
  );
}

export interface WebBleOptions {
  /**
   * ATT MTU assumed for host -> keyboard writes. Web Bluetooth does not expose
   * the negotiated MTU, so we default to the always-safe 23 (20-byte packets).
   * Inbound notifications are reassembled at whatever size the firmware uses.
   */
  attMtu?: number;
  timeoutMs?: number;
}

export class WebBleTransport implements WrenTransport {
  readonly kind = "ble" as const;
  private device: BluetoothDevice | null = null;
  private rx: BluetoothRemoteGATTCharacteristic | null = null;
  private tx: BluetoothRemoteGATTCharacteristic | null = null;
  private channel: RpcChannel | null = null;
  private disconnects = new Emitter<string>();
  private traffic = new Emitter<TrafficEvent>();
  info: ConnectionInfo | null = null;

  constructor(private readonly opts: WebBleOptions = {}) {}

  get connected(): boolean {
    return !!this.device?.gatt?.connected && !!this.channel;
  }

  async connect(): Promise<ConnectionInfo> {
    if (!isWebBluetoothSupported()) {
      throw new TransportUnsupportedError(
        "Web Bluetooth is not available in this browser. Use Chrome or Edge (desktop / Android) over HTTPS.",
      );
    }
    let device: BluetoothDevice;
    try {
      device = await navigator.bluetooth.requestDevice(WREN_BLE_REQUEST_OPTIONS);
    } catch (e) {
      // Chromium rejects with NotFoundError when the chooser is dismissed.
      if (e instanceof Error && e.name === "NotFoundError") throw new NoDeviceSelectedError();
      throw e;
    }
    if (!device.gatt) throw new TransportError("Selected device has no GATT server.");
    let server: BluetoothRemoteGATTServer;
    try {
      server = await device.gatt.connect();
    } catch (e) {
      throw describeGattConnectFailure(e);
    }
    const service = await server.getPrimaryService(BLE_CONFIG_SERVICE_UUID);
    const rx = await service.getCharacteristic(BLE_CONFIG_RPC_RX_UUID);
    const tx = await service.getCharacteristic(BLE_CONFIG_RPC_TX_UUID);
    await tx.startNotifications();

    this.device = device;
    this.rx = rx;
    this.tx = tx;
    const frame = bleFrameOptions(this.opts.attMtu ?? BLE_DEFAULT_ATT_MTU);
    const channel = new RpcChannel(
      async (pkt) => {
        const char = this.rx;
        if (!char) throw new TransportError("BLE characteristic unavailable");
        const data = pkt as Uint8Array<ArrayBuffer>;
        if (char.properties.writeWithoutResponse) await char.writeValueWithoutResponse(data);
        else await char.writeValueWithResponse(data);
      },
      frame,
      this.opts.timeoutMs ?? 4_000,
    );
    channel.onTraffic((e) => this.traffic.emit(e));
    this.channel = channel;
    tx.addEventListener("characteristicvaluechanged", this.onNotify);
    device.addEventListener("gattserverdisconnected", this.onGattDisconnected);

    this.info = {
      kind: "ble",
      name: device.name || "Wren (BLE)",
      packetSize: frame.packetSize,
      detail: `BLE GATT ${BLE_CONFIG_SERVICE_UUID.slice(0, 8)}… · ${frame.packetSize} B packets`,
    };
    return this.info;
  }

  private onNotify = (e: Event): void => {
    const view = (e.target as BluetoothRemoteGATTCharacteristic).value;
    if (!view) return;
    this.channel?.receive(new Uint8Array(view.buffer, view.byteOffset, view.byteLength).slice());
  };

  private onGattDisconnected = (): void => {
    const had = !!this.channel;
    this.cleanup("BLE link lost");
    if (had) this.disconnects.emit("BLE link lost");
  };

  private cleanup(reason: string): void {
    this.channel?.close(reason);
    this.channel = null;
    this.tx?.removeEventListener("characteristicvaluechanged", this.onNotify);
    this.device?.removeEventListener("gattserverdisconnected", this.onGattDisconnected);
    this.rx = null;
    this.tx = null;
    this.info = null;
  }

  async disconnect(): Promise<void> {
    const device = this.device;
    try {
      await this.tx?.stopNotifications();
    } catch {
      /* link may already be down */
    }
    this.cleanup("disconnected by user");
    this.device = null;
    device?.gatt?.disconnect();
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
