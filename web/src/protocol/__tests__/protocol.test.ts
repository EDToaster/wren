import { describe, expect, it } from "vitest";
import {
  BLE_CONFIG_RPC_RX_UUID,
  BLE_CONFIG_RPC_TX_UUID,
  BLE_CONFIG_SERVICE_UUID,
  BLE_SPLIT_CENTRAL_TO_PERIPHERAL_UUID,
  BLE_SPLIT_PERIPHERAL_TO_CENTRAL_UUID,
  BLE_SPLIT_SERVICE_UUID,
  CORNE_KEY_COUNT,
  DEFAULT_POWER_POLICY,
  DEFAULT_DONGLE_POWER,
  validatePowerPolicy,
  validateDonglePower,
  encodeDonglePower,
  decodeDonglePower,
  FrameReassembler,
  FramingError,
  HID_FRAME_OPTIONS,
  HML_PROFILE,
  HMR_PROFILE,
  LEFT_HAND_MASK,
  MAX_RPC_PAYLOAD,
  PostcardError,
  PostcardReader,
  PostcardWriter,
  RIGHT_HAND_MASK,
  USB_PID,
  USB_RAW_HID_REPORT_SIZE,
  USB_RAW_HID_USAGE,
  USB_RAW_HID_USAGE_PAGE,
  USB_VID,
  bleChunkSize,
  bleFrameOptions,
  chordLabel,
  decodeAction,
  decodeComboDef,
  decodeHoldTapProfile,
  decodeLinkDiagnostics,
  decodePowerPolicy,
  decodeRpcRequest,
  decodeRpcResponse,
  decodeSplitCentralCommand,
  decodeSplitPeripheralEvent,
  defaultCorneLayers,
  encodeAction,
  encodeComboDef,
  encodeFrames,
  encodeHoldTapProfile,
  encodeLinkDiagnostics,
  encodeLiveStatus,
  encodePowerPolicy,
  encodeRpcRequest,
  encodeRpcResponse,
  encodeSplitCentralCommand,
  encodeSplitPeripheralEvent,
  fromHex,
  kc,
  keyInfo,
  keyLabel,
  maskToPositions,
  searchKeycodes,
  toHex,
  wrenUuid,
  ACTION_VARIANTS,
  MAX_BT_PROFILES,
  actionLabel,
  validateAction,
  type Action,
  type HoldTapProfile,
  type PowerPolicy,
  type RpcResponse,
} from "../index";
import { convertAction } from "../../components/ActionEditor";
import {
  MockWrenTransport,
  WrenClient,
  RpcRemoteError,
  MockFirmware,
  UnexpectedResponseError,
  type WrenTransport,
} from "../../transport";
import {
  ACTION_VECTORS,
  DEFAULT_POWER_POLICY_HEX,
  HML_HEX,
  HMR_HEX,
  REQUEST_VECTORS,
  RESPONSE_VECTORS,
  SAMPLE_COMBO,
  SAMPLE_COMBO_HEX,
  SAMPLE_DIAGNOSTICS,
  SAMPLE_DIAGNOSTICS_HEX,
  SAMPLE_RECONNECT,
  SAMPLE_RECONNECT_HEX,
  SAMPLE_STATUS,
  SAMPLE_STATUS_HEX,
  SPLIT_COMMAND_VECTORS,
  SPLIT_EVENT_VECTORS,
  WORST_CASE_DIAGNOSTICS,
} from "./vectors";

const hex = (b: Uint8Array) => toHex(b);
const w = () => new PostcardWriter();

describe("constants", () => {
  it("matches docs/protocol.md", () => {
    expect(USB_VID).toBe(0x1209);
    expect(USB_PID).toBe(0x5752);
    expect(USB_RAW_HID_USAGE_PAGE).toBe(0xff60);
    expect(USB_RAW_HID_USAGE).toBe(0x61);
    expect(USB_RAW_HID_REPORT_SIZE).toBe(64);
    expect(MAX_RPC_PAYLOAD).toBe(512);
    expect(BLE_CONFIG_SERVICE_UUID).toBe("5752454e-0001-4000-8000-00805f9b34fb");
    expect(BLE_CONFIG_RPC_RX_UUID).toBe("5752454e-0002-4000-8000-00805f9b34fb");
    expect(BLE_CONFIG_RPC_TX_UUID).toBe("5752454e-0003-4000-8000-00805f9b34fb");
    expect(BLE_SPLIT_SERVICE_UUID).toBe("5752454e-0100-4000-8000-00805f9b34fb");
    expect(BLE_SPLIT_PERIPHERAL_TO_CENTRAL_UUID).toBe("5752454e-0101-4000-8000-00805f9b34fb");
    expect(BLE_SPLIT_CENTRAL_TO_PERIPHERAL_UUID).toBe("5752454e-0102-4000-8000-00805f9b34fb");
    expect(wrenUuid(0x0102)).toBe(BLE_SPLIT_CENTRAL_TO_PERIPHERAL_UUID);
  });
});

