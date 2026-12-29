/**
 * Postcard encoders / decoders for every `wren-protocol` type.
 * Field order and discriminants follow `docs/protocol.md` exactly.
 */
import { MAX_BT_PROFILES, MAX_COMBO_KEYS, MAX_KEYS, MAX_LAYERS } from "./constants";
import { PostcardError, PostcardReader, PostcardWriter } from "./postcard";
import {
  ACTION_VARIANTS,
  BLE_PHYS,
  COMPONENTS,
  DIAG_HOST_SLOTS,
  DIRECTED_OUTCOMES,
  HOLD_TAP_FLAVORS,
  MAX_SPLIT_BATCH_EDGES,
  OUTPUT_MODES,
  PARAM_TUNE_STATES,
  POWER_STATES,
  RECONNECT_PATHS,
  RPC_ERRORS,
  RPC_REQUEST_VARIANTS,
  RPC_RESPONSE_VARIANTS,
  SPLIT_CENTRAL_COMMAND_VARIANTS,
  SPLIT_PERIPHERAL_EVENT_VARIANTS,
  type Action,
  type ComboDef,
  type DeviceInfo,
  type DisplaySettings,
  type DonglePower,
  type HoldTapProfile,
  type HostLinkDiag,
  type LinkDiagnostics,
  type LiveStatus,
  type PowerPolicy,
  type ReconnectDiagnostics,
  type RpcRequest,
  type RpcResponse,
  type SplitCentralCommand,
  type SplitKeyEdge,
  type SplitLinkDiag,
  type SplitPeripheralEvent,
} from "./types";

type W = PostcardWriter;
type R = PostcardReader;

function unreachable(x: never): never {
  throw new PostcardError(`unhandled variant ${JSON.stringify(x)}`);
}

function writeUnitEnum<T extends string>(w: W, variants: readonly T[], value: T, name: string): void {
  const idx = variants.indexOf(value);
  if (idx < 0) throw new PostcardError(`unknown ${name} variant ${value}`);
  w.variant(idx);
}

function readUnitEnum<T extends string>(r: R, variants: readonly T[], name: string): T {
  const idx = r.variant();
  const v = variants[idx];
  if (v === undefined) throw new PostcardError(`invalid ${name} discriminant ${idx}`);
  return v;
}

function variantIndex(variants: readonly string[], kind: string, name: string): number {
  const idx = variants.indexOf(kind);
  if (idx < 0) throw new PostcardError(`unknown ${name} variant ${kind}`);
  return idx;
}

// ---- KeyCode / Modifiers ---------------------------------------------------

export const writeKeyCode = (w: W, code: number): void => void w.u16(code);
export const readKeyCode = (r: R): number => r.u16();
export const writeModifiers = (w: W, mods: number): void => void w.u8(mods);
export const readModifiers = (r: R): number => r.u8();

// ---- Action ----------------------------------------------------------------

export function writeAction(w: W, a: Action): void {
  w.variant(variantIndex(ACTION_VARIANTS, a.kind, "Action"));
  switch (a.kind) {
    case "NoOp":
    case "Transparent":
    case "BtClear":
    case "OutputToggle":
    case "Bootloader":
    case "SleepNow":
      return;
    case "Key":
      writeKeyCode(w, a.code);
      writeModifiers(w, a.mods);
      return;
    case "MomentaryLayer":
    case "ToggleLayer":
      w.u8(a.layer);
      return;
    case "HoldTap":
      w.u8(a.profile_id);
      writeKeyCode(w, a.hold_code);
      writeModifiers(w, a.hold_mods);
      writeKeyCode(w, a.tap_code);
      writeModifiers(w, a.tap_mods);
      return;
    case "LayerTap":
      w.u8(a.profile_id);
      w.u8(a.layer);
      writeKeyCode(w, a.tap_code);
      writeModifiers(w, a.tap_mods);
      return;
    case "BtSelect":
    case "BtDisconnect":
      w.u8(a.profile);
      return;
    case "BootloaderOn":
      writeUnitEnum(w, COMPONENTS, a.component, "Component");
      return;
    default:
      unreachable(a);
  }
}

