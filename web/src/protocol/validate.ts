/**
 * Client-side validation used by the UI (inline errors) and the mock firmware.
 * These are configurator guard rails; the firmware remains the final authority
 * and may reject values with `RpcError::InvalidParameter`.
 */
import { MAX_BT_PROFILES, MAX_COMBO_KEYS } from "./constants";
import type { Action, ComboDef, DonglePower, HoldTapProfile, PowerPolicy, RpcError } from "./types";

/** nRF52840 RADIO TXPOWER settings (dBm). */
export const NRF52840_TX_POWER_DBM = [-40, -20, -16, -12, -8, -4, 0, 2, 3, 4, 5, 6, 7, 8] as const;
/** BLE 5.3 Connection Subrating: subrate factor range 1..=500. */
export const MAX_SUBRATE_FACTOR = 500;

export interface DeviceLimits {
  keyCount: number;
  layerCount: number;
  profileCount: number;
  comboCount: number;
}

export function validateAction(a: Action, lim: DeviceLimits): RpcError | null {
  switch (a.kind) {
    case "MomentaryLayer":
    case "ToggleLayer":
      return a.layer < lim.layerCount ? null : "InvalidLayer";
    case "HoldTap":
      return a.profile_id < lim.profileCount ? null : "InvalidProfileId";
    case "LayerTap":
      if (a.profile_id >= lim.profileCount) return "InvalidProfileId";
      return a.layer < lim.layerCount ? null : "InvalidLayer";
    case "BtSelect":
    case "BtDisconnect":
      return a.profile < MAX_BT_PROFILES ? null : "InvalidParameter";
    default:
      return null;
  }
}

export function validateHoldTapProfile(p: HoldTapProfile, lim: DeviceLimits): string[] {
  const errs: string[] = [];
  if (p.tapping_term_ms < 1) errs.push("Tapping term must be at least 1 ms.");
  if (p.hold_trigger_mask >> BigInt(lim.keyCount) !== 0n) errs.push(`Hold-trigger mask references keys beyond ${lim.keyCount - 1}.`);
  return errs;
}

export function validateCombo(c: ComboDef, lim: DeviceLimits): string[] {
  const errs: string[] = [];
  if (c.keys.length > MAX_COMBO_KEYS) errs.push(`At most ${MAX_COMBO_KEYS} trigger keys.`);
  if (c.enabled && c.keys.length < 2) errs.push("An enabled combo needs at least 2 trigger keys.");
  if (new Set(c.keys).size !== c.keys.length) errs.push("Trigger keys must be unique.");
  if (c.keys.some((k) => k >= lim.keyCount)) errs.push("Trigger key out of range.");
  if (c.timeout_ms < 1) errs.push("Timeout must be at least 1 ms.");
  if (c.layer_mask === 0 && c.enabled) errs.push("Layer mask is empty — the combo would never fire.");
  const actionErr = validateAction(c.action, lim);
  if (actionErr) errs.push(`Output action: ${actionErr}.`);
  return errs;
}

export function validateDonglePower(p: DonglePower): string[] {
  const errs: string[] = [];
  const times = [p.short_idle_ms, p.deep_idle_ms, p.sleep_timeout_ms];
  if (times.some((ms) => !Number.isInteger(ms) || ms < 0 || ms > 0xffff_ffff)) errs.push("Use whole milliseconds in the u32 range.");
  if (p.short_idle_ms !== 0 && p.short_idle_ms < 100) errs.push("Short idle must be at least 100 ms.");
  if (p.deep_idle_ms && p.deep_idle_ms <= p.short_idle_ms) errs.push("Deep idle must be later than short idle.");
  if (p.sleep_timeout_ms && p.sleep_timeout_ms <= Math.max(p.short_idle_ms, p.deep_idle_ms)) {
    errs.push("Sleep must be later than every enabled idle tier.");
  }
  for (const [label, factor] of [["Short", p.short_idle_subrate], ["Deep", p.deep_idle_subrate]] as const) {
    if (!Number.isInteger(factor) || factor < 1 || factor > MAX_SUBRATE_FACTOR) errs.push(`${label} idle subrate must be 1..${MAX_SUBRATE_FACTOR}.`);
  }
  return errs;
}

export function validatePowerPolicy(p: PowerPolicy): string[] {
  const errs = validateDonglePower(p);
  if (!(NRF52840_TX_POWER_DBM as readonly number[]).includes(p.split_tx_power_dbm)) errs.push("Split TX power is not a supported nRF52840 level.");
  if (!(NRF52840_TX_POWER_DBM as readonly number[]).includes(p.host_tx_power_dbm)) errs.push("Host TX power is not a supported nRF52840 level.");
  if (p.battery_report_interval_s < 10) errs.push("Battery report interval must be at least 10 s.");
  if (p.debounce_press_ms > 50) errs.push("Press debounce above 50 ms is not supported.");
  if (p.debounce_release_ms > 100) errs.push("Release debounce above 100 ms is not supported.");
  return errs;
}