describe("postcard primitives", () => {
  it("encodes LEB128 varints for u16/u32", () => {
    expect(hex(w().u16(0).finish())).toBe("00");
    expect(hex(w().u16(127).finish())).toBe("7f");
    expect(hex(w().u16(128).finish())).toBe("80 01");
    expect(hex(w().u16(300).finish())).toBe("ac 02");
    expect(hex(w().u16(0xffff).finish())).toBe("ff ff 03");
    expect(hex(w().u32(2_000).finish())).toBe("d0 0f");
    expect(hex(w().u32(15_000).finish())).toBe("98 75");
    expect(hex(w().u32(3_600_000).finish())).toBe("80 dd db 01");
    expect(hex(w().u32(0xffff_ffff).finish())).toBe("ff ff ff ff 0f");
  });

  it("encodes u64 masks as varints", () => {
    expect(hex(w().u64(0n).finish())).toBe("00");
    expect(hex(w().u64(1n << 41n).finish())).toBe("80 80 80 80 80 40");
    expect(hex(w().u64(1n << 42n).finish())).toBe("80 80 80 80 80 80 01");
    expect(hex(w().u64(RIGHT_HAND_MASK).finish())).toBe("c0 9f f0 87 fc 71");
    expect(hex(w().u64(LEFT_HAND_MASK).finish())).toBe("bf e0 8f f8 83 0e");
    expect(hex(w().u64((1n << 64n) - 1n).finish())).toBe("ff ff ff ff ff ff ff ff ff 01");
    expect(new PostcardReader(fromHex("ff ff ff ff ff ff ff ff ff 01")).u64()).toBe((1n << 64n) - 1n);
  });

  it("encodes i8 as a raw two's complement byte (not zigzag)", () => {
    expect(hex(w().i8(-4).finish())).toBe("fc");
    expect(hex(w().i8(0).finish())).toBe("00");
    expect(hex(w().i8(8).finish())).toBe("08");
    expect(hex(w().i8(-128).finish())).toBe("80");
    expect(hex(w().i8(127).finish())).toBe("7f");
    expect(new PostcardReader(fromHex("fc")).i8()).toBe(-4);
    expect(new PostcardReader(fromHex("d8")).i8()).toBe(-40);
  });

  it("zigzag-encodes wider signed ints", () => {
    expect(hex(w().i16(0).finish())).toBe("00");
    expect(hex(w().i16(-1).finish())).toBe("01");
    expect(hex(w().i16(1).finish())).toBe("02");
    expect(hex(w().i16(-64).finish())).toBe("7f");
    expect(hex(w().i16(64).finish())).toBe("80 01");
    expect(hex(w().i32(-2147483648).finish())).toBe("ff ff ff ff 0f");
    expect(hex(w().i64(-1n).finish())).toBe("01");
    expect(new PostcardReader(fromHex("80 01")).i16()).toBe(64);
    expect(new PostcardReader(fromHex("7f")).i32()).toBe(-64);
    expect(new PostcardReader(fromHex("03")).i64()).toBe(-2n);
  });

  it("encodes bool, Option and Vec", () => {
    expect(hex(w().bool(true).bool(false).finish())).toBe("01 00");
    expect(hex(w().option<number>(null, (x, v) => x.u8(v)).finish())).toBe("00");
    expect(hex(w().option(7, (x, v) => x.u8(v)).finish())).toBe("01 07");
    expect(hex(w().seq([1, 2, 300], (x, v) => x.u16(v)).finish())).toBe("03 01 02 ac 02");
    expect(hex(w().string("Wren").finish())).toBe("04 57 72 65 6e");
    const r = new PostcardReader(fromHex("01 07 00 02 0a 0b"));
    expect(r.option((x) => x.u8())).toBe(7);
    expect(r.option((x) => x.u8())).toBeNull();
    expect(r.seq((x) => x.u8())).toEqual([10, 11]);
    r.end();
  });

  it("rejects malformed input", () => {
    expect(() => new PostcardReader(fromHex("02")).bool()).toThrow(PostcardError);
    expect(() => new PostcardReader(fromHex("ff ff 04")).u16()).toThrow(/overflow/);
    expect(() => new PostcardReader(fromHex("80 80 80 80 80 01")).u32()).toThrow(/too long/);
    expect(() => new PostcardReader(fromHex("80")).u16()).toThrow(/unexpected end/);
    expect(() => w().u16(70_000)).toThrow(PostcardError);
    expect(() => w().i8(200)).toThrow(PostcardError);
    expect(() => decodeRpcRequest(fromHex("17"))).toThrow(/discriminant/);
    expect(() => decodeRpcResponse(fromHex("0f"))).toThrow(/discriminant/);
    expect(() => decodeRpcRequest(fromHex("02 00"))).toThrow(/trailing/);
    expect(() => decodeComboDef(fromHex("00 01 ff 32 05 01 02 03 04 05 00"))).toThrow(/capacity/);
  });
});