export function readAction(r: R): Action {
  const kind = readUnitEnum(r, ACTION_VARIANTS, "Action");
  switch (kind) {
    case "NoOp":
    case "Transparent":
    case "BtClear":
    case "OutputToggle":
    case "Bootloader":
    case "SleepNow":
      return { kind };
    case "Key":
      return { kind, code: readKeyCode(r), mods: readModifiers(r) };
    case "MomentaryLayer":
    case "ToggleLayer":
      return { kind, layer: r.u8() };
    case "HoldTap":
      return {
        kind,
        profile_id: r.u8(),
        hold_code: readKeyCode(r),
        hold_mods: readModifiers(r),
        tap_code: readKeyCode(r),
        tap_mods: readModifiers(r),
      };
    case "LayerTap":
      return {
        kind,
        profile_id: r.u8(),
        layer: r.u8(),
        tap_code: readKeyCode(r),
        tap_mods: readModifiers(r),
      };
    case "BtSelect":
    case "BtDisconnect":
      return { kind, profile: r.u8() };
    case "BootloaderOn":
      return { kind, component: readUnitEnum(r, COMPONENTS, "Component") };
    default:
      return unreachable(kind);
  }
}

// ---- HoldTapProfile --------------------------------------------------------

export function writeHoldTapProfile(w: W, p: HoldTapProfile): void {
  w.u8(p.id);
  writeUnitEnum(w, HOLD_TAP_FLAVORS, p.flavor, "HoldTapFlavor");
  w.u16(p.tapping_term_ms);
  w.u16(p.quick_tap_ms);
  w.u16(p.require_prior_idle_ms);
  w.bool(p.hold_trigger_on_release);
  w.u64(p.hold_trigger_mask);
}

export function readHoldTapProfile(r: R): HoldTapProfile {
  return {
    id: r.u8(),
    flavor: readUnitEnum(r, HOLD_TAP_FLAVORS, "HoldTapFlavor"),
    tapping_term_ms: r.u16(),
    quick_tap_ms: r.u16(),
    require_prior_idle_ms: r.u16(),
    hold_trigger_on_release: r.bool(),
    hold_trigger_mask: r.u64(),
  };
}

// ---- ComboDef --------------------------------------------------------------

export function writeComboDef(w: W, c: ComboDef): void {
  if (c.keys.length > MAX_COMBO_KEYS) {
    throw new PostcardError(`combo has ${c.keys.length} keys (max ${MAX_COMBO_KEYS})`);
  }
  w.u8(c.id);
  w.bool(c.enabled);
  w.u8(c.layer_mask);
  w.u16(c.timeout_ms);
  w.seq(c.keys, (ww, k) => ww.u8(k));
  writeAction(w, c.action);
}

export function readComboDef(r: R): ComboDef {
  return {
    id: r.u8(),
    enabled: r.bool(),
    layer_mask: r.u8(),
    timeout_ms: r.u16(),
    keys: r.seq((rr) => rr.u8(), MAX_COMBO_KEYS),
    action: readAction(r),
  };
}

// ---- PowerPolicy -----------------------------------------------------------

export function writeDonglePower(w: W, p: DonglePower): void {
  w.u32(p.short_idle_ms);
  w.u32(p.deep_idle_ms);
  w.u32(p.sleep_timeout_ms);
  w.u16(p.short_idle_subrate);
  w.u16(p.deep_idle_subrate);
}

export function writePowerPolicy(w: W, p: PowerPolicy): void {
  writeDonglePower(w, p);
  w.i8(p.split_tx_power_dbm);
  w.i8(p.host_tx_power_dbm);
  w.u16(p.battery_report_interval_s);
  w.u8(p.debounce_press_ms);
  w.u8(p.debounce_release_ms);
}

