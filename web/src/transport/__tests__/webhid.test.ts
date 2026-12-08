import { afterEach, describe, expect, it, vi } from "vitest";
import { USB_PID, USB_RAW_HID_USAGE, USB_RAW_HID_USAGE_PAGE, USB_VID } from "../../protocol";
import {
  NoDeviceSelectedError,
  TransportError,
  WREN_HID_FILTER,
  WebHidTransport,
  WrenClient,
  connectionLabel,
  describeRawHid,
} from "..";
import { FakeHidDevice, bleHogpCollections, fakeHid, usbCollections } from "./fakes";

type Platform = { platform?: string; userAgent?: string };

function install(devices: FakeHidDevice[], platform: Platform = {}) {
  const hid = fakeHid(devices);
  vi.stubGlobal("navigator", { hid, platform: "", userAgent: "", ...platform });
  return hid;
}

async function connect(device: FakeHidDevice, platform?: Platform) {
  const hid = install([device], platform);
  const transport = new WebHidTransport();
  const info = await transport.connect();
  return { hid, transport, info, client: new WrenClient(transport) };
}

const notAllowed = () => new DOMException("Failed to open the device.", "NotAllowedError");

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("describeRawHid", () => {
  it("reads a USB interface as report ID 0, 64 bytes", () => {
    expect(describeRawHid({ collections: usbCollections() })).toEqual({
      inputReportId: 0,
      outputReportId: 0,
      outputReportSize: 64,
      hasKeyboardCollection: false,
      link: "usb",
    });
  });

  it("reads a Bluetooth HOGP report map as report ID 3 beside a keyboard collection", () => {
    expect(describeRawHid({ collections: bleHogpCollections() })).toEqual({
      inputReportId: 3,
      outputReportId: 3,
      outputReportSize: 64,
      hasKeyboardCollection: true,
      link: "bluetooth",
    });
  });

  it("falls back to 64-byte reports when the descriptor gives no usable size", () => {
    expect(describeRawHid({ collections: usbCollections(null) }).outputReportSize).toBe(64);
    expect(describeRawHid({ collections: usbCollections(0) }).outputReportSize).toBe(64);
    expect(describeRawHid({ collections: [] })).toMatchObject({ inputReportId: 0, outputReportId: 0, outputReportSize: 64, link: "usb" });
  });

  it("sums every field of the output report", () => {
    const collections = usbCollections();
    collections[0]!.outputReports = [{ reportId: 0, items: [{ reportSize: 8, reportCount: 24 }, { reportSize: 16, reportCount: 4 }] }];
    expect(describeRawHid({ collections }).outputReportSize).toBe(32);
  });
});

