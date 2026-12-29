/**
 * Calibrated nRF52840 current model behind the Power tab. It is the same model
 * as `tools/wren-sim/src/power.rs`, in closed form so it can react to a draft
 * policy and to the link parameters a host actually granted.
 *
 * Calibration sources:
 *  - Radio currents: nRF52840 Product Specification, RADIO electrical
 *    specification, DC/DC enabled at 3 V.
 *    https://docs.nordicsemi.com/r/bundle/ps_nrf52840/page/radio.html
 *  - Per-event overhead (HFXO start, radio ramp, SoftDevice/CPU work) and the
 *    nice!nano v2 regulator: ZMK power profiler measurements.
 *    https://github.com/zmkfirmware/zmk/blob/main/docs/src/data/power.js
 *
 * The firmware cannot measure its own current, so every microamp here is a
 * projection. What can be measured are the inputs: `LinkDiagnostics` reports
 * the connection parameters each link really negotiated and how long the board
 * spent in each power tier.
 */
import { DEFAULT_POWER_POLICY, SPLIT_BASE_INTERVAL_MS, halfCheckInEvents, type BlePhy, type DonglePower, type LinkDiagnostics, type PowerPolicy, type PowerState } from "../protocol";

// ---- Radio currents (nRF52840 PS, DC/DC, 3 V) -------------------------------

/** TX current (mA) at the output powers the product specification lists. */
const TX_CURRENT_SPEC_MA: readonly (readonly [dbm: number, ma: number])[] = [
  [-40, 2.3],
  [-20, 2.7],
  [-16, 2.8],
  [-12, 3.0],
  [-8, 3.3],
  [-4, 3.1],
  [0, 4.8],
  [4, 9.6],
  [8, 14.8],
];

/** Whether Nordic publishes a TX current for this level (others are interpolated). */
export const isSpecifiedTxPower = (dbm: number): boolean => TX_CURRENT_SPEC_MA.some(([d]) => d === dbm);

/**
 * TX current (mA) for an nRF52840 `TXPOWER` level. Levels the specification
 * does not list (+2, +3, +5, +6, +7 dBm) are interpolated between neighbours.
 */
export function txCurrentMa(dbm: number): number {
  const table = TX_CURRENT_SPEC_MA;
  const first = table[0]!;
  const last = table[table.length - 1]!;
  if (dbm <= first[0]) return first[1];
  if (dbm >= last[0]) return last[1];
  for (let i = 1; i < table.length; i++) {
    const [hiDbm, hiMa] = table[i]!;
    if (dbm > hiDbm) continue;
    const [loDbm, loMa] = table[i - 1]!;
    const ma = loMa + ((hiMa - loMa) * (dbm - loDbm)) / (hiDbm - loDbm);
    return Math.round(ma * 10) / 10;
  }
  return last[1];
}

export const RX_CURRENT_1M_MA = 4.6;
export const RX_CURRENT_2M_MA = 5.2;

/** PHYs the model distinguishes. `Unknown` readings fall back to an assumption. */
export type ModelPhy = Exclude<BlePhy, "Unknown">;

/** Coded PHY shares the 1 Msym/s receiver, so it draws the 1M RX current. */
const rxCurrentMa = (phy: ModelPhy): number => (phy === "Le2M" ? RX_CURRENT_2M_MA : RX_CURRENT_1M_MA);

/** Airtime (ms) of one empty data PDU: 80 bits at 1M, 88 at 2M, S=8 coding on Coded. */
const EMPTY_PDU_AIR_MS: Record<ModelPhy, number> = { Le1M: 0.08, Le2M: 0.044, LeCoded: 0.72 };

// ---- SoC and board floors ---------------------------------------------------

/** System ON idle, full RAM retention, RTC running; LF clock source added separately. */
const SYSTEM_ON_FLOOR_UA = 2.77;
/** System OFF with GPIO SENSE wake. */
const SYSTEM_OFF_FLOOR_UA = 1.0;
const LF_XTAL_UA = 0.23;
/** LFRC oscillator plus its periodic calibration (HFXO run for 7.82 µC every 8 s). */
const LF_RC_UA = 0.7 + 7.82 / 8;
/** Sleep clock accuracy each oscillator can advertise. */
const LF_XTAL_PPM = 20;
const LF_RC_PPM = 500;
/** Sleep clock accuracy assumed for a phone or laptop central. */
const HOST_PEER_PPM = 50;