export function readDonglePower(r: R): DonglePower {
  return {
    short_idle_ms: r.u32(),
    deep_idle_ms: r.u32(),
    sleep_timeout_ms: r.u32(),
    short_idle_subrate: r.u16(),
    deep_idle_subrate: r.u16(),
  };
}

export function readPowerPolicy(r: R): PowerPolicy {
  return {
    ...readDonglePower(r),
    split_tx_power_dbm: r.i8(),
    host_tx_power_dbm: r.i8(),
    battery_report_interval_s: r.u16(),
    debounce_press_ms: r.u8(),
    debounce_release_ms: r.u8(),
  };
}

// ---- DisplaySettings -------------------------------------------------------

export function validName(name: string, limit: number): boolean {
  return name.length <= limit && !/[^ -~]/.test(name);
}

function writeDisplay(w: W, d: DisplaySettings): void {
  w.u8(d.screen).u8(d.brightness_pct).u8(d.off_after_min);
  // The arrays have fixed sizes. Only the strings get length prefixes.
  const names = (values: string[], count: number, limit: number) => {
    if (values.length !== count) throw new PostcardError(`expected ${count} names`);
    for (const value of values) {
      if (!validName(value, limit)) throw new PostcardError(`expected up to ${limit} printable ASCII characters`);
      w.string(value);
    }
  };
  names(d.host_names, MAX_BT_PROFILES + 1, 10);
  names(d.layer_names, MAX_LAYERS, 6);
}

function readDisplay(r: R): DisplaySettings {
  const name = (limit: number) => {
    const bytes = r.bytes();
    if (bytes.length > limit || bytes.some((b) => b < 32 || b > 126)) throw new PostcardError("invalid display name");
    return String.fromCharCode(...bytes);
  };
  return {
    screen: r.u8(), brightness_pct: r.u8(), off_after_min: r.u8(),
    host_names: Array.from({ length: MAX_BT_PROFILES + 1 }, () => name(10)),
    layer_names: Array.from({ length: MAX_LAYERS }, () => name(6)),
  };
}

// ---- DeviceInfo ------------------------------------------------------------

export function writeDeviceInfo(w: W, d: DeviceInfo): void {
  w.u16(d.protocol_version);
  w.u8(d.firmware_major);
  w.u8(d.firmware_minor);
  w.u8(d.firmware_patch);
  w.u8(d.key_count);
  w.u8(d.layer_count);
  w.u8(d.hold_tap_profile_count);
  w.u8(d.combo_count);
  w.bool(d.has_rc_clock);
}

export function readDeviceInfo(r: R): DeviceInfo {
  return {
    protocol_version: r.u16(),
    firmware_major: r.u8(),
    firmware_minor: r.u8(),
    firmware_patch: r.u8(),
    key_count: r.u8(),
    layer_count: r.u8(),
    hold_tap_profile_count: r.u8(),
    combo_count: r.u8(),
    has_rc_clock: r.bool(),
  };
}

// ---- LiveStatus ------------------------------------------------------------

export function writeLiveStatus(w: W, s: LiveStatus): void {
  writeUnitEnum(w, POWER_STATES, s.power_state, "PowerState");
  writeUnitEnum(w, OUTPUT_MODES, s.output_mode, "OutputMode");
  w.bool(s.usb_connected);
  w.bool(s.ble_connected);
  w.u8(s.active_bt_profile);
  w.bool(s.split_connected);
  w.u8(s.active_layer_mask);
  w.u8(s.central_battery_pct);
  w.u8(s.peripheral_battery_pct);
  w.u16(s.split_subrate_factor);
  w.bool(s.config_dirty);
}

export function readLiveStatus(r: R): LiveStatus {
  return {
    power_state: readUnitEnum(r, POWER_STATES, "PowerState"),
    output_mode: readUnitEnum(r, OUTPUT_MODES, "OutputMode"),
    usb_connected: r.bool(),
    ble_connected: r.bool(),
    active_bt_profile: r.u8(),
    split_connected: r.bool(),
    active_layer_mask: r.u8(),
    central_battery_pct: r.u8(),
    peripheral_battery_pct: r.u8(),
    split_subrate_factor: r.u16(),
    config_dirty: r.bool(),
  };
}

