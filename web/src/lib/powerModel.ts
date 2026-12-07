/**
 * Rough nRF52840 power model used for the "estimated power profile" readout.
 * Numbers are order-of-magnitude estimates (3.0 V, DC/DC on) — not a substitute
 * for measuring with a PPK2.
 */
import { SPLIT_BASE_INTERVAL_MS, type PowerPolicy } from "../protocol";

/** Approximate TX current (mA) per nRF52840 TXPOWER level. */
const TX_CURRENT_MA: Record<number, number> = {
  [-40]: 2.3, [-20]: 2.9, [-16]: 3.0, [-12]: 3.1, [-8]: 3.3, [-4]: 3.4,
  0: 6.4, 2: 7.6, 3: 8.6, 4: 9.6, 5: 11.2, 6: 12.4, 7: 14.0, 8: 16.4,
};

export const txCurrentMa = (dbm: number): number => TX_CURRENT_MA[dbm] ?? 6.4;

/** System ON idle with RTC + RAM retention. */
const SLEEP_FLOOR_UA = 3.0;
/** System OFF with GPIO SENSE wake. */
const SYSTEM_OFF_UA = 0.6;
/** Radio-on time per empty connection event on 2M PHY (TX + RX + ramp), ms. */
const EVENT_RADIO_MS = 0.28;
/** CPU + HFXO startup overhead per connection event (µC). */
const EVENT_OVERHEAD_UC = 0.6;
const RX_CURRENT_MA = 6.3;
/** Host link: 7.5 ms interval with peripheral latency 30 when idle. */
const HOST_IDLE_INTERVAL_MS = 7.5 * 31;
const HOST_ACTIVE_INTERVAL_MS = 7.5;

function eventChargeUc(dbm: number): number {
  // Half the radio time in TX, half in RX.
  return (txCurrentMa(dbm) * EVENT_RADIO_MS) / 2 + (RX_CURRENT_MA * EVENT_RADIO_MS) / 2 + EVENT_OVERHEAD_UC;
}

/** Average current (µA) for a link with the given connection event interval. */
function linkUa(intervalMs: number, dbm: number): number {
  return (eventChargeUc(dbm) / intervalMs) * 1000;
}

export interface StateEstimate {
  state: "Active" | "ShortIdle" | "DeepIdle" | "CoordinatedSleep";
  splitIntervalMs: number | null;
  peripheralUa: number;
  centralUa: number;
}

export function estimateStates(p: PowerPolicy, hostOverBle = true): StateEstimate[] {
  const split = (sub: number) => SPLIT_BASE_INTERVAL_MS * Math.max(1, sub);
  const host = (active: boolean) => (hostOverBle ? linkUa(active ? HOST_ACTIVE_INTERVAL_MS : HOST_IDLE_INTERVAL_MS, p.host_tx_power_dbm) : 0);
  const row = (state: StateEstimate["state"], sub: number, active: boolean): StateEstimate => {
    const s = linkUa(split(sub), p.split_tx_power_dbm);
    return { state, splitIntervalMs: split(sub), peripheralUa: SLEEP_FLOOR_UA + s, centralUa: SLEEP_FLOOR_UA + s + host(active) };
  };
  return [
    row("Active", 1, true),
    row("ShortIdle", p.short_idle_subrate, false),
    row("DeepIdle", p.deep_idle_subrate, false),
    { state: "CoordinatedSleep", splitIntervalMs: null, peripheralUa: SYSTEM_OFF_UA, centralUa: SYSTEM_OFF_UA },
  ];
}

export interface DailyProfile {
  /** Hours per day spent actively typing (keys within short_idle_ms). */
  typingHours: number;
  /** Hours per day the keyboard sits idle but within the sleep timeout window. */
  idleHours: number;
}

export interface BatteryEstimate {
  centralUaAvg: number;
  peripheralUaAvg: number;
  centralDays: number;
  peripheralDays: number;
}

/**
 * Splits each idle gap into ShortIdle (until deep_idle_ms) then DeepIdle; the
 * remaining hours are CoordinatedSleep if a sleep timeout is set.
 */
export function estimateBattery(p: PowerPolicy, capacityMah: number, day: DailyProfile, hostOverBle = true): BatteryEstimate {
  const [active, short, deep, sleep] = estimateStates(p, hostOverBle) as [StateEstimate, StateEstimate, StateEstimate, StateEstimate];
  const shortFrac = Math.min(1, Math.max(0, (p.deep_idle_ms - p.short_idle_ms) / Math.max(1, p.sleep_timeout_ms || 3_600_000)));
  const idleShortH = day.idleHours * Math.min(0.5, shortFrac + 0.1);
  const idleDeepH = day.idleHours - idleShortH;
  const restH = Math.max(0, 24 - day.typingHours - day.idleHours);
  const restState = p.sleep_timeout_ms === 0 ? deep : sleep;
  const avg = (k: "centralUa" | "peripheralUa") =>
    (active[k] * day.typingHours + short[k] * idleShortH + deep[k] * idleDeepH + restState[k] * restH) / 24;
  const c = avg("centralUa");
  const per = avg("peripheralUa");
  const days = (ua: number) => (capacityMah * 1000) / ua / 24;
  return { centralUaAvg: c, peripheralUaAvg: per, centralDays: days(c), peripheralDays: days(per) };
}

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