/**
 * nice!nano v2 quiescent draw outside the SoC: 15 µA LDO plus about 3 µA of
 * other leakage (ZMK power profiler). It never sleeps, so it sets the ceiling
 * on battery life once the radio is quiet.
 */
export const NICE_NANO_V2_QUIESCENT_UA = 18;

// ---- Per-event calibration (ZMK power profiler) -----------------------------

export type LinkRole = "host" | "splitCentral" | "splitPeripheral";

/**
 * Charge (µC) of one connection event at the reference point ZMK measured:
 * 0 dBm, 1M PHY, empty PDUs. Each is ZMK's idle current times the event
 * spacing it was measured at (7.5 ms, with 30 events skipped where the role is
 * a peripheral that may use latency).
 */
const REFERENCE_EVENT_UC: Record<LinkRole, number> = {
  host: (23 * 7.5 * 31) / 1000,
  splitCentral: (490 * 7.5) / 1000,
  splitPeripheral: (20 * 7.5 * 31) / 1000,
};
const REFERENCE_TX_MA = 4.8;
const REFERENCE_AIR_MS = EMPTY_PDU_AIR_MS.Le1M;

/** A peripheral opens its receiver early to cover both clocks' drift; a central does not. */
const LISTENS_EARLY: Record<LinkRole, boolean> = { host: true, splitCentral: false, splitPeripheral: true };

export interface LinkCurrentInput {
  role: LinkRole;
  /** Spacing between the events this device actually attends, ms. */
  intervalMs: number;
  txDbm: number;
  /** PHY this device transmits on. */
  txPhy: ModelPhy;
  /** PHY this device receives on. */
  rxPhy: ModelPhy;
  rcClock: boolean;
}

/** Average current (µA) one BLE connection adds at the given attended-event spacing. */
export function linkCurrentUa(link: LinkCurrentInput): number {
  const { role, intervalMs } = link;
  if (!(intervalMs > 0)) return 0;
  const rxMa = rxCurrentMa(link.rxPhy);
  // Everything in the reference event that is not airtime: this part does not
  // change with TX power or PHY.
  const overheadUc = REFERENCE_EVENT_UC[role] - REFERENCE_AIR_MS * (REFERENCE_TX_MA + RX_CURRENT_1M_MA);
  let chargeUc =
    overheadUc + EMPTY_PDU_AIR_MS[link.txPhy] * txCurrentMa(link.txDbm) + EMPTY_PDU_AIR_MS[link.rxPhy] * rxMa;
  if (LISTENS_EARLY[role]) {
    const localPpm = link.rcClock ? LF_RC_PPM : LF_XTAL_PPM;
    // The other half runs the same build, so it has the same LF clock.
    const peerPpm = role === "host" ? HOST_PEER_PPM : localPpm;
    chargeUc += rxMa * intervalMs * (peerPpm + localPpm) * 1e-6;
  }
  return (chargeUc * 1000) / intervalMs;
}

// ---- Typing workload --------------------------------------------------------

/** Charge (µC) of one full matrix scan: GPIO reads, timer and executor wake. */
const SCAN_UC = 0.45;
/** `wren-sim` workload: 5 taps/s alternating hands, each key held 35 ms. */
const TAPS_PER_SECOND_PER_HAND = 2.5;
const TAP_HELD_MS = 35;
/** One scan on the press edge, eleven while the 10 ms release debounce settles. */
const EDGE_SCANS_PER_TAP = 12;
/** The 1 kHz scan runs for as long as a key is held. */
const HELD_SCAN_UA = SCAN_UC * 1000;
const TYPING_SCAN_UA =
  TAPS_PER_SECOND_PER_HAND * (EDGE_SCANS_PER_TAP * SCAN_UC + (HELD_SCAN_UA * TAP_HELD_MS) / 1000);
/**
 * The right half attends every 7.5 ms anchor for 30 ms after each edge (the
 * packet plus three continuation events), so 65 ms per 35 ms tap.
 */
const RIGHT_BUSY_FRACTION = (TAPS_PER_SECOND_PER_HAND * (TAP_HELD_MS + 30)) / 1000;

// ---- Inputs -----------------------------------------------------------------