// ---- LinkDiagnostics -------------------------------------------------------

export function writeHostLinkDiag(w: W, h: HostLinkDiag): void {
  w.bool(h.connected);
  w.u32(h.conn_interval_us);
  w.u16(h.peripheral_latency);
  w.u16(h.supervision_timeout_ms);
  writeUnitEnum(w, BLE_PHYS, h.tx_phy, "BlePhy");
  writeUnitEnum(w, BLE_PHYS, h.rx_phy, "BlePhy");
  w.u16(h.att_mtu);
  writeUnitEnum(w, PARAM_TUNE_STATES, h.tune_state, "ParamTuneState");
  w.u8(h.tune_rung);
}

export function readHostLinkDiag(r: R): HostLinkDiag {
  return {
    connected: r.bool(),
    conn_interval_us: r.u32(),
    peripheral_latency: r.u16(),
    supervision_timeout_ms: r.u16(),
    tx_phy: readUnitEnum(r, BLE_PHYS, "BlePhy"),
    rx_phy: readUnitEnum(r, BLE_PHYS, "BlePhy"),
    att_mtu: r.u16(),
    tune_state: readUnitEnum(r, PARAM_TUNE_STATES, "ParamTuneState"),
    tune_rung: r.u8(),
  };
}

export function writeSplitLinkDiag(w: W, s: SplitLinkDiag): void {
  w.bool(s.connected);
  w.u32(s.conn_interval_us);
  w.u16(s.peripheral_latency);
  w.u16(s.supervision_timeout_ms);
  w.u16(s.subrate_factor);
  w.u16(s.subrate_continuation);
  writeUnitEnum(w, BLE_PHYS, s.tx_phy, "BlePhy");
  writeUnitEnum(w, BLE_PHYS, s.rx_phy, "BlePhy");
  w.u16(s.att_mtu);
  w.u16(s.subrate_retries);
  w.u16(s.seq_gaps);
}

export function readSplitLinkDiag(r: R): SplitLinkDiag {
  return {
    connected: r.bool(),
    conn_interval_us: r.u32(),
    peripheral_latency: r.u16(),
    supervision_timeout_ms: r.u16(),
    subrate_factor: r.u16(),
    subrate_continuation: r.u16(),
    tx_phy: readUnitEnum(r, BLE_PHYS, "BlePhy"),
    rx_phy: readUnitEnum(r, BLE_PHYS, "BlePhy"),
    att_mtu: r.u16(),
    subrate_retries: r.u16(),
    seq_gaps: r.u16(),
  };
}

export function writeLinkDiagnostics(w: W, d: LinkDiagnostics): void {
  // `[HostLinkDiag; 4]` is a fixed-size array: postcard writes no length prefix.
  if (d.hosts.length !== DIAG_HOST_SLOTS) {
    throw new PostcardError(`LinkDiagnostics has ${d.hosts.length} host records (must be ${DIAG_HOST_SLOTS})`);
  }
  w.u8(d.active_slot);
  for (const h of d.hosts) writeHostLinkDiag(w, h);
  writeSplitLinkDiag(w, d.split);
  w.u16(d.hid_queue_peak);
  w.u16(d.hid_queue_drops);
  w.u32(d.hid_reports_sent);
  w.u16(d.ble_notify_errors);
  w.u32(d.max_notify_us);
  w.u32(d.split_events_rx);
  w.u32(d.split_batches_rx);
  w.u32(d.active_ms);
  w.u32(d.short_idle_ms);
  w.u32(d.deep_idle_ms);
  w.u32(d.matrix_wakes);
}

