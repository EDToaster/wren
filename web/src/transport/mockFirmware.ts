/**
 * In-memory model of the Wren central firmware RPC handler. Holds a RAM
 * `DynamicConfig`, a "flash" snapshot, and a simulated power state machine
 * driven by `PowerPolicy` so demo mode shows realistic live status and link
 * diagnostics.
 */
import {
  halfCheckInEvents,
  BATTERY_UNKNOWN,
  isConnected,
  DEFAULT_DONGLE_POWER,
  DEFAULT_POWER_POLICY,
  MOCK_DEVICE_INFO,
  defaultCombos,
  defaultCorneLayers,
  defaultHoldTapProfiles,
  validateAction,
  validateCombo,
  validateHoldTapProfile,
  validateDonglePower,
  validatePowerPolicy,
  type Action,
  type ComboDef,
  type Components,
  type DeviceInfo,
  type DeviceLimits,
  type DisplaySettings,
  type DonglePower,
  type HoldTapProfile,
  type HostLinkDiag,
  type LinkDiagnostics,
  type LiveStatus,
  type OutputMode,
  type PowerPolicy,
  type PowerState,
  type ReconnectDiagnostics,
  type RpcRequest,
  type RpcResponse,
} from "../protocol";
import screens from "../screens.json";

export interface DynamicConfig {
  layers: Action[][];
  profiles: HoldTapProfile[];
  combos: ComboDef[];
  power: PowerPolicy;
  donglePower: DonglePower;
  display: DisplaySettings;
}

export function defaultDynamicConfig(): DynamicConfig {
  return {
    layers: defaultCorneLayers(),
    profiles: defaultHoldTapProfiles(),
    combos: defaultCombos(),
    power: { ...DEFAULT_POWER_POLICY },
    donglePower: { ...DEFAULT_DONGLE_POWER },
    display: {
      screen: 0, brightness_pct: 80, off_after_min: 10,
      host_names: ["", "", "", "", ""],
      layer_names: ["Base", "Nav", "Num", "Sys", "", "", "", ""],
    },
  };
}

function cloneConfig(c: DynamicConfig): DynamicConfig {
  return {
    layers: c.layers.map((l) => l.map((a) => ({ ...a }))),
    profiles: c.profiles.map((p) => ({ ...p })),
    combos: c.combos.map((x) => ({ ...x, keys: [...x.keys], action: { ...x.action } })),
    power: { ...c.power },
    donglePower: { ...c.donglePower },
    display: structuredClone(c.display),
  };
}

export interface MockFirmwareOptions {
  now?: () => number;
  /** Default demo has a USB dongle. Set false for a left-central keyboard. */
  dongle?: boolean;
  legacyDonglePower?: boolean;
  /** Simulate the activity-driven power state machine (default true). */
  simulatePower?: boolean;
  /**
   * Answer `GetDiagnostics` the way firmware without the RPC does: builds that
   * predate discriminant 15 reply `CodecError`, builds with no diagnostics
   * source reply `Unsupported`.
   */
  legacyDiagnostics?: "CodecError" | "Unsupported";
  /**
   * Answer `GetReconnectDiagnostics` like firmware without it (discriminant
   * 16). Defaults to `legacyDiagnostics`: a build without 15 lacks 16 too.
   */
  legacyReconnect?: "CodecError" | "Unsupported";
  /** Simulate firmware without request 17. */
  legacyStatus?: "CodecError" | "Unsupported";
}

const U16_MAX = 0xffff;
const U32_MAX = 0xffff_ffff;
const SPLIT_INTERVAL_US = 7_500;
/** Events the simulated right half may skip on the split link while idle. */
const MOCK_SPLIT_PERIPHERAL_LATENCY = 4;
/** Split supervision timeout bounds, as in `firmware/src/ble/split.rs`. */
const SPLIT_SUPERVISION_MS = 4_000;
const SPLIT_MAX_SUPERVISION_MS = 32_000;

const NO_HOST: Readonly<HostLinkDiag> = Object.freeze({
  connected: false,
  conn_interval_us: 0,
  peripheral_latency: 0,
  supervision_timeout_ms: 0,
  tx_phy: "Unknown",
  rx_phy: "Unknown",
  att_mtu: 0,
  tune_state: "Idle",
  tune_rung: 0,
});

/**
 * Three bonded hosts that answered the keyboard's 7.5–15 ms / latency 30
 * request differently, so demo mode shows every negotiation outcome:
 * slot 0 granted everything, slot 1 kept the interval but refused peripheral
 * latency, slot 3 kept a slow interval after every fallback rung.
 */