export interface HostLinkModel {
  intervalMs: number;
  /** Connection events the keyboard may skip while it has nothing to send. */
  latency: number;
  /** Keyboard → host. */
  txPhy: ModelPhy;
  /** Host → keyboard. */
  rxPhy: ModelPhy;
}

export interface SplitLinkModel {
  /** Base connection interval before subrating, ms. */
  intervalMs: number;
  /** Subrated events the right half may skip while idle. The left half cannot skip. */
  peripheralLatency: number;
  /** Left (central) → right. */
  centralTxPhy: ModelPhy;
  /** Right → left (central). */
  centralRxPhy: ModelPhy;
}

export interface PowerModelInputs {
  /** Estimate two peripherals with an always-listening USB dongle. */
  dongle?: boolean;
  /** LFRC instead of a 32.768 kHz crystal (`rc-clock` firmware feature). */
  rcClock: boolean;
  /** False when the left half is on USB: no BLE host link to pay for. */
  hostOverBle: boolean;
  host: HostLinkModel;
  /** Other bonded hosts that stay connected while not selected. */
  backgroundHosts: HostLinkModel[];
  split: SplitLinkModel;
  /** Regulator and board leakage added to every SoC figure, µA. */
  boardQuiescentUa: number;
}

/**
 * What the firmware asks for and a cooperative host grants: 7.5–15 ms with
 * peripheral latency 30 on the host link, and a 2M split link whose right half
 * may skip four subrated events.
 */
export const DEFAULT_MODEL_INPUTS: PowerModelInputs = {
  rcClock: false,
  hostOverBle: true,
  host: { intervalMs: 15, latency: 30, txPhy: "Le1M", rxPhy: "Le1M" },
  backgroundHosts: [],
  split: { intervalMs: SPLIT_BASE_INTERVAL_MS, peripheralLatency: 4, centralTxPhy: "Le2M", centralRxPhy: "Le2M" },
  boardQuiescentUa: NICE_NANO_V2_QUIESCENT_UA,
};

/** Where a link's parameters came from. */
export type ParameterSource = "negotiated" | "modeled";

export interface AppliedDiagnostics {
  inputs: PowerModelInputs;
  /** `negotiated` when the firmware reported the link, `modeled` when the assumption stands. */
  source: { host: ParameterSource; split: ParameterSource };
}

const phyOr = (observed: BlePhy, assumed: ModelPhy): ModelPhy => (observed === "Unknown" ? assumed : observed);

/**
 * Replaces assumed link parameters with the ones the firmware observed. A link
 * that is down keeps its assumption, because a disconnected link says nothing
 * about what will be negotiated next time.
 */
export function applyDiagnostics(assumed: PowerModelInputs, diag: LinkDiagnostics | null): AppliedDiagnostics {
  if (!diag) return { inputs: assumed, source: { host: "modeled", split: "modeled" } };
  const toHost = (h: LinkDiagnostics["hosts"][number]): HostLinkModel => ({
    intervalMs: h.conn_interval_us / 1000,
    latency: h.peripheral_latency,
    txPhy: phyOr(h.tx_phy, assumed.host.txPhy),
    rxPhy: phyOr(h.rx_phy, assumed.host.rxPhy),
  });
  const live = (h: { connected: boolean; conn_interval_us: number }) => h.connected && h.conn_interval_us > 0;
  const active = diag.hosts[diag.active_slot];
  const hostSeen = !!active && live(active);
  const splitSeen = live(diag.split);
  return {
    inputs: {
      ...assumed,
      host: hostSeen ? toHost(active) : assumed.host,
      backgroundHosts: hostSeen
        ? diag.hosts.filter((h, slot) => slot !== diag.active_slot && live(h)).map(toHost)
        : assumed.backgroundHosts,
      split: splitSeen
        ? {
            intervalMs: diag.split.conn_interval_us / 1000,
            peripheralLatency: diag.split.peripheral_latency,
            centralTxPhy: phyOr(diag.split.tx_phy, assumed.split.centralTxPhy),
            centralRxPhy: phyOr(diag.split.rx_phy, assumed.split.centralRxPhy),
          }
        : assumed.split,
    },
    source: { host: hostSeen ? "negotiated" : "modeled", split: splitSeen ? "negotiated" : "modeled" },
  };
}