describe("WebHidTransport over USB (no report ID)", () => {
  it("asks only for the Wren vendor collection", async () => {
    const { hid } = await connect(new FakeHidDevice({ collections: usbCollections() }));
    expect(hid.calls).toEqual([{ filters: [WREN_HID_FILTER] }]);
    expect(WREN_HID_FILTER).toEqual({
      vendorId: USB_VID,
      productId: USB_PID,
      usagePage: USB_RAW_HID_USAGE_PAGE,
      usage: USB_RAW_HID_USAGE,
    });
  });

  it("sends with sendReport(0, 64 bytes) and accepts input reports with ID 0", async () => {
    const device = new FakeHidDevice({ collections: usbCollections() });
    const { info, client, transport } = await connect(device);
    expect(info).toMatchObject({ kind: "hid", link: "usb", name: "Wren Corne", packetSize: 64 });
    expect(info.detail).toBe("USB 0x1209:0x5752 · Raw HID 0xFF60/0x61");
    expect(connectionLabel(info)).toBe("USB");
    expect(transport.connected).toBe(true);

    expect(await client.ping(0xdeadbeef)).toBe(0xdeadbeef);
    expect(device.sent).toHaveLength(1);
    expect(device.sent[0]!.reportId).toBe(0);
    expect(device.sent[0]!.data).toHaveLength(64);
    // msg_id 1, seq 0, 1 chunk, 6-byte payload, then zero padding.
    expect([...device.sent[0]!.data.subarray(0, 4)]).toEqual([1, 0, 1, 6]);
    expect(device.sent[0]!.data.subarray(10).every((b) => b === 0)).toBe(true);
  });

  it("loads multi-chunk responses", async () => {
    const { client } = await connect(new FakeHidDevice({ collections: usbCollections() }));
    expect(await client.layer(0)).toHaveLength(42);
  });

  it("ignores input reports carrying any other report ID", async () => {
    const device = new FakeHidDevice({ collections: usbCollections(), autoRespond: false });
    const { transport } = await connect(device);
    const pong = transport.request({ kind: "Ping", value: 7 });
    await vi.waitFor(() => expect(device.sent).toHaveLength(1));
    device.emitInput(3, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 999 })[0]!);
    device.emitInput(0, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 7 })[0]!);
    expect(await pong).toEqual({ kind: "Pong", value: 7 });
  });

  it("chunks and pads at the descriptor's report size when it is not 64 bytes", async () => {
    const device = new FakeHidDevice({ collections: usbCollections(16) });
    const { info, client } = await connect(device);
    expect(info.packetSize).toBe(16);
    // An 18-byte SetPowerPolicy no longer fits one 12-byte chunk.
    await client.setPowerPolicy({ ...(await client.powerPolicy()), short_idle_ms: 1234 });
    expect((await client.powerPolicy()).short_idle_ms).toBe(1234);
    expect(device.sent.every((r) => r.reportId === 0 && r.data.length === 16)).toBe(true);
    expect(device.sent.some((r) => r.data[2] === 2)).toBe(true);
  });

  it("reports an unplug as a disconnect", async () => {
    const device = new FakeHidDevice({ collections: usbCollections() });
    const { hid, transport } = await connect(device);
    const reasons: string[] = [];
    transport.onDisconnect((r) => reasons.push(r));
    hid.unplug(device);
    expect(reasons).toEqual(["USB device unplugged"]);
    expect(transport.connected).toBe(false);
    await expect(transport.request({ kind: "Ping", value: 1 })).rejects.toThrow("Not connected");
  });

  it("treats an empty picker result as no device selected", async () => {
    install([]);
    await expect(new WebHidTransport().connect()).rejects.toBeInstanceOf(NoDeviceSelectedError);
  });
});