describe("schema golden vectors", () => {
  it.each(ACTION_VECTORS)("Action %s", (_name, action, expected) => {
    expect(hex(encodeAction(action))).toBe(expected);
    expect(decodeAction(fromHex(expected))).toEqual(action);
  });

  it("HoldTapProfile hml / hmr", () => {
    expect(hex(encodeHoldTapProfile(HML_PROFILE))).toBe(HML_HEX);
    expect(hex(encodeHoldTapProfile(HMR_PROFILE))).toBe(HMR_HEX);
    expect(decodeHoldTapProfile(fromHex(HML_HEX))).toEqual(HML_PROFILE);
    const tp: HoldTapProfile = { ...HML_PROFILE, id: 7, flavor: "TapPreferred", hold_trigger_on_release: false, hold_trigger_mask: 0n };
    expect(hex(encodeHoldTapProfile(tp))).toBe("07 02 98 02 af 01 96 01 00 00");
  });

  it("encodes disabled tiers and checks ordering across skipped tiers", () => {
    expect(hex(encodeDonglePower(DEFAULT_DONGLE_POWER))).toBe("00 00 00 04 10");
    expect(decodeDonglePower(fromHex("00 00 00 04 10"))).toEqual(DEFAULT_DONGLE_POWER);
    for (const validate of [validatePowerPolicy, validateDonglePower]) {
      const off = { ...DEFAULT_POWER_POLICY, ...DEFAULT_DONGLE_POWER };
      expect(validate(off)).toEqual([]);
      expect(validate({ ...off, short_idle_ms: 99 })).not.toEqual([]);
      expect(validate({ ...off, short_idle_ms: 100, sleep_timeout_ms: 100 })).not.toEqual([]);
      expect(validate({ ...off, short_idle_ms: 100, sleep_timeout_ms: 101 })).toEqual([]);
      expect(validate({ ...off, deep_idle_ms: 200, sleep_timeout_ms: 199 })).not.toEqual([]);
      expect(validate({ ...off, short_idle_subrate: 500, deep_idle_subrate: 1 })).toEqual([]);
      expect(validate({ ...off, short_idle_subrate: 0 })).not.toEqual([]);
      expect(validate({ ...off, deep_idle_subrate: 501 })).not.toEqual([]);
    }
  });

  it("PowerPolicy defaults", () => {
    expect(hex(encodePowerPolicy({ ...DEFAULT_POWER_POLICY }))).toBe(DEFAULT_POWER_POLICY_HEX);
    expect(decodePowerPolicy(fromHex(DEFAULT_POWER_POLICY_HEX))).toEqual(DEFAULT_POWER_POLICY);
    const extreme: PowerPolicy = { ...DEFAULT_POWER_POLICY, split_tx_power_dbm: -40, host_tx_power_dbm: 8, sleep_timeout_ms: 0 };
    expect(hex(encodePowerPolicy(extreme))).toBe("e0 d4 03 e0 a7 12 00 04 10 d8 08 ac 02 01 0a");
  });

  it("LinkDiagnostics matches the Rust fixture and rejects a wrong host count", () => {
    expect(hex(encodeLinkDiagnostics(SAMPLE_DIAGNOSTICS))).toBe(SAMPLE_DIAGNOSTICS_HEX);
    expect(decodeLinkDiagnostics(fromHex(SAMPLE_DIAGNOSTICS_HEX))).toEqual(SAMPLE_DIAGNOSTICS);
    // `[HostLinkDiag; 4]` has no length prefix, so a short array would shift every later field.
    expect(() => encodeLinkDiagnostics({ ...SAMPLE_DIAGNOSTICS, hosts: SAMPLE_DIAGNOSTICS.hosts.slice(0, 3) })).toThrow(PostcardError);
    expect(() => decodeLinkDiagnostics(fromHex(SAMPLE_DIAGNOSTICS_HEX).subarray(0, 60))).toThrow(/unexpected end/);
  });

  it("the widest Diagnostics response is 156 bytes and fits 16 minimum-MTU BLE chunks", () => {
    const res = { kind: "Diagnostics", diagnostics: WORST_CASE_DIAGNOSTICS } as const;
    const encoded = encodeRpcResponse(res);
    expect(encoded.length).toBe(156);
    expect(decodeRpcResponse(encoded)).toEqual(res);
    expect(encodeFrames(1, encoded, bleFrameOptions(23)).length).toBeLessThanOrEqual(16);
  });

  it("ReconnectDiagnostics: the widest response is 21 bytes and unknown enum values are rejected", () => {
    const max = {
      kind: "ReconnectDiagnostics",
      reconnect: { ...SAMPLE_RECONNECT, directed: "Cancelled", adv_start_ms: 0xffff_ffff, connect_ms: 0xffff_ffff, trusted_ms: 0xffff_ffff, path: "Directed", slot: 0xff },
    } as const;
    const encoded = encodeRpcResponse(max);
    expect(encoded.length).toBe(21);
    expect(decodeRpcResponse(encoded)).toEqual(max);
    // DirectedOutcome 5 and ReconnectPath 3 do not exist.
    expect(() => decodeRpcResponse(fromHex("0a 01 01 05 0c ac 02 f0 a2 04 01 02"))).toThrow(/DirectedOutcome/);
    expect(() => decodeRpcResponse(fromHex("0a 01 01 02 0c ac 02 f0 a2 04 03 02"))).toThrow(/ReconnectPath/);
    expect(() => decodeRpcResponse(fromHex(`0a ${SAMPLE_RECONNECT_HEX} 00`))).toThrow(/trailing/);
  });

  it("ComboDef and LiveStatus", () => {
    expect(hex(encodeComboDef(SAMPLE_COMBO))).toBe(SAMPLE_COMBO_HEX);
    expect(decodeComboDef(fromHex(SAMPLE_COMBO_HEX))).toEqual(SAMPLE_COMBO);
    expect(hex(encodeLiveStatus(SAMPLE_STATUS))).toBe(SAMPLE_STATUS_HEX);
  });

  it.each(REQUEST_VECTORS)("RpcRequest %s", (_name, req, expected) => {
    expect(hex(encodeRpcRequest(req))).toBe(expected);
    expect(decodeRpcRequest(fromHex(expected))).toEqual(req);
  });

  it.each(RESPONSE_VECTORS)("RpcResponse %s", (_name, res, expected) => {
    expect(hex(encodeRpcResponse(res))).toBe(expected);
    expect(decodeRpcResponse(fromHex(expected))).toEqual(res);
  });

  it.each(SPLIT_EVENT_VECTORS)("SplitPeripheralEvent %s", (_name, ev, expected) => {
    expect(hex(encodeSplitPeripheralEvent(ev))).toBe(expected);
    expect(decodeSplitPeripheralEvent(fromHex(expected))).toEqual(ev);
  });

  it("KeyBatch pressedMask is an unsigned u32", () => {
    // JS bitwise results are signed: `1 << 31` must not be silently written as a different mask.
    const batch = (pressedMask: number) => encodeSplitPeripheralEvent({ kind: "KeyBatch", seq: 1, pressedMask, edges: [] });
    expect(() => batch(1 << 31)).toThrow(/u32/);
    expect(() => batch(2 ** 32)).toThrow(/u32/);
    expect(hex(batch((1 << 31) >>> 0))).toBe("04 01 80 80 80 80 08 00");
    // The pre-mask layout (seq, then edges) no longer decodes.
    expect(() => decodeSplitPeripheralEvent(fromHex("04 ff 08 b8 31 aa 23 9c 15 8e 07"))).toThrow();
  });

  it.each(SPLIT_COMMAND_VECTORS)("SplitCentralCommand %s", (_name, cmd, expected) => {
    expect(hex(encodeSplitCentralCommand(cmd))).toBe(expected);
    expect(decodeSplitCentralCommand(fromHex(expected))).toEqual(cmd);
  });
});