export function readLinkDiagnostics(r: R): LinkDiagnostics {
  const active_slot = r.u8();
  const hosts: HostLinkDiag[] = [];
  for (let i = 0; i < DIAG_HOST_SLOTS; i++) hosts.push(readHostLinkDiag(r));
  return {
    active_slot,
    hosts,
    split: readSplitLinkDiag(r),
    hid_queue_peak: r.u16(),
    hid_queue_drops: r.u16(),
    hid_reports_sent: r.u32(),
    ble_notify_errors: r.u16(),
    max_notify_us: r.u32(),
    split_events_rx: r.u32(),
    split_batches_rx: r.u32(),
    active_ms: r.u32(),
    short_idle_ms: r.u32(),
    deep_idle_ms: r.u32(),
    matrix_wakes: r.u32(),
  };
}

// ---- ReconnectDiagnostics --------------------------------------------------

export function writeReconnectDiagnostics(w: W, d: ReconnectDiagnostics): void {
  w.bool(d.woke_from_off);
  w.bool(d.burst);
  writeUnitEnum(w, DIRECTED_OUTCOMES, d.directed, "DirectedOutcome");
  w.u32(d.adv_start_ms);
  w.u32(d.connect_ms);
  w.u32(d.trusted_ms);
  writeUnitEnum(w, RECONNECT_PATHS, d.path, "ReconnectPath");
  w.u8(d.slot);
}

export function readReconnectDiagnostics(r: R): ReconnectDiagnostics {
  return {
    woke_from_off: r.bool(),
    burst: r.bool(),
    directed: readUnitEnum(r, DIRECTED_OUTCOMES, "DirectedOutcome"),
    adv_start_ms: r.u32(),
    connect_ms: r.u32(),
    trusted_ms: r.u32(),
    path: readUnitEnum(r, RECONNECT_PATHS, "ReconnectPath"),
    slot: r.u8(),
  };
}

// ---- RpcRequest ------------------------------------------------------------

export function writeRpcRequest(w: W, req: RpcRequest): void {
  w.variant(variantIndex(RPC_REQUEST_VARIANTS, req.kind, "RpcRequest"));
  switch (req.kind) {
    case "Ping":
      w.u32(req.value);
      return;
    case "GetDeviceInfo":
    case "GetStatus":
    case "GetStatusWithBattery":
    case "GetDonglePower":
    case "GetPowerPolicy":
    case "SaveConfig":
    case "ResetDefaults":
    case "GetComponents":
    case "GetDisplay":
    case "GetDiagnostics":
    case "GetReconnectDiagnostics":
      return;
    case "GetLayer":
      w.u8(req.layer);
      return;
    case "SetKey":
      w.u8(req.layer);
      w.u8(req.key_index);
      writeAction(w, req.action);
      return;
    case "GetHoldTapProfile":
    case "GetCombo":
      w.u8(req.id);
      return;
    case "SetHoldTapProfile":
      writeHoldTapProfile(w, req.profile);
      return;
    case "SetCombo":
      writeComboDef(w, req.combo);
      return;
    case "SetDonglePower":
      writeDonglePower(w, req.policy);
      return;
    case "SetPowerPolicy":
      writePowerPolicy(w, req.policy);
      return;
    case "SetDisplay":
      writeDisplay(w, req.settings);
      return;
    case "SetOutputMode":
      writeUnitEnum(w, OUTPUT_MODES, req.mode, "OutputMode");
      return;
    case "EnterBootloader":
      writeUnitEnum(w, COMPONENTS, req.component, "Component");
      return;
    default:
      unreachable(req);
  }
}