const MOCK_HOSTS: readonly Readonly<HostLinkDiag>[] = [
  { connected: true, conn_interval_us: 7_500, peripheral_latency: 30, supervision_timeout_ms: 4_000, tx_phy: "Le2M", rx_phy: "Le2M", att_mtu: 247, tune_state: "Optimal", tune_rung: 1 },
  { connected: true, conn_interval_us: 15_000, peripheral_latency: 0, supervision_timeout_ms: 2_000, tx_phy: "Le2M", rx_phy: "Le2M", att_mtu: 185, tune_state: "IntervalOnlyNoLatency", tune_rung: 3 },
  NO_HOST,
  { connected: true, conn_interval_us: 30_000, peripheral_latency: 30, supervision_timeout_ms: 6_000, tx_phy: "Le1M", rx_phy: "Le1M", att_mtu: 23, tune_state: "HostSlowOverride", tune_rung: 3 },
];

/** Counters since boot. Demo mode starts from a few hours of plausible use. */
interface DiagCounters {
  hidQueuePeak: number;
  hidQueueDrops: number;
  hidReportsSent: number;
  bleNotifyErrors: number;
  maxNotifyUs: number;
  splitEventsRx: number;
  splitBatchesRx: number;
  subrateRetries: number;
  seqGaps: number;
  activeMs: number;
  shortIdleMs: number;
  deepIdleMs: number;
  matrixWakes: number;
}

function seededCounters(): DiagCounters {
  return {
    hidQueuePeak: 5,
    hidQueueDrops: 0,
    hidReportsSent: 18_436,
    bleNotifyErrors: 2,
    maxNotifyUs: 1_840,
    splitEventsRx: 9_208,
    splitBatchesRx: 6_512,
    subrateRetries: 1,
    seqGaps: 0,
    activeMs: 41 * 60_000,
    shortIdleMs: 18 * 60_000 + 30_000,
    deepIdleMs: 127 * 60_000,
    matrixWakes: 312,
  };
}

export class MockFirmware {
  readonly info: DeviceInfo = { ...MOCK_DEVICE_INFO };
  private ram: DynamicConfig = defaultDynamicConfig();
  private flash: DynamicConfig = defaultDynamicConfig();
  private dirty = false;
  private outputMode: OutputMode = "Usb";
  private readonly now: () => number;
  private readonly bootAt: number;
  private lastActivity: number;
  private readonly dongle: boolean;
  private readonly legacyDonglePower: boolean;
  private readonly simulatePower: boolean;
  private readonly legacyDiagnostics: MockFirmwareOptions["legacyDiagnostics"];
  private readonly legacyReconnect: MockFirmwareOptions["legacyReconnect"];
  private readonly legacyStatus: MockFirmwareOptions["legacyStatus"];
  private counters = seededCounters();
  /** Residency has been added to `counters` up to this instant. */
  private accountedAt: number;
  private touches = 0;
  /** Set when this board enters the bootloader; the transport then drops the link. */
  rebootRequested = false;
  private leftInBootloader = false;
  private rightInBootloader = false;

  constructor(opts: MockFirmwareOptions = {}) {
    this.now = opts.now ?? (() => Date.now());
    this.bootAt = this.now();
    this.lastActivity = this.bootAt;
    this.accountedAt = this.bootAt;
    this.dongle = opts.dongle ?? true;
    this.legacyDonglePower = opts.legacyDonglePower ?? false;
    this.simulatePower = opts.simulatePower ?? true;
    this.legacyDiagnostics = opts.legacyDiagnostics;
    this.legacyReconnect = opts.legacyReconnect ?? opts.legacyDiagnostics;
    this.legacyStatus = opts.legacyStatus ?? this.legacyReconnect;
  }

  private get limits(): DeviceLimits {
    return {
      keyCount: this.info.key_count,
      layerCount: this.info.layer_count,
      profileCount: this.info.hold_tap_profile_count,
      comboCount: this.info.combo_count,
    };
  }

  /** Simulated key activity: one tap, alternating hands (resets idle timers). */
  touch(): void {
    this.accountResidency();
    const c = this.counters;
    if (this.powerState() !== "Active") c.matrixWakes = Math.min(U32_MAX, c.matrixWakes + 1);
    // Press + release reach the host as two reports; a right-hand tap first
    // crosses the split link as two edges packed into one batch.
    c.hidReportsSent = (c.hidReportsSent + 2) >>> 0;
    if (this.touches++ % 2 === 1) {
      c.splitEventsRx = (c.splitEventsRx + 2) >>> 0;
      c.splitBatchesRx = (c.splitBatchesRx + 1) >>> 0;
    }
    this.lastActivity = this.now();
  }

