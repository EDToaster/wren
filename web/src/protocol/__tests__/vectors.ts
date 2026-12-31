/**
 * Golden postcard vectors. Each `hex` was derived by hand from the postcard
 * wire format spec and MUST match `crates/wren-protocol` byte-for-byte.
 */
import {
  DEFAULT_DONGLE_POWER,
  DEFAULT_POWER_POLICY,
  HMR_PROFILE,
  HML_PROFILE,
  MOCK_DEVICE_INFO,
  defaultDisplaySettings,
  type Action,
  type ComboDef,
  type HostLinkDiag,
  type LinkDiagnostics,
  type LiveStatus,
  type ReconnectDiagnostics,
  type RpcRequest,
  type RpcResponse,
  type SplitCentralCommand,
  type SplitPeripheralEvent,
} from "../index";

const hmlF: Action = { kind: "HoldTap", profile_id: 0, hold_code: 0xe3, hold_mods: 0, tap_code: 0x09, tap_mods: 0 };

export const ACTION_VECTORS: [string, Action, string][] = [
  ["NoOp", { kind: "NoOp" }, "00"],
  ["Transparent", { kind: "Transparent" }, "01"],
  ["Key ESC", { kind: "Key", code: 0x29, mods: 0 }, "02 29 00"],
  ["Key LS(N9) '('", { kind: "Key", code: 0x26, mods: 0x02 }, "02 26 02"],
  ["Key LGUI (u16 varint 0xE3)", { kind: "Key", code: 0xe3, mods: 0 }, "02 e3 01 00"],
  ["Key C_PLAY_PAUSE 0x80CD", { kind: "Key", code: 0x80cd, mods: 0 }, "02 cd 81 02 00"],
  ["Key C_VOL_UP 0x80E9 + RGUI", { kind: "Key", code: 0x80e9, mods: 0x80 }, "02 e9 81 02 80"],
  ["MomentaryLayer(2)", { kind: "MomentaryLayer", layer: 2 }, "03 02"],
  ["ToggleLayer(1)", { kind: "ToggleLayer", layer: 1 }, "04 01"],
  ["HoldTap &hml LGUI F", hmlF, "05 00 e3 01 00 09 00"],
  [
    "LayerTap(p1, L2, SPACE)",
    { kind: "LayerTap", profile_id: 1, layer: 2, tap_code: 0x2c, tap_mods: 0 },
    "06 01 02 2c 00",
  ],
  ["BtSelect(3)", { kind: "BtSelect", profile: 3 }, "07 03"],
  ["BtClear", { kind: "BtClear" }, "08"],
  ["OutputToggle", { kind: "OutputToggle" }, "09"],
  ["Bootloader", { kind: "Bootloader" }, "0a"],
  ["SleepNow", { kind: "SleepNow" }, "0b"],
  ["BtDisconnect(0)", { kind: "BtDisconnect", profile: 0 }, "0c 00"],
  ["BtDisconnect(1)", { kind: "BtDisconnect", profile: 1 }, "0c 01"],
  ["BtDisconnect(2)", { kind: "BtDisconnect", profile: 2 }, "0c 02"],
  ["BtDisconnect(3)", { kind: "BtDisconnect", profile: 3 }, "0c 03"],
  ["BootloaderOn(Dongle)", { kind: "BootloaderOn", component: "Dongle" }, "0d 00"],
  ["BootloaderOn(Left)", { kind: "BootloaderOn", component: "Left" }, "0d 01"],
  ["BootloaderOn(Right)", { kind: "BootloaderOn", component: "Right" }, "0d 02"],
];

export const HML_HEX = "00 01 98 02 af 01 96 01 01 c0 9f f0 87 fc 71";
export const HMR_HEX = "01 01 98 02 af 01 96 01 01 bf e0 8f f8 83 0e";
export const DEFAULT_POWER_POLICY_HEX = "e0 d4 03 e0 a7 12 80 ba b7 03 04 10 fc 00 ac 02 01 0a";
export const MOCK_DEVICE_INFO_HEX = "01 00 01 00 2a 08 08 10 00";

export const SAMPLE_COMBO: ComboDef = {
  id: 0,
  enabled: true,
  layer_mask: 0xff,
  timeout_ms: 50,
  keys: [13, 14],
  action: { kind: "Key", code: 0x29, mods: 0 },
};
export const SAMPLE_COMBO_HEX = "00 01 ff 32 02 0d 0e 02 29 00";

export const SAMPLE_STATUS: LiveStatus = {
  power_state: "ShortIdle",
  output_mode: "Auto",
  usb_connected: true,
  ble_connected: false,
  active_bt_profile: 0,
  split_connected: true,
  active_layer_mask: 0x01,
  central_battery_pct: 94,
  peripheral_battery_pct: 255,
  split_subrate_factor: 4,
  config_dirty: true,
};
export const SAMPLE_STATUS_HEX = "01 00 01 00 00 01 01 5e ff 04 01";