// ---- Per-tier estimates -----------------------------------------------------

export interface HalfCurrent {
  /** nRF52840 only. */
  socUa: number;
  /** SoC plus regulator and board leakage: what the battery sees. */
  boardUa: number;
}

export interface StateEstimate {
  state: PowerState;
  /** Spacing of split events the left half attends; null when the link is down. */
  splitIntervalMs: number | null;
  /** Spacing of split events the right half attends once latency is applied. */
  peripheralIntervalMs: number | null;
  /** Spacing of host events the left half attends; null without a BLE host. */
  hostIntervalMs: number | null;
  peripheral: HalfCurrent;
  central: HalfCurrent;
}

interface Tier {
  state: PowerState;
  subrate: number;
  /** Keys are going down: scan current, and both links attend every event. */
  typing: boolean;
}

function half(socUa: number, boardUa: number): HalfCurrent {
  return { socUa, boardUa: socUa + boardUa };
}

function tierEstimate(p: PowerPolicy, m: PowerModelInputs, tier: Tier): StateEstimate {
  const floor = SYSTEM_ON_FLOOR_UA + (m.rcClock ? LF_RC_UA : LF_XTAL_UA);
  const scan = tier.typing ? TYPING_SCAN_UA : 0;
  // On a dongle the halves skip events using latency, not link subrating.
  // A snapshot's current latency is not an extra multiplier for every tier.
  const factor = Math.max(1, tier.subrate);
  const centralSplitMs = m.split.intervalMs * (m.dongle ? 1 : factor);
  const peripheralIdleMs = centralSplitMs * (m.dongle ? halfCheckInEvents(factor) : 1 + Math.max(0, m.split.peripheralLatency));
  const splitLink = (role: "splitCentral" | "splitPeripheral", intervalMs: number) =>
    linkCurrentUa({
      role,
      intervalMs,
      txDbm: p.split_tx_power_dbm,
      txPhy: role === "splitCentral" ? m.split.centralTxPhy : m.split.centralRxPhy,
      rxPhy: role === "splitCentral" ? m.split.centralRxPhy : m.split.centralTxPhy,
      rcClock: m.rcClock,
    });
  const hostLink = (h: HostLinkModel, attendEvery: boolean) =>
    linkCurrentUa({
      role: "host",
      intervalMs: h.intervalMs * (attendEvery ? 1 : 1 + Math.max(0, h.latency)),
      txDbm: p.host_tx_power_dbm,
      txPhy: h.txPhy,
      rxPhy: h.rxPhy,
      rcClock: m.rcClock,
    });

  // The firmware attends every host event for the whole Active tier, not only
  // while keys are moving. Hosts that are connected but not selected carry no
  // reports, so they always ride their latency.
  const hostEveryEvent = tier.state === "Active";
  const hostUa = m.hostOverBle
    ? hostLink(m.host, hostEveryEvent) + m.backgroundHosts.reduce((ua, h) => ua + hostLink(h, false), 0)
    : 0;
  const peripheralSplitUa = tier.typing
    ? RIGHT_BUSY_FRACTION * splitLink("splitPeripheral", m.split.intervalMs) +
      (1 - RIGHT_BUSY_FRACTION) * splitLink("splitPeripheral", peripheralIdleMs)
    : splitLink("splitPeripheral", peripheralIdleMs);

  const peripheral = half(floor + scan + peripheralSplitUa, m.boardQuiescentUa);
  return {
    state: tier.state,
    splitIntervalMs: centralSplitMs,
    peripheralIntervalMs: peripheralIdleMs,
    hostIntervalMs: !m.dongle && m.hostOverBle ? m.host.intervalMs * (hostEveryEvent ? 1 : 1 + Math.max(0, m.host.latency)) : null,
    peripheral,
    central: m.dongle ? peripheral : half(floor + scan + splitLink("splitCentral", centralSplitMs) + hostUa, m.boardQuiescentUa),
  };
}

function sleepEstimate(m: PowerModelInputs): StateEstimate {
  const off = half(SYSTEM_OFF_FLOOR_UA, m.boardQuiescentUa);
  return {
    state: "CoordinatedSleep",
    splitIntervalMs: null,
    peripheralIntervalMs: null,
    hostIntervalMs: null,
    peripheral: off,
    central: off,
  };
}