  /** Adds the time since the last call to the tier it was spent in. */
  private accountResidency(): void {
    const now = this.now();
    const from = this.accountedAt;
    if (now <= from) return;
    this.accountedAt = now;
    const c = this.counters;
    const add = (ms: number, spent: number) => Math.min(U32_MAX, ms + spent);
    if (!this.simulatePower) {
      c.activeMs = add(c.activeMs, now - from);
      return;
    }
    const p = this.ram.power;
    const sleepAt = p.sleep_timeout_ms ? this.lastActivity + p.sleep_timeout_ms : Infinity;
    const deepAt = p.deep_idle_ms ? this.lastActivity + p.deep_idle_ms : sleepAt;
    const shortAt = p.short_idle_ms ? this.lastActivity + p.short_idle_ms : deepAt;
    const overlap = (start: number, end: number) => Math.max(0, Math.min(now, end) - Math.max(from, start));
    c.activeMs = add(c.activeMs, overlap(-Infinity, shortAt));
    c.shortIdleMs = add(c.shortIdleMs, overlap(shortAt, deepAt));
    c.deepIdleMs = add(c.deepIdleMs, overlap(deepAt, sleepAt));
  }

  snapshot(): DynamicConfig {
    return cloneConfig(this.ram);
  }

  private powerState(): PowerState {
    if (!this.simulatePower) return "Active";
    const idle = this.now() - this.lastActivity;
    const p = this.ram.power;
    if (p.sleep_timeout_ms !== 0 && idle >= p.sleep_timeout_ms) return "CoordinatedSleep";
    if (p.deep_idle_ms && idle >= p.deep_idle_ms) return "DeepIdle";
    if (p.short_idle_ms && idle >= p.short_idle_ms) return "ShortIdle";
    return "Active";
  }

  private idleFactor(p: DonglePower): number {
    if (!this.simulatePower) return 1;
    const idle = this.now() - this.lastActivity;
    if (p.deep_idle_ms && idle >= p.deep_idle_ms) return p.deep_idle_subrate;
    if (p.short_idle_ms && idle >= p.short_idle_ms) return p.short_idle_subrate;
    return 1;
  }

  // The mock always has a USB host, so dongle sleep cannot start.
  private linkFactor(): number {
    return this.idleFactor(this.dongle && !this.legacyDonglePower ? this.ram.donglePower : this.ram.power);
  }

  status(): LiveStatus {
    const power_state = this.powerState();
    const minutes = (this.now() - this.bootAt) / 60_000;
    const usb = true;
    const { left, right } = this.components();
    const split = (this.dongle && left) || right;
    return {
      power_state,
      output_mode: this.outputMode,
      usb_connected: usb,
      ble_connected: this.dongle || power_state !== "CoordinatedSleep",
      active_bt_profile: 0,
      split_connected: split,
      active_layer_mask: 0b001,
      central_battery_pct: left ? Math.max(0, 94 - Math.floor(minutes / 20)) : BATTERY_UNKNOWN,
      peripheral_battery_pct: right ? Math.max(0, 88 - Math.floor(minutes / 25)) : BATTERY_UNKNOWN,
      split_subrate_factor: split ? this.linkFactor() : 0,
      config_dirty: this.dirty,
    };
  }

  components(): Components {
    const awake = this.powerState() !== "CoordinatedSleep";
    return { local: this.dongle ? "Dongle" : "Left", left: awake && !this.leftInBootloader, right: awake && !this.rightInBootloader };
  }

  diagnostics(): LinkDiagnostics {
    this.accountResidency();
    const state = this.powerState();
    const awake = state !== "CoordinatedSleep";
    const { left, right } = this.components();
    const connected = (this.dongle && left) || right;
    const factor = this.linkFactor();
    const latency = this.dongle && !this.legacyDonglePower ? Math.max(1, Math.floor(halfCheckInEvents(this.idleFactor(this.ram.power)) / factor)) - 1 : MOCK_SPLIT_PERIPHERAL_LATENCY;
    const c = this.counters;
    return {
      active_slot: 0,
      hosts: MOCK_HOSTS.map((h) => ({ ...(this.dongle || awake ? h : NO_HOST) })),
      split: {
        connected,
        conn_interval_us: connected ? SPLIT_INTERVAL_US : 0,
        peripheral_latency: connected ? latency : 0,
        supervision_timeout_ms: connected
          ? Math.min(SPLIT_MAX_SUPERVISION_MS, Math.max(SPLIT_SUPERVISION_MS, Math.round((SPLIT_INTERVAL_US * factor * 3) / 1000)))
          : 0,
        subrate_factor: connected ? factor : 0,
        subrate_continuation: connected && factor > 1 ? 3 : 0,
        tx_phy: connected ? "Le2M" : "Unknown",
        rx_phy: connected ? "Le2M" : "Unknown",
        att_mtu: connected ? 247 : 0,
        subrate_retries: Math.min(U16_MAX, c.subrateRetries),
        seq_gaps: Math.min(U16_MAX, c.seqGaps),
      },
      hid_queue_peak: c.hidQueuePeak,
      hid_queue_drops: c.hidQueueDrops,
      hid_reports_sent: c.hidReportsSent,
      ble_notify_errors: c.bleNotifyErrors,
      max_notify_us: c.maxNotifyUs,
      split_events_rx: c.splitEventsRx,
      split_batches_rx: c.splitBatchesRx,
      active_ms: Math.round(c.activeMs),
      short_idle_ms: Math.round(c.shortIdleMs),
      deep_idle_ms: Math.round(c.deepIdleMs),
      matrix_wakes: c.matrixWakes,
    };
  }

