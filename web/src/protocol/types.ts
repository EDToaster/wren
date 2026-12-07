/**
 * TypeScript mirrors of `wren-protocol` schema types.
 *
 * Field names intentionally match the Rust `snake_case` field names in
 * `docs/protocol.md` so byte-for-byte parity can be reviewed side by side.
 * The ORDER of the `*_VARIANTS` arrays below is the postcard discriminant
 * order and must never be reshuffled.
 */

/** Transparent `u16`: HID usage page 0x07, or `0x8000 | consumer_usage`. */
export type KeyCode = number;
/** `u8` modifier bitmask (bit 0 = LCtrl … bit 7 = RGui). */
export type Modifiers = number;

export type Action =
  | { kind: "NoOp" }
  | { kind: "Transparent" }
  | { kind: "Key"; code: KeyCode; mods: Modifiers }
  | { kind: "MomentaryLayer"; layer: number }
  | { kind: "ToggleLayer"; layer: number }
  | {
      kind: "HoldTap";
      profile_id: number;
      hold_code: KeyCode;
      hold_mods: Modifiers;
      tap_code: KeyCode;
      tap_mods: Modifiers;
    }
  | { kind: "LayerTap"; profile_id: number; layer: number; tap_code: KeyCode; tap_mods: Modifiers }
  | { kind: "BtSelect"; profile: number }
  | { kind: "BtClear" }
  | { kind: "OutputToggle" }
  | { kind: "Bootloader" }
  | { kind: "SleepNow" }
  /** Drop the live link to one BLE host profile (`0..MAX_BT_PROFILES`) while keeping its bond. Discriminant 12. */
  | { kind: "BtDisconnect"; profile: number };

export type ActionKind = Action["kind"];

export const ACTION_VARIANTS = [
  "NoOp",
  "Transparent",
  "Key",
  "MomentaryLayer",
  "ToggleLayer",
  "HoldTap",
  "LayerTap",
  "BtSelect",
  "BtClear",
  "OutputToggle",
  "Bootloader",
  "SleepNow",
  "BtDisconnect",
] as const satisfies readonly ActionKind[];

export const HOLD_TAP_FLAVORS = ["HoldPreferred", "Balanced", "TapPreferred"] as const;
export type HoldTapFlavor = (typeof HOLD_TAP_FLAVORS)[number];

export interface HoldTapProfile {
  id: number;
  flavor: HoldTapFlavor;
  tapping_term_ms: number;
  quick_tap_ms: number;
  require_prior_idle_ms: number;
  hold_trigger_on_release: boolean;
  /** `u64`: bit i = key position i triggers early hold resolution. */
  hold_trigger_mask: bigint;
}

export interface ComboDef {
  id: number;
  enabled: boolean;
  /** bit L = active when layer L is highest active (0xFF = all). */
  layer_mask: number;
  timeout_ms: number;
  /** 2..=4 key positions (`heapless::Vec<u8, 4>`). */
  keys: number[];
  action: Action;
}

export interface PowerPolicy {
  short_idle_ms: number;
  deep_idle_ms: number;
  sleep_timeout_ms: number;
  short_idle_subrate: number;
  deep_idle_subrate: number;
  split_tx_power_dbm: number;
  host_tx_power_dbm: number;
  battery_report_interval_s: number;
  debounce_press_ms: number;
  debounce_release_ms: number;
}

export const POWER_STATES = ["Active", "ShortIdle", "DeepIdle", "CoordinatedSleep"] as const;
export type PowerState = (typeof POWER_STATES)[number];

export const OUTPUT_MODES = ["Auto", "Usb", "Ble"] as const;
export type OutputMode = (typeof OUTPUT_MODES)[number];

export interface DeviceInfo {
  protocol_version: number;
  firmware_major: number;
  firmware_minor: number;
  firmware_patch: number;
  key_count: number;
  layer_count: number;
  hold_tap_profile_count: number;
  combo_count: number;
  has_rc_clock: boolean;
}