export function readRpcRequest(r: R): RpcRequest {
  const kind = readUnitEnum(r, RPC_REQUEST_VARIANTS, "RpcRequest");
  switch (kind) {
    case "Ping":
      return { kind, value: r.u32() };
    case "GetDeviceInfo":
    case "GetStatus":
    case "GetStatusWithBattery":
    case "GetDonglePower":
    case "GetPowerPolicy":
    case "SaveConfig":
    case "ResetDefaults":
    case "GetComponents":
    case "GetDisplay":
    case "GetDiagnostics":
    case "GetReconnectDiagnostics":
      return { kind };
    case "GetLayer":
      return { kind, layer: r.u8() };
    case "SetKey":
      return { kind, layer: r.u8(), key_index: r.u8(), action: readAction(r) };
    case "GetHoldTapProfile":
    case "GetCombo":
      return { kind, id: r.u8() };
    case "SetHoldTapProfile":
      return { kind, profile: readHoldTapProfile(r) };
    case "SetCombo":
      return { kind, combo: readComboDef(r) };
    case "SetDonglePower":
      return { kind, policy: readDonglePower(r) };
    case "SetPowerPolicy":
      return { kind, policy: readPowerPolicy(r) };
    case "SetDisplay":
      return { kind, settings: readDisplay(r) };
    case "SetOutputMode":
      return { kind, mode: readUnitEnum(r, OUTPUT_MODES, "OutputMode") };
    case "EnterBootloader":
      return { kind, component: readUnitEnum(r, COMPONENTS, "Component") };
    default:
      return unreachable(kind);
  }
}

// ---- RpcResponse -----------------------------------------------------------

export function writeRpcResponse(w: W, res: RpcResponse): void {
  w.variant(variantIndex(RPC_RESPONSE_VARIANTS, res.kind, "RpcResponse"));
  switch (res.kind) {
    case "Pong":
      w.u32(res.value);
      return;
    case "Ok":
      return;
    case "DeviceInfo":
      writeDeviceInfo(w, res.info);
      return;
    case "Status":
      writeLiveStatus(w, res.status);
      return;
    case "Layer":
      if (res.keys.length > MAX_KEYS) throw new PostcardError(`layer has ${res.keys.length} keys (max ${MAX_KEYS})`);
      w.u8(res.layer);
      w.seq(res.keys, writeAction);
      return;
    case "HoldTapProfile":
      writeHoldTapProfile(w, res.profile);
      return;
    case "Combo":
      writeComboDef(w, res.combo);
      return;
    case "DonglePower":
      writeDonglePower(w, res.policy);
      return;
    case "PowerPolicy":
      writePowerPolicy(w, res.policy);
      return;
    case "Display":
      w.u8(res.screens);
      writeDisplay(w, res.settings);
      return;
    case "Error":
      writeUnitEnum(w, RPC_ERRORS, res.error, "RpcError");
      return;
    case "Diagnostics":
      writeLinkDiagnostics(w, res.diagnostics);
      return;
    case "ReconnectDiagnostics":
      writeReconnectDiagnostics(w, res.reconnect);
      return;
    case "StatusWithBattery":
      writeLiveStatus(w, res.status);
      w.u16(res.status.central_battery_mv);
      w.u16(res.status.peripheral_battery_mv);
      return;
    case "Components":
      writeUnitEnum(w, COMPONENTS, res.components.local, "Component");
      w.bool(res.components.left);
      w.bool(res.components.right);
      return;
    default:
      unreachable(res);
  }
}

export function readRpcResponse(r: R): RpcResponse {
  const kind = readUnitEnum(r, RPC_RESPONSE_VARIANTS, "RpcResponse");
  switch (kind) {
    case "Pong":
      return { kind, value: r.u32() };
    case "Ok":
      return { kind };
    case "DeviceInfo":
      return { kind, info: readDeviceInfo(r) };
    case "Status":
      return { kind, status: readLiveStatus(r) };
    case "Layer":
      return { kind, layer: r.u8(), keys: r.seq(readAction, MAX_KEYS) };
    case "HoldTapProfile":
      return { kind, profile: readHoldTapProfile(r) };
    case "Combo":
      return { kind, combo: readComboDef(r) };
    case "DonglePower":
      return { kind, policy: readDonglePower(r) };
    case "PowerPolicy":
      return { kind, policy: readPowerPolicy(r) };
    case "Display":
      return { kind, screens: r.u8(), settings: readDisplay(r) };
    case "Error":
      return { kind, error: readUnitEnum(r, RPC_ERRORS, "RpcError") };
    case "Diagnostics":
      return { kind, diagnostics: readLinkDiagnostics(r) };
    case "ReconnectDiagnostics":
      return { kind, reconnect: readReconnectDiagnostics(r) };
    case "StatusWithBattery":
      return { kind, status: { ...readLiveStatus(r), central_battery_mv: r.u16(), peripheral_battery_mv: r.u16() } };
    case "Components":
      return { kind, components: { local: readUnitEnum(r, COMPONENTS, "Component"), left: r.bool(), right: r.bool() } };
    default:
      return unreachable(kind);
  }
}