describe("Action::BtDisconnect (discriminant 12)", () => {
  const LIMITS = { keyCount: 42, layerCount: 8, profileCount: 8, comboCount: 16 };

  it("is appended after SleepNow with postcard discriminant 0x0c", () => {
    expect(ACTION_VARIANTS.indexOf("BtDisconnect")).toBe(12);
    expect(ACTION_VARIANTS.indexOf("BtSelect")).toBe(7);
  });

  it("encodes [12, n] for every host profile 0..3 and round-trips", () => {
    for (let n = 0; n < MAX_BT_PROFILES; n++) {
      const a: Action = { kind: "BtDisconnect", profile: n };
      const bytes = encodeAction(a);
      expect(Array.from(bytes)).toEqual([12, n]);
      expect(decodeAction(bytes)).toEqual(a);
      expect(decodeAction(Uint8Array.from([0x0c, n]))).toEqual(a);
      expect(validateAction(a, LIMITS)).toBeNull();
    }
  });

  it("has the same payload layout as BtSelect", () => {
    for (let n = 0; n < MAX_BT_PROFILES; n++) {
      expect(encodeAction({ kind: "BtDisconnect", profile: n }).subarray(1)).toEqual(encodeAction({ kind: "BtSelect", profile: n }).subarray(1));
    }
  });

  it("rejects out-of-range profiles exactly like BtSelect", () => {
    for (const n of [MAX_BT_PROFILES, 7, 255]) {
      expect(validateAction({ kind: "BtDisconnect", profile: n }, LIMITS)).toBe("InvalidParameter");
      expect(validateAction({ kind: "BtSelect", profile: n }, LIMITS)).toBe("InvalidParameter");
    }
    // The wire is a plain u8 (as in Rust's postcard decode); range checks live in config validation.
    expect(decodeAction(fromHex("0c 04"))).toEqual({ kind: "BtDisconnect", profile: 4 });
    expect(() => encodeAction({ kind: "BtDisconnect", profile: 256 })).toThrow(PostcardError);
    expect(() => decodeAction(fromHex("0c"))).toThrow(/unexpected end/);
    expect(() => decodeAction(fromHex("0c 00 00"))).toThrow(/trailing/);
    expect(() => decodeAction(fromHex("0e 00"))).toThrow(/discriminant/);
  });

  it("frames inside SetKey requests", () => {
    expect(hex(encodeRpcRequest({ kind: "SetKey", layer: 1, key_index: 4, action: { kind: "BtDisconnect", profile: 2 } }))).toBe("04 01 04 0c 02");
  });

  it("renders a compact keycap legend and descriptive tooltip", () => {
    const l = actionLabel({ kind: "BtDisconnect", profile: 1 });
    expect(l).toMatchObject({ tap: "DIS1", hold: "BT", tone: "bt" });
    expect(l.tap.length).toBeLessThanOrEqual(4);
    expect(l.title).toMatch(/Disconnect BLE host profile 1/);
    expect(l.title).toMatch(/keeps its bond/);
  });

  it("converts between BT Select and BT Disconnect keeping the profile", () => {
    expect(convertAction({ kind: "BtSelect", profile: 2 }, "BtDisconnect")).toEqual({ kind: "BtDisconnect", profile: 2 });
    expect(convertAction({ kind: "BtDisconnect", profile: 3 }, "BtSelect")).toEqual({ kind: "BtSelect", profile: 3 });
    expect(convertAction({ kind: "NoOp" }, "BtDisconnect")).toEqual({ kind: "BtDisconnect", profile: 0 });
  });

  it("is accepted by the mock firmware for 0..3 and rejected with InvalidParameter otherwise", async () => {
    const t = new MockWrenTransport({ simulatePower: false });
    await t.connect();
    const c = new WrenClient(t);
    await c.setKey(1, 4, { kind: "BtDisconnect", profile: 3 });
    expect((await c.layer(1))[4]).toEqual({ kind: "BtDisconnect", profile: 3 });
    await expect(c.setKey(1, 4, { kind: "BtDisconnect", profile: 4 })).rejects.toMatchObject({ error: "InvalidParameter" });
    await t.disconnect();
  });
});