export interface LiveStatus {
  power_state: PowerState;
  output_mode: OutputMode;
  usb_connected: boolean;
  ble_connected: boolean;
  active_bt_profile: number;
  split_connected: boolean;
  active_layer_mask: number;
  central_battery_pct: number;
  peripheral_battery_pct: number;
  split_subrate_factor: number;
  config_dirty: boolean;
}

export type RpcRequest =
  | { kind: "Ping"; value: number }
  | { kind: "GetDeviceInfo" }
  | { kind: "GetStatus" }
  | { kind: "GetLayer"; layer: number }
  | { kind: "SetKey"; layer: number; key_index: number; action: Action }
  | { kind: "GetHoldTapProfile"; id: number }
  | { kind: "SetHoldTapProfile"; profile: HoldTapProfile }
  | { kind: "GetCombo"; id: number }
  | { kind: "SetCombo"; combo: ComboDef }
  | { kind: "GetPowerPolicy" }
  | { kind: "SetPowerPolicy"; policy: PowerPolicy }
  | { kind: "SaveConfig" }
  | { kind: "ResetDefaults" }
  | { kind: "SetOutputMode"; mode: OutputMode }
  | { kind: "EnterBootloader" };

export type RpcRequestKind = RpcRequest["kind"];

export const RPC_REQUEST_VARIANTS = [
  "Ping",
  "GetDeviceInfo",
  "GetStatus",
  "GetLayer",
  "SetKey",
  "GetHoldTapProfile",
  "SetHoldTapProfile",
  "GetCombo",
  "SetCombo",
  "GetPowerPolicy",
  "SetPowerPolicy",
  "SaveConfig",
  "ResetDefaults",
  "SetOutputMode",
  "EnterBootloader",
] as const satisfies readonly RpcRequestKind[];

export const RPC_ERRORS = [
  "InvalidLayer",
  "InvalidKeyIndex",
  "InvalidProfileId",
  "InvalidComboId",
  "InvalidParameter",
  "StorageError",
  "CodecError",
  "Unsupported",
] as const;
export type RpcError = (typeof RPC_ERRORS)[number];

export type RpcResponse =
  | { kind: "Pong"; value: number }
  | { kind: "Ok" }
  | { kind: "DeviceInfo"; info: DeviceInfo }
  | { kind: "Status"; status: LiveStatus }
  | { kind: "Layer"; layer: number; keys: Action[] }
  | { kind: "HoldTapProfile"; profile: HoldTapProfile }
  | { kind: "Combo"; combo: ComboDef }
  | { kind: "PowerPolicy"; policy: PowerPolicy }
  | { kind: "Error"; error: RpcError };

export type RpcResponseKind = RpcResponse["kind"];

export const RPC_RESPONSE_VARIANTS = [
  "Pong",
  "Ok",
  "DeviceInfo",
  "Status",
  "Layer",
  "HoldTapProfile",
  "Combo",
  "PowerPolicy",
  "Error",
] as const satisfies readonly RpcResponseKind[];

// ---- Split link PDUs -------------------------------------------------------

export type SplitPeripheralEvent =
  | { kind: "KeyEvent"; row: number; col: number; pressed: boolean }
  | { kind: "BatteryLevel"; percent: number; millivolts: number }
  | { kind: "SleepAck" }
  | { kind: "Pong"; value: number };

export const SPLIT_PERIPHERAL_EVENT_VARIANTS = [
  "KeyEvent",
  "BatteryLevel",
  "SleepAck",
  "Pong",
] as const satisfies readonly SplitPeripheralEvent["kind"][];

export type SplitCentralCommand =
  | { kind: "EnterSleep" }
  | { kind: "SetTxPower"; dbm: number }
  | { kind: "SetDebounce"; press_ms: number; release_ms: number }
  | { kind: "SetBatteryInterval"; seconds: number }
  | { kind: "Ping"; value: number };

export const SPLIT_CENTRAL_COMMAND_VARIANTS = [
  "EnterSleep",
  "SetTxPower",
  "SetDebounce",
  "SetBatteryInterval",
  "Ping",
] as const satisfies readonly SplitCentralCommand["kind"][];