// ---- Split link PDUs -------------------------------------------------------

/** `SplitKeyEdge { packed: u8 }`: bit 6 is reserved and always written as zero. */
function writeSplitKeyEdge(w: W, e: SplitKeyEdge): void {
  if (!Number.isInteger(e.row) || e.row < 0 || e.row > 7 || !Number.isInteger(e.col) || e.col < 0 || e.col > 7) {
    throw new PostcardError(`split key edge row ${e.row} / col ${e.col} out of range 0..7`);
  }
  w.u8(e.row | (e.col << 3) | (e.pressed ? 0x80 : 0));
}

function readSplitKeyEdge(r: R): SplitKeyEdge {
  const packed = r.u8();
  return { row: packed & 7, col: (packed >> 3) & 7, pressed: (packed & 0x80) !== 0 };
}

export function writeSplitPeripheralEvent(w: W, e: SplitPeripheralEvent): void {
  w.variant(variantIndex(SPLIT_PERIPHERAL_EVENT_VARIANTS, e.kind, "SplitPeripheralEvent"));
  switch (e.kind) {
    case "KeyEvent":
      w.u8(e.row).u8(e.col).bool(e.pressed);
      return;
    case "BatteryLevel":
      w.u8(e.percent).u16(e.millivolts);
      return;
    case "SleepAck":
      return;
    case "Pong":
      w.u16(e.value);
      return;
    case "KeyBatch":
      if (e.edges.length > MAX_SPLIT_BATCH_EDGES) {
        throw new PostcardError(`key batch has ${e.edges.length} edges (max ${MAX_SPLIT_BATCH_EDGES})`);
      }
      w.u8(e.seq);
      w.u32(e.pressedMask);
      w.seq(e.edges, writeSplitKeyEdge);
      return;
    default:
      unreachable(e);
  }
}

export function readSplitPeripheralEvent(r: R): SplitPeripheralEvent {
  const kind = readUnitEnum(r, SPLIT_PERIPHERAL_EVENT_VARIANTS, "SplitPeripheralEvent");
  switch (kind) {
    case "KeyEvent":
      return { kind, row: r.u8(), col: r.u8(), pressed: r.bool() };
    case "BatteryLevel":
      return { kind, percent: r.u8(), millivolts: r.u16() };
    case "SleepAck":
      return { kind };
    case "Pong":
      return { kind, value: r.u16() };
    case "KeyBatch":
      return { kind, seq: r.u8(), pressedMask: r.u32(), edges: r.seq(readSplitKeyEdge, MAX_SPLIT_BATCH_EDGES) };
    default:
      return unreachable(kind);
  }
}

export function writeSplitCentralCommand(w: W, c: SplitCentralCommand): void {
  w.variant(variantIndex(SPLIT_CENTRAL_COMMAND_VARIANTS, c.kind, "SplitCentralCommand"));
  switch (c.kind) {
    case "EnterSleep":
    case "EnterBootloader":
      return;
    case "SetTxPower":
      w.i8(c.dbm);
      return;
    case "SetDebounce":
      w.u8(c.press_ms).u8(c.release_ms);
      return;
    case "SetBatteryInterval":
      w.u16(c.seconds);
      return;
    case "Ping":
      w.u16(c.value);
      return;
    default:
      unreachable(c);
  }
}