describe("chunked framing", () => {
  const payload = Uint8Array.from({ length: 130 }, (_, i) => (i * 7 + 3) & 0xff);

  it("splits into zero-padded 64-byte HID reports and reassembles", () => {
    const packets = encodeFrames(7, payload, HID_FRAME_OPTIONS);
    expect(packets).toHaveLength(3);
    for (const p of packets) expect(p.length).toBe(64);
    expect(hex(packets[0]!.subarray(0, 4))).toBe("07 00 03 3c");
    expect(hex(packets[1]!.subarray(0, 4))).toBe("07 01 03 3c");
    expect(hex(packets[2]!.subarray(0, 4))).toBe("07 02 03 0a");
    expect(packets[2]!.subarray(14).every((b) => b === 0)).toBe(true);
    const r = new FrameReassembler();
    expect(r.push(packets[0]!)).toBeNull();
    expect(r.push(packets[1]!)).toBeNull();
    const msg = r.push(packets[2]!);
    expect(msg?.msgId).toBe(7);
    expect(msg?.payload).toEqual(payload);
  });

  it("splits into unpadded 20-byte BLE packets (ATT MTU 23) and reassembles out of order", () => {
    expect(bleChunkSize(23)).toBe(20);
    expect(bleChunkSize(247)).toBe(244);
    expect(bleChunkSize(517)).toBe(244);
    const packets = encodeFrames(0x42, payload, bleFrameOptions(23));
    expect(packets).toHaveLength(9);
    expect(packets.slice(0, 8).every((p) => p.length === 20)).toBe(true);
    expect(hex(packets[0]!.subarray(0, 4))).toBe("42 00 09 10");
    expect(hex(packets[8]!)).toBe(`42 08 09 02 ${hex(payload.subarray(128))}`);
    const r = new FrameReassembler();
    const order = [0, 3, 1, 2, 5, 4, 7, 6];
    for (const i of order) expect(r.push(packets[i]!)).toBeNull();
    expect(r.push(packets[8]!)?.payload).toEqual(payload);
  });

  it("frames a single-chunk request exactly", () => {
    const [pkt, ...rest] = encodeFrames(1, encodeRpcRequest({ kind: "GetLayer", layer: 1 }), HID_FRAME_OPTIONS);
    expect(rest).toHaveLength(0);
    expect(hex(pkt!.subarray(0, 8))).toBe("01 00 01 02 03 01 00 00");
  });

  it("interleaves messages by msg_id and restarts on seq 0", () => {
    const a = encodeFrames(1, payload, bleFrameOptions(23));
    const b = encodeFrames(2, Uint8Array.of(9, 9, 9), bleFrameOptions(23));
    const r = new FrameReassembler();
    r.push(a[0]!);
    expect(r.push(b[0]!)?.payload).toEqual(Uint8Array.of(9, 9, 9));
    r.push(a[0]!); // restart
    for (const p of a.slice(1, -1)) expect(r.push(p)).toBeNull();
    expect(r.push(a.at(-1)!)?.payload).toEqual(payload);
    expect(r.pendingCount).toBe(0);
  });

  it("enforces limits", () => {
    expect(() => encodeFrames(1, new Uint8Array(MAX_RPC_PAYLOAD + 1), HID_FRAME_OPTIONS)).toThrow(FramingError);
    // 512 B at 16 B/chunk would need 32 chunks (> 16).
    expect(() => encodeFrames(1, new Uint8Array(300), bleFrameOptions(23))).toThrow(/chunks/);
    expect(encodeFrames(1, new Uint8Array(512), bleFrameOptions(247))).toHaveLength(3);
    expect(encodeFrames(1, new Uint8Array(0), HID_FRAME_OPTIONS)).toHaveLength(1);
    const r = new FrameReassembler();
    expect(() => r.push(fromHex("01 00 00 00"))).toThrow(/total_chunks/);
    expect(() => r.push(fromHex("01 02 02 00"))).toThrow(/seq/);
    expect(() => r.push(fromHex("01 00 01 05 aa"))).toThrow(/payload_len/);
  });
});

describe("keycodes", () => {
  it("covers the full keyboard page and labels common keys", () => {
    for (let c = 0; c <= 0xe7; c++) expect(keyInfo(c), `usage 0x${c.toString(16)}`).toBeDefined();
    expect(keyLabel(kc("ESC"))).toBe("ESC");
    expect(keyLabel(kc("SPACE"))).toBe("SPC");
    expect(keyLabel(kc("BSPC"))).toBe("BSPC");
    expect(keyLabel(kc("LGUI"))).toBe("LGUI");
    expect(keyLabel(kc("C_PLAY_PAUSE"))).toBe("PLAY");
    expect(kc("C_PLAY_PAUSE")).toBe(0x80cd);
    expect(kc("C_VOL_UP")).toBe(0x80e9);
    expect(kc("C_VOL_DN")).toBe(0x80ea);
    expect(kc("C_MUTE")).toBe(0x80e2);
    expect(kc("BACKSPACE")).toBe(0x2a);
    expect(chordLabel(kc("N9"), 0x02)).toBe("(");
    expect(chordLabel(kc("C"), 0x09)).toBe("⌃⌘C");
  });

  it("searches by label, id, alias and name", () => {
    expect(searchKeycodes("spc")[0]?.code).toBe(0x2c);
    expect(searchKeycodes("backspace")[0]?.code).toBe(0x2a);
    expect(searchKeycodes("play")[0]?.code).toBe(0x80cd);
    expect(searchKeycodes("volume").map((k) => k.code)).toContain(0x80e9);
    expect(searchKeycodes("", "Letters")).toHaveLength(26);
  });
});

describe("Corne defaults", () => {
  it("mirrors the firmware factory layout", () => {
    const [base, nav, num, system] = defaultCorneLayers();
    expect(base).toHaveLength(CORNE_KEY_COUNT);
    expect(base![0]).toEqual({ kind: "Key", code: kc("ESC"), mods: 0 });
    expect(base![16]).toEqual({ kind: "HoldTap", profile_id: 0, hold_code: 0xe3, hold_mods: 0, tap_code: kc("F"), tap_mods: 0 });
    expect(base![19]).toEqual({ kind: "HoldTap", profile_id: 1, hold_code: 0xe3, hold_mods: 0, tap_code: kc("J"), tap_mods: 0 });
    expect(base![37]).toEqual({ kind: "MomentaryLayer", layer: 2 });
    expect(base![40]).toEqual({ kind: "MomentaryLayer", layer: 1 });
    expect(nav![5]).toEqual({ kind: "BtSelect", profile: 0 });
    expect(nav![6]).toEqual({ kind: "Transparent" });
    expect(nav![37]).toEqual({ kind: "MomentaryLayer", layer: 3 });
    expect(nav![31]).toEqual({ kind: "Key", code: kc("N9"), mods: 0x02 });
    expect(nav![35]).toEqual({ kind: "Key", code: 0x80cd, mods: 0 });
    expect(num![39]).toEqual({ kind: "Key", code: kc("DEL"), mods: 0 });
    expect(num![40]).toEqual({ kind: "MomentaryLayer", layer: 3 });
    expect(system).toHaveLength(CORNE_KEY_COUNT);
    expect(system![6]).toEqual({ kind: "BtClear" });
    expect(system![11]).toEqual({ kind: "BootloaderOn", component: "Dongle" });
    expect(system![23]).toEqual({ kind: "BootloaderOn", component: "Left" });
    expect(system![35]).toEqual({ kind: "BootloaderOn", component: "Right" });
    expect(maskToPositions(HML_PROFILE.hold_trigger_mask)).toEqual([6, 7, 8, 9, 10, 11, 18, 19, 20, 21, 22, 23, 30, 31, 32, 33, 34, 35, 39, 40, 41]);
    expect(LEFT_HAND_MASK & RIGHT_HAND_MASK).toBe(0n);
    expect(LEFT_HAND_MASK | RIGHT_HAND_MASK).toBe((1n << 42n) - 1n);
  });
});

