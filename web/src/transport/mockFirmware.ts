/**
 * In-memory model of the Wren central firmware RPC handler. Holds a RAM
 * `DynamicConfig`, a "flash" snapshot, and a simulated power state machine
 * driven by `PowerPolicy` so demo mode shows realistic live status.
 */
import {
  BATTERY_UNKNOWN,
  DEFAULT_POWER_POLICY,
  MOCK_DEVICE_INFO,
  defaultCombos,
  defaultCorneLayers,
  defaultHoldTapProfiles,
  validateAction,
  validateCombo,
  validateHoldTapProfile,
  validatePowerPolicy,
  type Action,
  type ComboDef,
  type DeviceInfo,
  type DeviceLimits,
  type HoldTapProfile,
  type LiveStatus,
  type OutputMode,
  type PowerPolicy,
  type PowerState,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";

export interface DynamicConfig {
  layers: Action[][];
  profiles: HoldTapProfile[];
  combos: ComboDef[];
  power: PowerPolicy;
}

export function defaultDynamicConfig(): DynamicConfig {
  return {
    layers: defaultCorneLayers(),
    profiles: defaultHoldTapProfiles(),
    combos: defaultCombos(),
    power: { ...DEFAULT_POWER_POLICY },
  };
}

function cloneConfig(c: DynamicConfig): DynamicConfig {
  return {
    layers: c.layers.map((l) => l.map((a) => ({ ...a }))),
    profiles: c.profiles.map((p) => ({ ...p })),
    combos: c.combos.map((x) => ({ ...x, keys: [...x.keys], action: { ...x.action } })),
    power: { ...c.power },
  };
}

export interface MockFirmwareOptions {
  now?: () => number;
  /** Simulate the activity-driven power state machine (default true). */
  simulatePower?: boolean;
}

export class MockFirmware {
  readonly info: DeviceInfo = { ...MOCK_DEVICE_INFO };
  private ram: DynamicConfig = defaultDynamicConfig();
  private flash: DynamicConfig = defaultDynamicConfig();
  private dirty = false;
  private outputMode: OutputMode = "Auto";
  private readonly now: () => number;
  private readonly bootAt: number;
  private lastActivity: number;
  private readonly simulatePower: boolean;
  /** Set by `EnterBootloader`; the transport drops the link when true. */
  rebootRequested = false;

  constructor(opts: MockFirmwareOptions = {}) {
    this.now = opts.now ?? (() => Date.now());
    this.bootAt = this.now();
    this.lastActivity = this.bootAt;
    this.simulatePower = opts.simulatePower ?? true;
  }

  private get limits(): DeviceLimits {
    return {
      keyCount: this.info.key_count,
      layerCount: this.info.layer_count,
      profileCount: this.info.hold_tap_profile_count,
      comboCount: this.info.combo_count,
    };
  }

  /** Simulated key activity (resets idle timers). */
  touch(): void {
    this.lastActivity = this.now();
  }

  snapshot(): DynamicConfig {
    return cloneConfig(this.ram);
  }

  private powerState(): PowerState {
    if (!this.simulatePower) return "Active";
    const idle = this.now() - this.lastActivity;
    const p = this.ram.power;
    if (p.sleep_timeout_ms !== 0 && idle >= p.sleep_timeout_ms) return "CoordinatedSleep";
    if (idle >= p.deep_idle_ms) return "DeepIdle";
    if (idle >= p.short_idle_ms) return "ShortIdle";
    return "Active";
  }

  status(): LiveStatus {
    const power_state = this.powerState();
    const p = this.ram.power;
    const subrate = power_state === "ShortIdle" ? p.short_idle_subrate : power_state === "DeepIdle" ? p.deep_idle_subrate : 1;
    const minutes = (this.now() - this.bootAt) / 60_000;
    const usb = true;
    return {
      power_state,
      output_mode: this.outputMode,
      usb_connected: usb,
      ble_connected: this.outputMode === "Ble",
      active_bt_profile: 0,
      split_connected: power_state !== "CoordinatedSleep",
      active_layer_mask: 0b001,
      central_battery_pct: Math.max(0, 94 - Math.floor(minutes / 20)),
      peripheral_battery_pct: power_state === "CoordinatedSleep" ? BATTERY_UNKNOWN : Math.max(0, 88 - Math.floor(minutes / 25)),
      split_subrate_factor: power_state === "CoordinatedSleep" ? 0 : subrate,
      config_dirty: this.dirty,
    };
  }

  handle(req: RpcRequest): RpcResponse {
    const err = (error: Extract<RpcResponse, { kind: "Error" }>["error"]): RpcResponse => ({ kind: "Error", error });
    const lim = this.limits;
    if (req.kind !== "GetStatus" && req.kind !== "Ping") this.touch();

    switch (req.kind) {
      case "Ping":
        return { kind: "Pong", value: req.value };
      case "GetDeviceInfo":
        return { kind: "DeviceInfo", info: { ...this.info } };
      case "GetStatus":
        return { kind: "Status", status: this.status() };
      case "GetLayer": {
        if (req.layer >= lim.layerCount) return err("InvalidLayer");
        return { kind: "Layer", layer: req.layer, keys: this.ram.layers[req.layer]!.map((a) => ({ ...a })) };
      }
      case "SetKey": {
        if (req.layer >= lim.layerCount) return err("InvalidLayer");
        if (req.key_index >= lim.keyCount) return err("InvalidKeyIndex");
        const bad = validateAction(req.action, lim);
        if (bad) return err(bad);
        this.ram.layers[req.layer]![req.key_index] = { ...req.action };
        this.dirty = true;
        return { kind: "Ok" };
      }
      case "GetHoldTapProfile": {
        const p = this.ram.profiles[req.id];
        return p ? { kind: "HoldTapProfile", profile: { ...p } } : err("InvalidProfileId");
      }
      case "SetHoldTapProfile": {
        if (req.profile.id >= lim.profileCount) return err("InvalidProfileId");
        if (validateHoldTapProfile(req.profile, lim).length) return err("InvalidParameter");
        this.ram.profiles[req.profile.id] = { ...req.profile };
        this.dirty = true;
        return { kind: "Ok" };
      }
      case "GetCombo": {
        const c = this.ram.combos[req.id];
        return c ? { kind: "Combo", combo: { ...c, keys: [...c.keys], action: { ...c.action } } } : err("InvalidComboId");
      }
      case "SetCombo": {
        if (req.combo.id >= lim.comboCount) return err("InvalidComboId");
        if (validateCombo(req.combo, lim).length) return err("InvalidParameter");
        this.ram.combos[req.combo.id] = { ...req.combo, keys: [...req.combo.keys], action: { ...req.combo.action } };
        this.dirty = true;
        return { kind: "Ok" };
      }
      case "GetPowerPolicy":
        return { kind: "PowerPolicy", policy: { ...this.ram.power } };
      case "SetPowerPolicy": {
        if (validatePowerPolicy(req.policy).length) return err("InvalidParameter");
        this.ram.power = { ...req.policy };
        this.dirty = true;
        return { kind: "Ok" };
      }
      case "SaveConfig":
        this.flash = cloneConfig(this.ram);
        this.dirty = false;
        return { kind: "Ok" };
      case "ResetDefaults":
        this.ram = defaultDynamicConfig();
        this.flash = defaultDynamicConfig();
        this.dirty = false;
        return { kind: "Ok" };
      case "SetOutputMode":
        this.outputMode = req.mode;
        return { kind: "Ok" };
      case "EnterBootloader":
        this.rebootRequested = true;
        return { kind: "Ok" };
    }
  }

  /** Simulate a power cycle: RAM is reloaded from flash. */
  reboot(): void {
    this.ram = cloneConfig(this.flash);
    this.dirty = false;
    this.rebootRequested = false;
    this.touch();
  }
}