const IDLE_HOST: HostLinkDiag = {
  connected: false,
  conn_interval_us: 0,
  peripheral_latency: 0,
  supervision_timeout_ms: 0,
  tx_phy: "Unknown",
  rx_phy: "Unknown",
  att_mtu: 0,
  tune_state: "Idle",
  tune_rung: 0,
};

/** The `sample_diagnostics()` fixture from `crates/wren-protocol/tests/golden.rs`. */
export const SAMPLE_DIAGNOSTICS: LinkDiagnostics = {
  active_slot: 1,
  hosts: [
    {
      connected: true,
      conn_interval_us: 15_000,
      peripheral_latency: 30,
      supervision_timeout_ms: 4_000,
      tx_phy: "Le2M",
      rx_phy: "Le1M",
      att_mtu: 247,
      tune_state: "Optimal",
      tune_rung: 1,
    },
    { ...IDLE_HOST },
    { ...IDLE_HOST },
    { ...IDLE_HOST },
  ],
  split: {
    connected: true,
    conn_interval_us: 7_500,
    peripheral_latency: 0,
    supervision_timeout_ms: 500,
    subrate_factor: 16,
    subrate_continuation: 3,
    tx_phy: "Le1M",
    rx_phy: "Le2M",
    att_mtu: 23,
    subrate_retries: 2,
    seq_gaps: 1,
  },
  hid_queue_peak: 7,
  hid_queue_drops: 0,
  hid_reports_sent: 300,
  ble_notify_errors: 1,
  max_notify_us: 650,
  split_events_rx: 257,
  split_batches_rx: 32,
  active_ms: 1_000,
  short_idle_ms: 2_000,
  deep_idle_ms: 15_000,
  matrix_wakes: 5,
};
export const SAMPLE_DIAGNOSTICS_HEX =
  "01 01 98 75 1e a0 1f 02 01 f7 01 02 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 " +
  "01 cc 3a 00 f4 03 10 03 01 02 17 02 01 07 00 ac 02 01 8a 05 81 02 20 e8 07 d0 0f 98 75 05";

const WORST_HOST: HostLinkDiag = {
  connected: true,
  conn_interval_us: 0xffff_ffff,
  peripheral_latency: 0xffff,
  supervision_timeout_ms: 0xffff,
  tx_phy: "LeCoded",
  rx_phy: "LeCoded",
  att_mtu: 0xffff,
  tune_state: "HostSlowOverride",
  tune_rung: 3,
};

/** Every varint at its widest: the largest `Diagnostics` response the wire can carry. */
export const WORST_CASE_DIAGNOSTICS: LinkDiagnostics = {
  active_slot: 3,
  hosts: [WORST_HOST, WORST_HOST, WORST_HOST, WORST_HOST],
  split: {
    connected: true,
    conn_interval_us: 0xffff_ffff,
    peripheral_latency: 0xffff,
    supervision_timeout_ms: 0xffff,
    subrate_factor: 0xffff,
    subrate_continuation: 0xffff,
    tx_phy: "LeCoded",
    rx_phy: "LeCoded",
    att_mtu: 0xffff,
    subrate_retries: 0xffff,
    seq_gaps: 0xffff,
  },
  hid_queue_peak: 0xffff,
  hid_queue_drops: 0xffff,
  hid_reports_sent: 0xffff_ffff,
  ble_notify_errors: 0xffff,
  max_notify_us: 0xffff_ffff,
  split_events_rx: 0xffff_ffff,
  split_batches_rx: 0xffff_ffff,
  active_ms: 0xffff_ffff,
  short_idle_ms: 0xffff_ffff,
  deep_idle_ms: 0xffff_ffff,
  matrix_wakes: 0xffff_ffff,
};

/** The woken, undirected fixture in `reconnect_diagnostics_golden` (`crates/wren-protocol/tests/golden.rs`). */
export const SAMPLE_RECONNECT: ReconnectDiagnostics = {
  woke_from_off: true,
  burst: true,
  directed: "TimedOut",
  adv_start_ms: 12,
  connect_ms: 300,
  trusted_ms: 70_000,
  path: "Undirected",
  slot: 2,
};
export const SAMPLE_RECONNECT_HEX = "01 01 02 0c ac 02 f0 a2 04 01 02";

/** A boot before any advertising: what `ReconnectDiagnostics::default()` encodes. */
export const FRESH_RECONNECT: ReconnectDiagnostics = {
  woke_from_off: false,
  burst: false,
  directed: "NotAttempted",
  adv_start_ms: 0,
  connect_ms: 0,
  trusted_ms: 0,
  path: "None",
  slot: 0,
};

