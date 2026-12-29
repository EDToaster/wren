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
  | { kind: "BtDisconnect"; profile: number }
  /** Reboot the chosen board, whichever half the key is on. Replaces `Bootloader`, which has no target. */
  | { kind: "BootloaderOn"; component: Component };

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
  "BootloaderOn",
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

export interface DonglePower {
  short_idle_ms: number;
  deep_idle_ms: number;
  sleep_timeout_ms: number;
  short_idle_subrate: number;
  deep_idle_subrate: number;
}

export interface PowerPolicy extends DonglePower {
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

/** Boards that run their own firmware image. */
export const COMPONENTS = ["Dongle", "Left", "Right"] as const;
export type Component = (typeof COMPONENTS)[number];

/** Which boards can be reached right now. */
export interface Components {
  /** The board answering: the dongle, or the left half without one. */
  local: Component;
  left: boolean;
  right: boolean;
}

export function isConnected(c: Components, component: Component): boolean {
  return component === "Dongle" ? c.local === "Dongle" : component === "Left" ? c.left : c.right;
}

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

/** Zero means not yet sampled or disconnected, not an empty battery. */
export interface BatteryVoltages {
  central_battery_mv: number;
  peripheral_battery_mv: number;
}

/** Older firmware only supplies the original LiveStatus fields. */
export type DeviceStatus = LiveStatus & Partial<BatteryVoltages>;

// ---- Link diagnostics (optional RPC, added without changing v1 layouts) ----

/** Host connection-parameter negotiation status. */
export const PARAM_TUNE_STATES = ["Idle", "Negotiating", "Optimal", "IntervalOnlyNoLatency", "HostSlowOverride"] as const;
export type ParamTuneState = (typeof PARAM_TUNE_STATES)[number];

/** Controller-reported PHY; `Unknown` means not observed. */
export const BLE_PHYS = ["Unknown", "Le1M", "Le2M", "LeCoded"] as const;
export type BlePhy = (typeof BLE_PHYS)[number];

/** Number of inline `HostLinkDiag` records in `LinkDiagnostics.hosts` (`[HostLinkDiag; 4]`, no length prefix). */
export const DIAG_HOST_SLOTS = 4;

export interface HostLinkDiag {
  connected: boolean;
  /** `u32` microseconds; zero if disconnected. */
  conn_interval_us: number;
  /** `u16` connection events the keyboard may skip. */
  peripheral_latency: number;
  supervision_timeout_ms: number;
  tx_phy: BlePhy;
  rx_phy: BlePhy;
  att_mtu: number;
  tune_state: ParamTuneState;
  /** Last rung attempted: 0 none, 1 7.5–15 ms, 2 11.25–15 ms, 3 15–15 ms. */
  tune_rung: number;
}

export interface SplitLinkDiag {
  connected: boolean;
  /** `u32` microseconds, before subrating. */
  conn_interval_us: number;
  peripheral_latency: number;
  supervision_timeout_ms: number;
  subrate_factor: number;
  subrate_continuation: number;
  tx_phy: BlePhy;
  rx_phy: BlePhy;
  att_mtu: number;
  subrate_retries: number;
  seq_gaps: number;
}

export interface LinkDiagnostics {
  /** Currently selected host slot (`0..4`). */
  active_slot: number;
  /** Exactly `DIAG_HOST_SLOTS` records in slot order. */
  hosts: HostLinkDiag[];
  split: SplitLinkDiag;
  hid_queue_peak: number;
  /** Saturating. */
  hid_queue_drops: number;
  /** Wrapping `u32`. */
  hid_reports_sent: number;
  ble_notify_errors: number;
  max_notify_us: number;
  /** Wrapping `u32`. */
  split_events_rx: number;
  /** Wrapping `u32`. */
  split_batches_rx: number;
  /** Saturating milliseconds per power tier. */
  active_ms: number;
  short_idle_ms: number;
  deep_idle_ms: number;
  matrix_wakes: number;
}

// ---- Reconnect diagnostics (optional RPC, added without changing v1 layouts) ----

/** How the first host link of a boot came about. */
export const RECONNECT_PATHS = ["None", "Undirected", "Directed"] as const;
export type ReconnectPath = (typeof RECONNECT_PATHS)[number];

/** What became of the first directed advertisement of a boot. */
export const DIRECTED_OUTCOMES = ["NotAttempted", "Connected", "TimedOut", "Refused", "Cancelled"] as const;
export type DirectedOutcome = (typeof DIRECTED_OUTCOMES)[number];

/**
 * How fast this boot reached a host. Times are `u32` milliseconds since the
 * firmware clock started (shortly after reset); 0 means not yet this boot.
 */
export interface ReconnectDiagnostics {
  /** The boot was a key waking the keyboard from System OFF. */
  woke_from_off: boolean;
  /** Host advertising used the 20 ms burst interval this boot. */
  burst: boolean;
  directed: DirectedOutcome;
  adv_start_ms: number;
  connect_ms: number;
  trusted_ms: number;
  path: ReconnectPath;
  /** Profile slot of the first host link. */
  slot: number;
}

export interface DisplaySettings {
  screen: number;
  brightness_pct: number;
  off_after_min: number;
  host_names: string[]; // USB, then Bluetooth 1–4
  layer_names: string[]; // layers 0–7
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
  | { kind: "EnterBootloader"; component: Component }
  /** Optional: firmware built before discriminant 15 answers `Error(CodecError)` or `Error(Unsupported)`. */
  | { kind: "GetDiagnostics" }
  /** Optional: firmware built before discriminant 16 answers `Error(CodecError)` or `Error(Unsupported)`. */
  | { kind: "GetReconnectDiagnostics" }
  | { kind: "GetStatusWithBattery" }
  | { kind: "GetComponents" }
  | { kind: "GetDisplay" }
  | { kind: "SetDisplay"; settings: DisplaySettings }
  | { kind: "GetDonglePower" }
  | { kind: "SetDonglePower"; policy: DonglePower };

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
  "GetDiagnostics",
  "GetReconnectDiagnostics",
  "GetStatusWithBattery",
  "GetComponents",
  "GetDisplay",
  "SetDisplay",
  "GetDonglePower",
  "SetDonglePower",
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
  "NotConnected",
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
  | { kind: "Error"; error: RpcError }
  | { kind: "Diagnostics"; diagnostics: LinkDiagnostics }
  | { kind: "ReconnectDiagnostics"; reconnect: ReconnectDiagnostics }
  | { kind: "StatusWithBattery"; status: LiveStatus & BatteryVoltages }
  | { kind: "Components"; components: Components }
  | { kind: "Display"; screens: number; settings: DisplaySettings }
  | { kind: "DonglePower"; policy: DonglePower };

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
  "Diagnostics",
  "ReconnectDiagnostics",
  "StatusWithBattery",
  "Components",
  "Display",
  "DonglePower",
] as const satisfies readonly RpcResponseKind[];

// ---- Split link PDUs -------------------------------------------------------

export type SplitPeripheralEvent =
  | { kind: "KeyEvent"; row: number; col: number; pressed: boolean }
  | { kind: "BatteryLevel"; percent: number; millivolts: number }
  | { kind: "SleepAck" }
  | { kind: "Pong"; value: number }
  /**
   * Sequenced batch of up to `MAX_SPLIT_BATCH_EDGES` matrix transitions, oldest first.
   * `pressedMask` (u32) is the sender's full pressed-key bitmap, so a central that
   * detects a sequence gap can resynchronise without leaving keys stuck.
   */
  | { kind: "KeyBatch"; seq: number; pressedMask: number; edges: SplitKeyEdge[] };

/** One matrix edge of a `KeyBatch`; on the wire a single byte (row bits 0–2, column bits 3–5, pressed bit 7). */
export interface SplitKeyEdge {
  row: number;
  col: number;
  pressed: boolean;
}

export const MAX_SPLIT_BATCH_EDGES = 8;

export const SPLIT_PERIPHERAL_EVENT_VARIANTS = [
  "KeyEvent",
  "BatteryLevel",
  "SleepAck",
  "Pong",
  "KeyBatch",
] as const satisfies readonly SplitPeripheralEvent["kind"][];

export type SplitCentralCommand =
  | { kind: "EnterSleep" }
  | { kind: "SetTxPower"; dbm: number }
  | { kind: "SetDebounce"; press_ms: number; release_ms: number }
  | { kind: "SetBatteryInterval"; seconds: number }
  | { kind: "Ping"; value: number }
  | { kind: "EnterBootloader" };

export const SPLIT_CENTRAL_COMMAND_VARIANTS = [
  "EnterSleep",
  "SetTxPower",
  "SetDebounce",
  "SetBatteryInterval",
  "Ping",
  "EnterBootloader",
] as const satisfies readonly SplitCentralCommand["kind"][];