  /** A wake from System OFF that reached the bonded host by directed advertising. */
  reconnect(): ReconnectDiagnostics {
    return {
      woke_from_off: true,
      burst: true,
      directed: "Connected",
      adv_start_ms: 41,
      connect_ms: 58,
      trusted_ms: 212,
      path: "Directed",
      slot: 0,
    };
  }

  handle(req: RpcRequest): RpcResponse {
    const err = (error: Extract<RpcResponse, { kind: "Error" }>["error"]): RpcResponse => ({ kind: "Error", error });
    const lim = this.limits;
    // Read-only telemetry must not look like key activity, or reading it would
    // itself keep the simulated keyboard out of its idle tiers.
    if (!["GetStatus", "GetStatusWithBattery", "Ping", "GetDiagnostics", "GetReconnectDiagnostics", "GetComponents", "GetDisplay", "GetPowerPolicy", "GetDonglePower"].includes(req.kind)) {
      this.touch();
    }

    switch (req.kind) {
      case "Ping":
        return { kind: "Pong", value: req.value };
      case "GetDeviceInfo":
        return { kind: "DeviceInfo", info: { ...this.info } };
      case "GetStatus":
        return { kind: "Status", status: this.status() };
      case "GetStatusWithBattery": {
        if (this.legacyStatus) return err(this.legacyStatus);
        const status = this.status();
        const { left, right } = this.components();
        return {
          kind: "StatusWithBattery",
          status: { ...status, central_battery_mv: left ? 4103 : 0, peripheral_battery_mv: right ? 4031 : 0 },
        };
      }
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
      case "GetDonglePower":
      case "SetDonglePower":
        if (this.legacyDonglePower) return err("CodecError");
        if (!this.dongle) return err("Unsupported");
        if (req.kind === "GetDonglePower") return { kind: "DonglePower", policy: { ...this.ram.donglePower } };
        if (validateDonglePower(req.policy).length) return err("InvalidParameter");
        this.ram.donglePower = { ...req.policy };
        this.dirty = true;
        return { kind: "Ok" };
      case "GetPowerPolicy":
        return { kind: "PowerPolicy", policy: { ...this.ram.power } };
      case "SetPowerPolicy": {
        if (validatePowerPolicy(req.policy).length) return err("InvalidParameter");
        this.ram.power = { ...req.policy };
        this.dirty = true;
        return { kind: "Ok" };
      }
      case "GetDisplay":
        if (!this.dongle) return err("Unsupported");
        return { kind: "Display", screens: screens.length, settings: structuredClone(this.ram.display) };
      case "SetDisplay": {
        if (!this.dongle) return err("Unsupported");
        const { screen, brightness_pct } = req.settings;
        if (screen >= screens.length || brightness_pct < 1 || brightness_pct > 100) return err("InvalidParameter");
        this.ram.display = structuredClone(req.settings);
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
        if (this.dongle && req.mode === "Auto") return err("Unsupported");
        this.outputMode = req.mode;
        return { kind: "Ok" };
      case "EnterBootloader":
        if (!isConnected(this.components(), req.component)) return err("NotConnected");
        if (req.component === this.components().local) this.rebootRequested = true;
        else if (req.component === "Left") this.leftInBootloader = true;
        else if (req.component === "Right") this.rightInBootloader = true;
        return { kind: "Ok" };
      case "GetComponents":
        return { kind: "Components", components: this.components() };
      case "GetDiagnostics":
        if (this.legacyDiagnostics) return err(this.legacyDiagnostics);
        return { kind: "Diagnostics", diagnostics: this.diagnostics() };
      case "GetReconnectDiagnostics":
        if (this.legacyReconnect) return err(this.legacyReconnect);
        return { kind: "ReconnectDiagnostics", reconnect: this.reconnect() };
    }
  }

  /** Simulate a power cycle: RAM is reloaded from flash. */
  reboot(): void {
    this.ram = cloneConfig(this.flash);
    this.dirty = false;
    this.rebootRequested = false;
    this.leftInBootloader = false;
    this.rightInBootloader = false;
    // Diagnostics count from boot.
    for (const key of Object.keys(this.counters) as (keyof DiagCounters)[]) this.counters[key] = 0;
    this.touches = 0;
    this.accountedAt = this.now();
    this.lastActivity = this.accountedAt;
  }
}