// Three raw bytes; five and eight length-prefixed strings, no array lengths.
const display = {
  screen: 1, brightness_pct: 80, off_after_min: 255,
  host_names: ["USB", "A ~", "", "", "B"],
  layer_names: ["Base", "", "", "", "", "", "", "Z"],
};
const displayHex = "01 50 ff 03 55 53 42 03 41 20 7e 00 00 01 42 04 42 61 73 65 00 00 00 00 00 00 01 5a";

export const REQUEST_VECTORS: [string, RpcRequest, string][] = [
  ["Ping(1)", { kind: "Ping", value: 1 }, "00 01"],
  ["Ping(0xDEADBEEF)", { kind: "Ping", value: 0xdeadbeef }, "00 ef fd b6 f5 0d"],
  ["GetDeviceInfo", { kind: "GetDeviceInfo" }, "01"],
  ["GetStatus", { kind: "GetStatus" }, "02"],
  ["GetLayer{1}", { kind: "GetLayer", layer: 1 }, "03 01"],
  ["SetKey{0,16,&hml LGUI F}", { kind: "SetKey", layer: 0, key_index: 16, action: hmlF }, "04 00 10 05 00 e3 01 00 09 00"],
  ["SetKey{2,39,DEL}", { kind: "SetKey", layer: 2, key_index: 39, action: { kind: "Key", code: 0x4c, mods: 0 } }, "04 02 27 02 4c 00"],
  ["GetHoldTapProfile{1}", { kind: "GetHoldTapProfile", id: 1 }, "05 01"],
  ["SetHoldTapProfile(hml)", { kind: "SetHoldTapProfile", profile: HML_PROFILE }, `06 ${HML_HEX}`],
  ["GetCombo{3}", { kind: "GetCombo", id: 3 }, "07 03"],
  ["SetCombo(sample)", { kind: "SetCombo", combo: SAMPLE_COMBO }, `08 ${SAMPLE_COMBO_HEX}`],
  ["GetPowerPolicy", { kind: "GetPowerPolicy" }, "09"],
  ["SetPowerPolicy(default)", { kind: "SetPowerPolicy", policy: { ...DEFAULT_POWER_POLICY } }, `0a ${DEFAULT_POWER_POLICY_HEX}`],
  ["SaveConfig", { kind: "SaveConfig" }, "0b"],
  ["ResetDefaults", { kind: "ResetDefaults" }, "0c"],
  ["SetOutputMode(Ble)", { kind: "SetOutputMode", mode: "Ble" }, "0d 02"],
  ["EnterBootloader(Right)", { kind: "EnterBootloader", component: "Right" }, "0e 02"],
  ["GetDiagnostics", { kind: "GetDiagnostics" }, "0f"],
  ["GetReconnectDiagnostics", { kind: "GetReconnectDiagnostics" }, "10"],
  ["GetStatusWithBattery", { kind: "GetStatusWithBattery" }, "11"],
  ["GetComponents", { kind: "GetComponents" }, "12"],
  ["GetDisplay", { kind: "GetDisplay" }, "13"],
  ["GetDonglePower", { kind: "GetDonglePower" }, "15"],
  ["SetDonglePower(default)", { kind: "SetDonglePower", policy: { ...DEFAULT_DONGLE_POWER } }, "16 00 00 00 04 10"],
  ["SetDisplay", { kind: "SetDisplay", settings: display }, `14 ${displayHex}`],
  [
    "SetDisplay(default)",
    { kind: "SetDisplay", settings: defaultDisplaySettings() },
    "14 01 64 00 00 04 44 45 53 4b 03 4d 41 43 00 00 04 42 61 73 65 03 4e 61 76 03 4e 75 6d 03 53 79 73 00 00 00 00",
  ],
];