interface TierEstimates {
  typing: StateEstimate;
  /** Active tier after the last key: links still fast, nothing to scan. */
  activeTail: StateEstimate;
  shortIdle: StateEstimate;
  deepIdle: StateEstimate;
  sleep: StateEstimate;
}

function estimateTiers(p: PowerPolicy, m: PowerModelInputs): TierEstimates {
  return {
    typing: tierEstimate(p, m, { state: "Active", subrate: 1, typing: true }),
    activeTail: tierEstimate(p, m, { state: "Active", subrate: 1, typing: false }),
    shortIdle: tierEstimate(p, m, { state: "ShortIdle", subrate: p.short_idle_subrate, typing: false }),
    deepIdle: tierEstimate(p, m, { state: "DeepIdle", subrate: p.deep_idle_subrate, typing: false }),
    sleep: sleepEstimate(m),
  };
}

/** One row per power state. The Active row is the draw while typing. */
export function estimateStates(p: PowerPolicy, m: PowerModelInputs = DEFAULT_MODEL_INPUTS): StateEstimate[] {
  const t = estimateTiers(p, m);
  const rows = [t.typing];
  if (p.short_idle_ms) rows.push(t.shortIdle);
  if (p.deep_idle_ms) rows.push(t.deepIdle);
  if (p.sleep_timeout_ms) rows.push(t.sleep);
  return rows;
}

type TimeKey = "short_idle_ms" | "deep_idle_ms" | "sleep_timeout_ms";

/** Restore a disabled tier within the gap between enabled neighbours. If
 * there is no room at the controls' precision, nudge the next tier later. */
export function enableTier(p: DonglePower, key: TimeKey): Partial<DonglePower> {
  const step = key === "short_idle_ms" ? 100 : key === "deep_idle_ms" ? 1000 : 60_000;
  const before = key === "short_idle_ms" ? 0 : key === "deep_idle_ms" ? p.short_idle_ms : p.deep_idle_ms || p.short_idle_ms;
  const after = key === "sleep_timeout_ms" ? 0 : key === "deep_idle_ms" ? p.sleep_timeout_ms : p.deep_idle_ms || p.sleep_timeout_ms;
  const min = (Math.floor(before / step) + 1) * step;
  const max = after ? (Math.ceil(after / step) - 1) * step : Infinity;
  const time = Math.max(min, Math.min(DEFAULT_POWER_POLICY[key], max));
  const patch: Partial<DonglePower> = { [key]: time };
  if (key === "short_idle_ms" && p.deep_idle_ms && p.deep_idle_ms <= time) patch.deep_idle_ms = 1000;
  const lastIdle = patch.deep_idle_ms ?? time;
  if (key !== "sleep_timeout_ms" && p.sleep_timeout_ms && p.sleep_timeout_ms <= lastIdle) {
    patch.sleep_timeout_ms = (Math.floor(lastIdle / 60_000) + 1) * 60_000;
  }
  return patch;
}

// ---- Daily projection -------------------------------------------------------

export interface DailyProfile {
  /** Hours per day with keys moving. */
  typingHours: number;
  /** Hours per day at the desk but not typing, made of pauses of `pauseSeconds`. */
  idleHours: number;
  /** Typical gap between bursts of typing. */
  pauseSeconds: number;
}

export const DEFAULT_DAILY_PROFILE: DailyProfile = { typingHours: 3, idleHours: 5, pauseSeconds: 60 };

/** Times a day the keyboard is left alone long enough to reach the sleep timeout. */
const AWAY_SESSIONS_PER_DAY = 2;

export interface DayHours {
  typing: number;
  activeTail: number;
  shortIdle: number;
  deepIdle: number;
  sleep: number;
}

export interface HalfBattery extends HalfCurrent {
  /** Days on the given cell, counting the board's quiescent draw. */
  boardDays: number;
  /** Days if only the SoC drew current: the gap to `boardDays` is the regulator. */
  socDays: number;
}

export interface BatteryEstimate {
  central: HalfBattery;
  peripheral: HalfBattery;
  hours: DayHours;
}