describe("WebHidTransport over Bluetooth HOGP (Keyboard 1 + Consumer 2 + vendor 3)", () => {
  it("sends with sendReport(3, 64 bytes) and accepts input reports with ID 3", async () => {
    const device = new FakeHidDevice({ collections: bleHogpCollections() });
    const { info, client } = await connect(device);
    expect(info).toMatchObject({ kind: "hid", link: "bluetooth", name: "Wren Corne", packetSize: 64 });
    expect(info.detail).toBe("Bluetooth HID 0x1209:0x5752 · Raw HID 0xFF60/0x61 · report ID 3");
    expect(connectionLabel(info)).toBe("BLUETOOTH");

    expect(await client.ping(0x1234)).toBe(0x1234);
    expect(device.sent).toHaveLength(1);
    expect(device.sent[0]!.reportId).toBe(3);
    expect(device.sent[0]!.data).toHaveLength(64);
  });

  it("reads and writes a whole configuration", async () => {
    const device = new FakeHidDevice({ collections: bleHogpCollections() });
    const { client } = await connect(device);
    const info = await client.deviceInfo();
    expect(info.key_count).toBe(42);
    const layer = await client.layer(1);
    expect(layer).toHaveLength(42);
    await client.setKey(1, 0, { kind: "Transparent" });
    expect((await client.layer(1))[0]).toEqual({ kind: "Transparent" });
    expect((await client.status()).config_dirty).toBe(true);
    expect(device.sent.every((r) => r.reportId === 3 && r.data.length === 64)).toBe(true);
  });

  it("ignores keyboard (ID 1) and consumer (ID 2) input reports", async () => {
    const device = new FakeHidDevice({ collections: bleHogpCollections(), autoRespond: false });
    const { transport } = await connect(device);
    const pong = transport.request({ kind: "Ping", value: 7 });
    await vi.waitFor(() => expect(device.sent).toHaveLength(1));

    // Well-formed answers on the wrong reports must not be taken for the reply...
    device.emitInput(1, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 111 })[0]!);
    device.emitInput(2, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 222 })[0]!);
    // ...nor may ordinary typing and media keys disturb the channel.
    device.emitInput(1, new Uint8Array([0x02, 0x00, 0x04, 0, 0, 0, 0, 0]));
    device.emitInput(2, new Uint8Array([0xe9, 0x00]));
    device.emitInput(0, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 333 })[0]!);

    device.emitInput(3, FakeHidDevice.responseFrames(1, { kind: "Pong", value: 7 })[0]!);
    expect(await pong).toEqual({ kind: "Pong", value: 7 });
  });

  it("names the link when the keyboard drops off", async () => {
    const device = new FakeHidDevice({ collections: bleHogpCollections() });
    const { hid, transport } = await connect(device);
    const reasons: string[] = [];
    transport.onDisconnect((r) => reasons.push(r));
    hid.unplug(device);
    expect(reasons).toEqual(["Bluetooth keyboard disconnected"]);
  });
});

describe("WebHidTransport device.open() failures", () => {
  it("explains Input Monitoring and Karabiner / Kanata for a composite Bluetooth keyboard", async () => {
    const cause = notAllowed();
    install([new FakeHidDevice({ collections: bleHogpCollections(), openError: cause })]);
    const error = await new WebHidTransport().connect().then(
      () => null,
      (e: unknown) => e,
    );
    expect(error).toBeInstanceOf(TransportError);
    const { message, cause: wrapped } = error as TransportError;
    expect(wrapped).toBe(cause);
    const [headline, ...steps] = message.split("\n");
    expect(headline).toBe("Couldn't open Wren Corne (Failed to open the device).");
    expect(steps).toHaveLength(2);
    expect(steps[0]).toContain("System Settings → Privacy & Security → Input Monitoring");
    expect(steps[0]).toContain("fully quit and reopen the browser");
    expect(steps[1]).toContain("Karabiner-Elements");
    expect(steps[1]).toContain("Kanata");
  });

  it("gives the same guidance for a NetworkError", async () => {
    install([
      new FakeHidDevice({ collections: bleHogpCollections(), openError: new DOMException("Failed to open the device.", "NetworkError") }),
    ]);
    await expect(new WebHidTransport().connect()).rejects.toThrow(/Input Monitoring[\s\S]*Karabiner-Elements or Kanata/);
  });

  it("gives the guidance on macOS even for a plain USB interface", async () => {
    install([new FakeHidDevice({ collections: usbCollections(), openError: notAllowed() })], { platform: "MacIntel" });
    await expect(new WebHidTransport().connect()).rejects.toThrow(/Input Monitoring/);
  });

  it("leaves a USB permission failure untouched off macOS", async () => {
    const cause = notAllowed();
    install([new FakeHidDevice({ collections: usbCollections(), openError: cause })], { platform: "Linux x86_64" });
    await expect(new WebHidTransport().connect()).rejects.toBe(cause);
  });

  it("keeps the original error for non-permission failures", async () => {
    const cause = new DOMException("The device is already open.", "InvalidStateError");
    install([new FakeHidDevice({ collections: bleHogpCollections(), openError: cause })], { platform: "MacIntel" });
    await expect(new WebHidTransport().connect()).rejects.toBe(cause);
  });
});
