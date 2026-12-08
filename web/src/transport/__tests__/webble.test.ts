import { afterEach, describe, expect, it, vi } from "vitest";
import { BLE_CONFIG_SERVICE_UUID } from "../../protocol";
import { NoDeviceSelectedError, TransportError, WREN_BLE_REQUEST_OPTIONS, WebBleTransport, WrenClient, connectionLabel } from "..";
import { fakeBluetooth, type FakeBleOptions } from "./fakes";

function install(opts?: FakeBleOptions) {
  const bluetooth = fakeBluetooth(opts);
  vi.stubGlobal("navigator", { bluetooth });
  return bluetooth;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("WebBleTransport device discovery", () => {
  it("filters only on the Wren Config service — no name prefixes", async () => {
    const bluetooth = install();
    await new WebBleTransport().connect();
    expect(bluetooth.calls).toEqual([
      { filters: [{ services: [BLE_CONFIG_SERVICE_UUID] }], optionalServices: [BLE_CONFIG_SERVICE_UUID] },
    ]);
    expect(JSON.stringify(bluetooth.calls)).not.toContain("namePrefix");
    expect(bluetooth.calls[0]).toBe(WREN_BLE_REQUEST_OPTIONS);
  });

  it("treats a dismissed chooser as no device selected", async () => {
    install({ requestError: new DOMException("User cancelled the requestDevice() chooser.", "NotFoundError") });
    await expect(new WebBleTransport().connect()).rejects.toBeInstanceOf(NoDeviceSelectedError);
  });
});

describe("WebBleTransport gatt.connect() failures", () => {
  it('turns "Unsupported device." into guidance to use USB / Bluetooth (HID)', async () => {
    const cause = new DOMException("Unsupported device.", "NetworkError");
    install({ connectError: cause });
    const error = await new WebBleTransport().connect().then(
      () => null,
      (e: unknown) => e,
    );
    expect(error).toBeInstanceOf(TransportError);
    const { message, cause: wrapped } = error as TransportError;
    expect(wrapped).toBe(cause);
    const [headline, ...steps] = message.split("\n");
    expect(headline).toBe("Couldn't connect over direct BLE (Unsupported device).");
    expect(steps).toHaveLength(2);
    expect(steps[0]).toContain("already paired");
    expect(steps[0]).toContain("USB / Bluetooth (HID)");
    expect(steps[1]).toContain("Android");
  });

  it.each([
    ["NotSupportedError", new DOMException("GATT operation not supported.", "NotSupportedError")],
    ["NetworkError", new DOMException("Connection attempt failed.", "NetworkError")],
    ["an unnamed Unsupported device error", new Error("Unsupported device.")],
  ])("gives the same guidance for %s", async (_label, cause) => {
    install({ connectError: cause });
    await expect(new WebBleTransport().connect()).rejects.toThrow(/USB \/ Bluetooth \(HID\)/);
  });

  it("keeps unrelated errors as they are", async () => {
    const cause = new DOMException("Origin is not allowed to access the service.", "SecurityError");
    install({ connectError: cause });
    await expect(new WebBleTransport().connect()).rejects.toBe(cause);
  });
});

describe("WebBleTransport RPC", () => {
  it("round-trips requests in 20-byte packets over the Wren Config service", async () => {
    const bluetooth = install();
    const transport = new WebBleTransport();
    const info = await transport.connect();
    expect(info).toMatchObject({ kind: "ble", name: "Wren Corne", packetSize: 20 });
    expect(info.link).toBeUndefined();
    expect(connectionLabel(info)).toBe("BLE GATT");
    expect(bluetooth.services).toEqual([BLE_CONFIG_SERVICE_UUID]);

    const client = new WrenClient(transport);
    expect(await client.ping(42)).toBe(42);
    expect(await client.layer(0)).toHaveLength(42);
    expect(bluetooth.rx.written.every((p) => p.length <= 20)).toBe(true);

    await transport.disconnect();
    expect(bluetooth.gatt.connected).toBe(false);
  });
});