export function readSplitCentralCommand(r: R): SplitCentralCommand {
  const kind = readUnitEnum(r, SPLIT_CENTRAL_COMMAND_VARIANTS, "SplitCentralCommand");
  switch (kind) {
    case "EnterSleep":
    case "EnterBootloader":
      return { kind };
    case "SetTxPower":
      return { kind, dbm: r.i8() };
    case "SetDebounce":
      return { kind, press_ms: r.u8(), release_ms: r.u8() };
    case "SetBatteryInterval":
      return { kind, seconds: r.u16() };
    case "Ping":
      return { kind, value: r.u16() };
    default:
      return unreachable(kind);
  }
}

// ---- Top-level byte helpers ------------------------------------------------

function encodeWith<T>(write: (w: W, v: T) => void, value: T): Uint8Array {
  const w = new PostcardWriter();
  write(w, value);
  return w.finish();
}

function decodeWith<T>(read: (r: R) => T, bytes: Uint8Array): T {
  const r = new PostcardReader(bytes);
  const v = read(r);
  r.end();
  return v;
}

export const encodeAction = (v: Action) => encodeWith(writeAction, v);
export const decodeAction = (b: Uint8Array) => decodeWith(readAction, b);
export const encodeHoldTapProfile = (v: HoldTapProfile) => encodeWith(writeHoldTapProfile, v);
export const decodeHoldTapProfile = (b: Uint8Array) => decodeWith(readHoldTapProfile, b);
export const encodeComboDef = (v: ComboDef) => encodeWith(writeComboDef, v);
export const decodeComboDef = (b: Uint8Array) => decodeWith(readComboDef, b);
export const encodeDonglePower = (v: DonglePower) => encodeWith(writeDonglePower, v);
export const decodeDonglePower = (b: Uint8Array) => decodeWith(readDonglePower, b);
export const encodePowerPolicy = (v: PowerPolicy) => encodeWith(writePowerPolicy, v);
export const decodePowerPolicy = (b: Uint8Array) => decodeWith(readPowerPolicy, b);
export const encodeDeviceInfo = (v: DeviceInfo) => encodeWith(writeDeviceInfo, v);
export const decodeDeviceInfo = (b: Uint8Array) => decodeWith(readDeviceInfo, b);
export const encodeLiveStatus = (v: LiveStatus) => encodeWith(writeLiveStatus, v);
export const decodeLiveStatus = (b: Uint8Array) => decodeWith(readLiveStatus, b);
export const encodeLinkDiagnostics = (v: LinkDiagnostics) => encodeWith(writeLinkDiagnostics, v);
export const decodeLinkDiagnostics = (b: Uint8Array) => decodeWith(readLinkDiagnostics, b);
export const encodeReconnectDiagnostics = (v: ReconnectDiagnostics) => encodeWith(writeReconnectDiagnostics, v);
export const decodeReconnectDiagnostics = (b: Uint8Array) => decodeWith(readReconnectDiagnostics, b);
export const encodeRpcRequest = (v: RpcRequest) => encodeWith(writeRpcRequest, v);
export const decodeRpcRequest = (b: Uint8Array) => decodeWith(readRpcRequest, b);
export const encodeRpcResponse = (v: RpcResponse) => encodeWith(writeRpcResponse, v);
export const decodeRpcResponse = (b: Uint8Array) => decodeWith(readRpcResponse, b);
export const encodeSplitPeripheralEvent = (v: SplitPeripheralEvent) => encodeWith(writeSplitPeripheralEvent, v);
export const decodeSplitPeripheralEvent = (b: Uint8Array) => decodeWith(readSplitPeripheralEvent, b);
export const encodeSplitCentralCommand = (v: SplitCentralCommand) => encodeWith(writeSplitCentralCommand, v);
export const decodeSplitCentralCommand = (b: Uint8Array) => decodeWith(readSplitCentralCommand, b);