describe("MockWrenTransport end-to-end", () => {
  async function connect(frame = HID_FRAME_OPTIONS) {
    const t = new MockWrenTransport({ frame, simulatePower: false });
    await t.connect();
    return { t, c: new WrenClient(t) };
  }

  it("Ping / GetDeviceInfo / GetStatus over 64-byte HID frames", async () => {
    const { t, c } = await connect();
    expect(await c.ping(0xdeadbeef)).toBe(0xdeadbeef);
    const info = await c.deviceInfo();
    expect(info).toMatchObject({ protocol_version: 1, key_count: 42, layer_count: 8, hold_tap_profile_count: 8, combo_count: 16 });
    const status = await c.status();
    expect(status.power_state).toBe("Active");
    expect(status.config_dirty).toBe(false);
    expect(status).toMatchObject({ central_battery_mv: 4103, peripheral_battery_mv: 4031 });
    // Every request/response went over the wire as padded 64-byte reports.
    expect(t.wireLog.every((p) => p.packet.length === 64)).toBe(true);
    expect(hex(t.wireLog[0]!.packet.subarray(0, 9))).toBe("01 00 01 06 00 ef fd b6 f5");
  });

  it("GetLayer / SetKey round-trip with multi-chunk Layer responses", async () => {
    const { t, c } = await connect();
    const base = await c.layer(0);
    expect(base).toEqual(defaultCorneLayers()[0]);
    const before = t.stats.packetsIn;
    await c.layer(0);
    expect(t.stats.packetsIn - before).toBeGreaterThan(1);

    const play: Action = { kind: "Key", code: 0x80cd, mods: 0 };
    await c.setKey(0, 41, play);
    expect((await c.layer(0))[41]).toEqual(play);
    expect((await c.status()).config_dirty).toBe(true);

    await expect(c.setKey(8, 0, play)).rejects.toMatchObject({ error: "InvalidLayer" });
    await expect(c.setKey(0, 42, play)).rejects.toMatchObject({ error: "InvalidKeyIndex" });
    await expect(c.setKey(0, 0, { kind: "MomentaryLayer", layer: 9 })).rejects.toBeInstanceOf(RpcRemoteError);
  });

  it("GetHoldTapProfile / SetHoldTapProfile", async () => {
    const { c } = await connect();
    expect(await c.holdTapProfile(0)).toEqual(HML_PROFILE);
    expect(await c.holdTapProfile(1)).toEqual(HMR_PROFILE);
    const tweaked: HoldTapProfile = { ...HML_PROFILE, flavor: "HoldPreferred", tapping_term_ms: 220, hold_trigger_mask: LEFT_HAND_MASK };
    await c.setHoldTapProfile(tweaked);
    expect(await c.holdTapProfile(0)).toEqual(tweaked);
    await expect(c.holdTapProfile(8)).rejects.toMatchObject({ error: "InvalidProfileId" });
  });

  it("GetCombo / SetCombo", async () => {
    const { c } = await connect();
    expect((await c.combo(0)).enabled).toBe(false);
    await c.setCombo(SAMPLE_COMBO);
    expect(await c.combo(0)).toEqual(SAMPLE_COMBO);
    await expect(c.setCombo({ ...SAMPLE_COMBO, id: 16 })).rejects.toMatchObject({ error: "InvalidComboId" });
    await expect(c.setCombo({ ...SAMPLE_COMBO, keys: [1] })).rejects.toMatchObject({ error: "InvalidParameter" });
  });

  it("rejects display names outside the wire limits", () => {
    const settings = new MockFirmware().snapshot().display;
    for (const patch of [
      { host_names: ["12345678901", "", "", "", ""] },
      { layer_names: ["1234567", "", "", "", "", "", "", ""] },
      { host_names: ["", "", "", "", "é"] },
      { layer_names: ["", "", "", "", "", "", "", "\n"] },
      { host_names: ["USB"] },
    ]) {
      expect(() => encodeRpcRequest({ kind: "SetDisplay", settings: { ...settings, ...patch } })).toThrow(PostcardError);
    }
    expect(() => decodeRpcResponse(fromHex("0d 02 00 50 00 01 7f 00 00 00 00 00 00 00 00 00 00 00 00"))).toThrow(PostcardError);
  });

  it("saves a full set of display names over 20-byte BLE frames only on SaveConfig", async () => {
    const { t, c } = await connect(bleFrameOptions(23));
    const original = await c.display();
    const settings = {
      ...original.settings, screen: 1, brightness_pct: 55, off_after_min: 0,
      host_names: Array(5).fill("1234567890"), layer_names: Array(8).fill("ABCDEF"),
    };
    await c.setDisplay(settings);
    expect((await c.status()).config_dirty).toBe(true);
    t.firmware.reboot();
    expect(await c.display()).toEqual(original);
    await c.setDisplay(settings);
    await c.saveConfig();
    t.firmware.reboot();
    expect((await c.display()).settings).toEqual(settings);
    await expect(c.setDisplay({ ...settings, screen: original.screens })).rejects.toMatchObject({ error: "InvalidParameter" });
    await c.resetDefaults();
    expect(await c.display()).toEqual(original);
  });

  it("GetPowerPolicy / SetPowerPolicy over 20-byte BLE frames", async () => {
    const { t, c } = await connect(bleFrameOptions(23));
    expect(await c.powerPolicy()).toEqual(DEFAULT_POWER_POLICY);
    const tuned: PowerPolicy = { ...DEFAULT_POWER_POLICY, short_idle_subrate: 8, deep_idle_subrate: 32, split_tx_power_dbm: -8 };
    await c.setPowerPolicy(tuned);
    expect(await c.powerPolicy()).toEqual(tuned);
    await expect(c.setPowerPolicy({ ...tuned, deep_idle_ms: 1 })).rejects.toMatchObject({ error: "InvalidParameter" });
    expect(t.wireLog.every((p) => p.packet.length <= 20)).toBe(true);
    // SetPowerPolicy (18 B) needs two 20-byte packets.
    expect(t.wireLog.some((p) => p.direction === "out" && p.packet[2] === 2)).toBe(true);
    // Full Base layer still fits within 16 BLE chunks.
    expect(await c.layer(0)).toEqual(defaultCorneLayers()[0]);
  });

  it("SaveConfig persists and ResetDefaults restores", async () => {
    const fw = new MockFirmware({ simulatePower: false });
    const t = new MockWrenTransport({ firmware: fw });
    await t.connect();
    const c = new WrenClient(t);
    await c.setKey(1, 0, { kind: "Key", code: kc("ESC"), mods: 0 });
    expect((await c.status()).config_dirty).toBe(true);
    await c.saveConfig();
    expect((await c.status()).config_dirty).toBe(false);
    fw.reboot();
    expect((await c.layer(1))[0]).toEqual({ kind: "Key", code: kc("ESC"), mods: 0 });
    await c.resetDefaults();
    expect((await c.layer(1))[0]).toEqual(defaultCorneLayers()[1]![0]);
  });

  it("keeps dongle policy separate through live apply, save, reboot and reset", async () => {
    let now = 0;
    const t = new MockWrenTransport({ now: () => now });
    await t.connect();
    const c = new WrenClient(t);
    expect(await c.donglePower()).toEqual(DEFAULT_DONGLE_POWER);
    const policy = { ...DEFAULT_DONGLE_POWER, deep_idle_ms: 500, sleep_timeout_ms: 1_000, deep_idle_subrate: 256 };
    await expect(c.setDonglePower({ ...policy, sleep_timeout_ms: 500 })).rejects.toMatchObject({ error: "InvalidParameter" });
    await c.setDonglePower(policy);
    now = 1_500;
    expect(await c.status()).toMatchObject({ power_state: "Active", split_subrate_factor: 256, config_dirty: true });
    expect(await c.powerPolicy()).toEqual(DEFAULT_POWER_POLICY);
    await c.saveConfig();
    await c.setDonglePower(DEFAULT_DONGLE_POWER);
    t.firmware.reboot();
    expect(await c.donglePower()).toEqual(policy);
    expect((await c.status()).config_dirty).toBe(false);
    await c.resetDefaults();
    expect(await c.donglePower()).toEqual(DEFAULT_DONGLE_POWER);
  });

  it.each(["Unsupported", "CodecError"])("returns %s on boards without dongle power support", async (error) => {
    const t = new MockWrenTransport({ dongle: error !== "Unsupported", legacyDonglePower: error === "CodecError" });
    await t.connect();
    const c = new WrenClient(t);
    await expect(c.donglePower()).rejects.toMatchObject({ error });
    await expect(c.setDonglePower(DEFAULT_DONGLE_POWER)).rejects.toMatchObject({ error });
    expect(await c.powerPolicy()).toEqual(DEFAULT_POWER_POLICY);
  });

  it("charges no residency to disabled tiers", async () => {
    let now = 0;
    const t = new MockWrenTransport({ now: () => now });
    await t.connect();
    const c = new WrenClient(t);
    await c.setPowerPolicy({ ...DEFAULT_POWER_POLICY, short_idle_ms: 0, deep_idle_ms: 0 });
    const before = (await c.getDiagnostics())!;
    now = 30_000;
    expect((await c.status()).power_state).toBe("Active");
    expect(await c.getDiagnostics()).toMatchObject({
      active_ms: before.active_ms + now, short_idle_ms: before.short_idle_ms, deep_idle_ms: before.deep_idle_ms,
    });
  });

  it("simulates the tiered power state machine without a dongle", async () => {
    let now = 0;
    const t = new MockWrenTransport({ now: () => now, dongle: false });
    await t.connect();
    const c = new WrenClient(t);
    expect((await c.status()).split_subrate_factor).toBe(1);
    now = 59_999;
    expect((await c.status()).power_state).toBe("Active");
    now = 60_000;
    expect(await c.status()).toMatchObject({ power_state: "ShortIdle", split_subrate_factor: 4 });
    now = 300_000;
    expect(await c.status()).toMatchObject({ power_state: "DeepIdle", split_subrate_factor: 16 });
    now = 7_200_001;
    expect(await c.status()).toMatchObject({ power_state: "CoordinatedSleep", split_connected: false, peripheral_battery_mv: 0 });
  });

  it("reads both voltages over minimum-MTU BLE in one poll", async () => {
    const { t, c } = await connect(bleFrameOptions(23));
    expect(await c.status()).toMatchObject({ central_battery_mv: 4103, peripheral_battery_mv: 4031 });
    expect(t.stats.packetsOut).toBe(1);
  });

  it.each(["CodecError", "Unsupported"] as const)("probes older firmware once on %s", async (legacyStatus) => {
    const t = new MockWrenTransport({ simulatePower: false, legacyStatus });
    await t.connect();
    const c = new WrenClient(t);
    const first = await c.status();
    expect(first).toMatchObject({ central_battery_pct: 94, peripheral_battery_pct: 88 });
    expect(first).not.toHaveProperty("central_battery_mv");
    expect(await c.status()).toEqual(first);
    expect(t.stats.packetsOut).toBe(3);
  });

  it("does not mask a real status error with a legacy retry", async () => {
    const c = new WrenClient({ request: async () => ({ kind: "Error", error: "StorageError" }) } as unknown as WrenTransport);
    await expect(c.status()).rejects.toMatchObject({ error: "StorageError", request: "GetStatusWithBattery" });
  });

  it("GetDiagnostics returns a full snapshot over 20-byte BLE frames", async () => {
    const { c } = await connect(bleFrameOptions(23));
    const d = await c.getDiagnostics();
    expect(d?.hosts).toHaveLength(4);
    expect(d?.hosts[d.active_slot]).toMatchObject({ connected: true, tune_state: "Optimal" });
    expect(d?.split).toMatchObject({ connected: true, conn_interval_us: 7_500, subrate_factor: 1 });
  });

  it.each(["CodecError", "Unsupported"] as const)(
    "getDiagnostics resolves null when older firmware answers Error(%s)",
    async (legacyDiagnostics) => {
      const t = new MockWrenTransport({ simulatePower: false, legacyDiagnostics });
      await t.connect();
      const c = new WrenClient(t);
      expect(await c.getDiagnostics()).toBeNull();
      // The link stays usable for every v1 RPC afterwards.
      expect(await c.ping(7)).toBe(7);
    },
  );

  it("getReconnectDiagnostics resolves null on firmware that has link diagnostics but predates it", async () => {
    const t = new MockWrenTransport({ simulatePower: false, legacyReconnect: "CodecError" });
    await t.connect();
    const c = new WrenClient(t);
    expect(await c.getDiagnostics()).not.toBeNull();
    expect(await c.getReconnectDiagnostics()).toBeNull();
    expect(await c.ping(7)).toBe(7);
  });

  it("getDiagnostics still surfaces real faults", async () => {
    const failing = (res: RpcResponse) =>
      new WrenClient({ request: async () => res } as unknown as WrenTransport).getDiagnostics();
    await expect(failing({ kind: "Error", error: "StorageError" })).rejects.toMatchObject({ error: "StorageError" });
    await expect(failing({ kind: "Ok" })).rejects.toBeInstanceOf(UnexpectedResponseError);
  });

  it("reading diagnostics does not reset the idle timers it reports on", async () => {
    let now = 0;
    const t = new MockWrenTransport({ now: () => now });
    await t.connect();
    const c = new WrenClient(t);
    const boot = (await c.getDiagnostics())!;
    now = 320_000;
    const later = (await c.getDiagnostics())!;
    expect((await c.status()).power_state).toBe("DeepIdle");
    // 0–60 s Active, 60–300 s ShortIdle, 300–320 s DeepIdle under the default policy.
    expect(later.active_ms - boot.active_ms).toBe(60_000);
    expect(later.short_idle_ms - boot.short_idle_ms).toBe(240_000);
    expect(later.deep_idle_ms - boot.deep_idle_ms).toBe(20_000);
    expect(later.split).toMatchObject({ subrate_factor: 1, subrate_continuation: 0, peripheral_latency: 79 });
    expect((await c.status()).split_subrate_factor).toBe(1);
    expect(later.matrix_wakes).toBe(boot.matrix_wakes);

    // A config write is key-like activity: it wakes the board and counts one wake.
    await c.setPowerPolicy({ ...DEFAULT_POWER_POLICY });
    const woken = (await c.getDiagnostics())!;
    expect(woken.matrix_wakes).toBe(boot.matrix_wakes + 1);
    expect(woken.split.subrate_factor).toBe(1);
  });

  it("allows only explicit outputs on the dongle", async () => {
    const { c } = await connect();
    await c.setOutputMode("Ble");
    await expect(c.setOutputMode("Auto")).rejects.toMatchObject({ error: "Unsupported" });
    expect((await c.status()).output_mode).toBe("Ble");
    await c.setOutputMode("Usb");
    expect((await c.status()).output_mode).toBe("Usb");
  });

  it("answers EnterBootloader then drops the link", async () => {
    const t = new MockWrenTransport({ simulatePower: false });
    await t.connect();
    const reasons: string[] = [];
    t.onDisconnect((r) => reasons.push(r));
    await new WrenClient(t).enterBootloader("Dongle");
    await new Promise((r) => setTimeout(r, 0));
    expect(t.connected).toBe(false);
    expect(reasons).toHaveLength(1);
  });

  it("keeps the link when another component enters the bootloader", async () => {
    const t = new MockWrenTransport({ simulatePower: false });
    await t.connect();
    const c = new WrenClient(t);
    expect(await c.components()).toEqual({ local: "Dongle", left: true, right: true });
    await c.enterBootloader("Right");
    await new Promise((r) => setTimeout(r, 0));
    expect(t.connected).toBe(true);
    expect(await c.status()).toMatchObject({ split_connected: true, central_battery_mv: 4103, peripheral_battery_mv: 0, peripheral_battery_pct: 255 });
    expect(await c.components()).toEqual({ local: "Dongle", left: true, right: false });
    await expect(c.enterBootloader("Right")).rejects.toMatchObject({ error: "NotConnected" });
    await c.enterBootloader("Left");
    expect(await c.status()).toMatchObject({ split_connected: false, central_battery_mv: 0, central_battery_pct: 255 });
    expect((await c.getDiagnostics())?.split.connected).toBe(false);
    expect(t.connected).toBe(true);
  });
});
