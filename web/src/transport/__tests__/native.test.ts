import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { FrameReassembler, decodeRpcRequest, encodeFrames, encodeRpcResponse } from "../../protocol";
import { MockFirmware, NoDeviceSelectedError, WrenClient } from "..";
import { NativeTransport, type NativeChoice } from "../native";

vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke: vi.fn() }));

const usb: NativeChoice = { id: 1, link: "usb", name: "Wren", detail: "USB" };
const paired: NativeChoice = { ...usb, id: 2, link: "bluetooth" };
const gatt: NativeChoice = { ...usb, id: 3, link: "gatt" };
const ipc = vi.mocked(invoke);

beforeEach(() => { ipc.mockReset(); });

describe("native Wren RPC", () => {
  it.each([usb, paired, gatt])("round trips a multi-frame layer via $link", async (device) => {
    const firmware = new MockFirmware({ simulatePower: false });
    const hid = device.link !== "gatt";
    const transport = new NativeTransport(hid ? "hid" : "ble", async () => null);
    const traffic: string[] = [];
    transport.onTraffic((e) => traffic.push(e.direction));
    ipc.mockResolvedValueOnce([device]).mockResolvedValueOnce(undefined);
    await transport.connect();
    const frame = { packetSize: hid ? 64 : 20, pad: hid };
    ipc.mockImplementationOnce(async (_cmd, args) => {
      const { packets, id } = args as { packets: number[][]; id: number };
      expect(id).toBe(device.id);
      const decoder = new FrameReassembler();
      for (const packet of packets) {
        expect(packet.length).toBe(hid ? 64 : packet[3]! + 4);
        const request = decoder.push(Uint8Array.from(packet));
        if (!request) continue;
        const reply = firmware.handle(decodeRpcRequest(request.payload));
        const frames = encodeFrames(request.msgId, encodeRpcResponse(reply), frame);
        expect(frames.length).toBeGreaterThan(1);
        return frames.map((p) => [...p]);
      }
      throw new Error("incomplete request");
    });
    expect(await new WrenClient(transport).layer(0)).toHaveLength(42);
    expect(traffic).toEqual(["out", "in"]);
    ipc.mockResolvedValueOnce(undefined);
    await transport.disconnect();
    expect(ipc).toHaveBeenLastCalledWith("close_device", { id: device.id });
  });

  it("opens only the selected device and closes the channel on link loss", async () => {
    ipc.mockResolvedValueOnce([usb, paired]).mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce("Device removed").mockResolvedValueOnce(undefined);
    const transport = new NativeTransport("hid", async (choices) => choices[1]!);
    const lost = vi.fn();
    transport.onDisconnect(lost);
    expect((await transport.connect()).link).toBe("bluetooth");
    expect(ipc).toHaveBeenCalledWith("open_device", { id: paired.id });
    await expect(new WrenClient(transport).status()).rejects.toThrow("Device removed");
    expect(lost).toHaveBeenCalledWith("Device removed");
    expect(transport.connected).toBe(false);
  });

  it("releases picker handles on cancel without opening a device", async () => {
    ipc.mockResolvedValueOnce([usb, paired]).mockResolvedValueOnce(undefined);
    const transport = new NativeTransport("hid", async () => null);
    await expect(transport.connect()).rejects.toThrow(NoDeviceSelectedError);
    expect(ipc.mock.calls.map(([cmd]) => cmd)).toEqual(["discover", "close_device"]);
  });
});