export const RESPONSE_VECTORS: [string, RpcResponse, string][] = [
  ["Pong(1)", { kind: "Pong", value: 1 }, "00 01"],
  ["Ok", { kind: "Ok" }, "01"],
  ["DeviceInfo(mock)", { kind: "DeviceInfo", info: { ...MOCK_DEVICE_INFO } }, `02 ${MOCK_DEVICE_INFO_HEX}`],
  ["Status(sample)", { kind: "Status", status: SAMPLE_STATUS }, `03 ${SAMPLE_STATUS_HEX}`],
  [
    "StatusWithBattery(sample)",
    { kind: "StatusWithBattery", status: { ...SAMPLE_STATUS, central_battery_mv: 4021, peripheral_battery_mv: 4187 } },
    `0b ${SAMPLE_STATUS_HEX} b5 1f db 20`,
  ],
  ["Components", { kind: "Components", components: { local: "Dongle", left: false, right: true } }, "0c 00 00 01"],
  ["Display", { kind: "Display", screens: 2, settings: display }, `0d 02 ${displayHex}`],
  [
    "Layer{1,[ESC, &trans, &mo 2]}",
    { kind: "Layer", layer: 1, keys: [{ kind: "Key", code: 0x29, mods: 0 }, { kind: "Transparent" }, { kind: "MomentaryLayer", layer: 2 }] },
    "04 01 03 02 29 00 01 03 02",
  ],
  ["HoldTapProfile(hmr)", { kind: "HoldTapProfile", profile: HMR_PROFILE }, `05 ${HMR_HEX}`],
  ["Combo(sample)", { kind: "Combo", combo: SAMPLE_COMBO }, `06 ${SAMPLE_COMBO_HEX}`],
  ["DonglePower(default)", { kind: "DonglePower", policy: { ...DEFAULT_DONGLE_POWER } }, "0e 00 00 00 04 10"],
  ["PowerPolicy(default)", { kind: "PowerPolicy", policy: { ...DEFAULT_POWER_POLICY } }, `07 ${DEFAULT_POWER_POLICY_HEX}`],
  ["Error(InvalidLayer)", { kind: "Error", error: "InvalidLayer" }, "08 00"],
  ["Error(Unsupported)", { kind: "Error", error: "Unsupported" }, "08 07"],
  ["Diagnostics(sample)", { kind: "Diagnostics", diagnostics: SAMPLE_DIAGNOSTICS }, `09 ${SAMPLE_DIAGNOSTICS_HEX}`],
  ["ReconnectDiagnostics(fresh boot)", { kind: "ReconnectDiagnostics", reconnect: FRESH_RECONNECT }, "0a 00 00 00 00 00 00 00 00"],
  ["ReconnectDiagnostics(sample)", { kind: "ReconnectDiagnostics", reconnect: SAMPLE_RECONNECT }, `0a ${SAMPLE_RECONNECT_HEX}`],
];

export const SPLIT_EVENT_VECTORS: [string, SplitPeripheralEvent, string][] = [
  ["KeyEvent{1,2,true}", { kind: "KeyEvent", row: 1, col: 2, pressed: true }, "00 01 02 01"],
  ["BatteryLevel{87,3950}", { kind: "BatteryLevel", percent: 87, millivolts: 3950 }, "01 57 ee 1e"],
  ["SleepAck", { kind: "SleepAck" }, "02"],
  ["Pong(300)", { kind: "Pong", value: 300 }, "03 ac 02"],
  // `pressedMask` sits between `seq` and the edge list as an unsigned LEB128 varint.
  ["KeyBatch{0, mask 0, no edges}", { kind: "KeyBatch", seq: 0, pressedMask: 0, edges: [] }, "04 00 00 00"],
  [
    "KeyBatch{255, mask 0x155555, 8 edges}",
    {
      kind: "KeyBatch",
      seq: 255,
      pressedMask: 0x15_5555,
      edges: Array.from({ length: 8 }, (_, r) => ({ row: r, col: 7 - r, pressed: r % 2 === 0 })),
    },
    "04 ff d5 aa 55 08 b8 31 aa 23 9c 15 8e 07",
  ],
  // Worst case: a five-byte mask and eight edges make a 16-byte PDU.
  [
    "KeyBatch{7, mask u32::MAX, 8 edges}",
    {
      kind: "KeyBatch",
      seq: 7,
      pressedMask: 0xffff_ffff,
      edges: Array.from({ length: 8 }, (_, r) => ({ row: r, col: 7 - r, pressed: r % 2 === 0 })),
    },
    "04 07 ff ff ff ff 0f 08 b8 31 aa 23 9c 15 8e 07",
  ],
];

export const SPLIT_COMMAND_VECTORS: [string, SplitCentralCommand, string][] = [
  ["EnterSleep", { kind: "EnterSleep" }, "00"],
  ["SetTxPower(-4)", { kind: "SetTxPower", dbm: -4 }, "01 fc"],
  ["SetTxPower(8)", { kind: "SetTxPower", dbm: 8 }, "01 08"],
  ["SetDebounce{1,10}", { kind: "SetDebounce", press_ms: 1, release_ms: 10 }, "02 01 0a"],
  ["SetBatteryInterval(300)", { kind: "SetBatteryInterval", seconds: 300 }, "03 ac 02"],
  ["Ping(7)", { kind: "Ping", value: 7 }, "04 07"],
  ["EnterBootloader", { kind: "EnterBootloader" }, "05"],
];