/** How a day divides across the tiers under this policy. */
export function dayHours(p: PowerPolicy, day: DailyProfile): DayHours {
  const typing = Math.min(24, Math.max(0, day.typingHours));
  const idle = Math.min(24 - typing, Math.max(0, day.idleHours));
  const pauseMs = Math.max(1, day.pauseSeconds) * 1000;
  const hours = { typing, activeTail: 0, shortIdle: 0, deepIdle: 0, sleep: 0 };
  // Collapse each disabled tier onto the next boundary. Count both desk
  // pauses and longer absences, including sleep during a long desk pause.
  function addPauses(totalHours: number, duration: number) {
    if (duration <= 0) return;
    const sleep = Math.min(duration, p.sleep_timeout_ms || Infinity);
    const deep = Math.min(sleep, p.deep_idle_ms || Infinity);
    const short = Math.min(deep, p.short_idle_ms || Infinity);
    hours.activeTail += totalHours * (short / duration);
    hours.shortIdle += totalHours * ((deep - short) / duration);
    hours.deepIdle += totalHours * ((sleep - deep) / duration);
    hours.sleep += totalHours * ((duration - sleep) / duration);
  }
  addPauses(idle, pauseMs);
  const away = 24 - typing - idle;
  addPauses(away, (away * 3_600_000) / AWAY_SESSIONS_PER_DAY);
  return hours;
}

export function estimateBattery(
  p: PowerPolicy,
  capacityMah: number,
  day: DailyProfile,
  m: PowerModelInputs = DEFAULT_MODEL_INPUTS,
): BatteryEstimate {
  const t = estimateTiers(p, m);
  const hours = dayHours(p, day);
  const days = (ua: number) => (capacityMah * 1000) / ua / 24;
  const side = (k: "central" | "peripheral"): HalfBattery => {
    const socUa =
      (t.typing[k].socUa * hours.typing +
        t.activeTail[k].socUa * hours.activeTail +
        t.shortIdle[k].socUa * hours.shortIdle +
        t.deepIdle[k].socUa * hours.deepIdle +
        t.sleep[k].socUa * hours.sleep) /
      24;
    const boardUa = socUa + m.boardQuiescentUa;
    return { socUa, boardUa, socDays: days(socUa), boardDays: days(boardUa) };
  };
  return { central: side("central"), peripheral: side("peripheral"), hours };
}

// ---- Measured residency -----------------------------------------------------

export type Residency = Pick<LinkDiagnostics, "active_ms" | "short_idle_ms" | "deep_idle_ms">;

export interface ResidencyEstimate {
  central: HalfCurrent;
  peripheral: HalfCurrent;
  totalMs: number;
}

/**
 * Average draw over the awake time the firmware has counted since boot:
 * measured residency weighted by modeled per-tier current. Active time is
 * charged at the typing rate, so this errs high.
 */
export function estimateFromResidency(
  p: PowerPolicy,
  m: PowerModelInputs,
  r: Residency,
): ResidencyEstimate | null {
  const totalMs = r.active_ms + r.short_idle_ms + r.deep_idle_ms;
  if (totalMs <= 0) return null;
  const t = estimateTiers(p, m);
  const side = (k: "central" | "peripheral"): HalfCurrent => {
    const socUa =
      (t.typing[k].socUa * r.active_ms + t.shortIdle[k].socUa * r.short_idle_ms + t.deepIdle[k].socUa * r.deep_idle_ms) /
      totalMs;
    return half(socUa, m.boardQuiescentUa);
  };
  return { central: side("central"), peripheral: side("peripheral"), totalMs };
}

// ---- Formatting -------------------------------------------------------------

export function formatDuration(ms: number): string {
  if (ms === 0) return "disabled";
  if (ms < 1000) return `${ms} ms`;
  const s = ms / 1000;
  if (s < 60) return `${+s.toFixed(1)} s`;
  const m = s / 60;
  if (m < 60) return `${+m.toFixed(1)} min`;
  return `${+(m / 60).toFixed(2)} h`;
}

export function formatCurrent(ua: number): string {
  return ua >= 1000 ? `${(ua / 1000).toFixed(2)} mA` : `${ua.toFixed(ua < 10 ? 1 : 0)} µA`;
}

export function formatDays(days: number): string {
  if (!Number.isFinite(days)) return "—";
  return days >= 365 ? `${(days / 365).toFixed(1)} yr` : `${days.toFixed(days < 10 ? 1 : 0)} days`;
}
