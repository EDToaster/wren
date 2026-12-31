/**
 * Howard's 42-key Corne factory defaults, matching
 * `crates/wren-core/src/corne.rs` (Base / Nav / Num / System layers and the
 * `hml` / `hmr` bilateral hold-tap behaviors).
 *
 * Key position numbering follows ZMK: rows 0..2 are `row * 12 + col` with the
 * left half at cols 0..5 and the right half at cols 6..11; thumbs are 36..38
 * (left, outer -> inner) and 39..41 (right, inner -> outer).
 */
import { CORNE_KEY_COUNT, MAX_COMBOS, MAX_HOLD_TAP_PROFILES, MAX_LAYERS, MOD_LSHIFT, PROTOCOL_VERSION } from "./constants";
import { kc } from "./keycodes";
import type { Action, ComboDef, Component, DeviceInfo, DisplaySettings, DonglePower, HoldTapProfile, PowerPolicy } from "./types";

// ---- Action shorthands -----------------------------------------------------
export const KP = (name: string, mods = 0): Action => ({ kind: "Key", code: kc(name), mods });
export const TRANS: Action = { kind: "Transparent" };
export const NOOP: Action = { kind: "NoOp" };
export const MO = (layer: number): Action => ({ kind: "MomentaryLayer", layer });
export const TG = (layer: number): Action => ({ kind: "ToggleLayer", layer });
export const BT_SEL = (profile: number): Action => ({ kind: "BtSelect", profile });
export const BT_CLR: Action = { kind: "BtClear" };
export const BOOT = (component: Component): Action => ({ kind: "BootloaderOn", component });
export const HT = (profile_id: number, hold: string, tap: string): Action => ({
  kind: "HoldTap",
  profile_id,
  hold_code: kc(hold),
  hold_mods: 0,
  tap_code: kc(tap),
  tap_mods: 0,
});

export const HML_PROFILE_ID = 0;
export const HMR_PROFILE_ID = 1;

// ---- Hand masks ------------------------------------------------------------

export const LEFT_HAND_POSITIONS: readonly number[] = [
  0, 1, 2, 3, 4, 5, 12, 13, 14, 15, 16, 17, 24, 25, 26, 27, 28, 29, 36, 37, 38,
];
export const RIGHT_HAND_POSITIONS: readonly number[] = [
  6, 7, 8, 9, 10, 11, 18, 19, 20, 21, 22, 23, 30, 31, 32, 33, 34, 35, 39, 40, 41,
];

export function positionsToMask(positions: Iterable<number>): bigint {
  let m = 0n;
  for (const p of positions) m |= 1n << BigInt(p);
  return m;
}

export function maskToPositions(mask: bigint, keyCount = 64): number[] {
  const out: number[] = [];
  for (let i = 0; i < keyCount; i++) if ((mask >> BigInt(i)) & 1n) out.push(i);
  return out;
}

/** `0x0070_3f03_f03f`: bits 0-5, 12-17, 24-29, 36-38. */
export const LEFT_HAND_MASK = positionsToMask(LEFT_HAND_POSITIONS);
/** `0x038f_c0fc_0fc0`: bits 6-11, 18-23, 30-35, 39-41. */
export const RIGHT_HAND_MASK = positionsToMask(RIGHT_HAND_POSITIONS);
export const ALL_KEYS_MASK = (1n << BigInt(CORNE_KEY_COUNT)) - 1n;

// ---- Hold-tap profiles -----------------------------------------------------

/** `hml`: left home-row mods resolve hold early on right-hand keys. */
export const HML_PROFILE: HoldTapProfile = {
  id: HML_PROFILE_ID,
  flavor: "Balanced",
  tapping_term_ms: 280,
  quick_tap_ms: 175,
  require_prior_idle_ms: 150,
  hold_trigger_on_release: true,
  hold_trigger_mask: RIGHT_HAND_MASK,
};

/** `hmr`: right home-row mods resolve hold early on left-hand keys. */
export const HMR_PROFILE: HoldTapProfile = {
  id: HMR_PROFILE_ID,
  flavor: "Balanced",
  tapping_term_ms: 280,
  quick_tap_ms: 175,
  require_prior_idle_ms: 150,
  hold_trigger_on_release: true,
  hold_trigger_mask: LEFT_HAND_MASK,
};

/** Unused profile slots (2..8) ship with a neutral Balanced 200 ms profile. */
export function blankHoldTapProfile(id: number): HoldTapProfile {
  return {
    id,
    flavor: "Balanced",
    tapping_term_ms: 200,
    quick_tap_ms: 0,
    require_prior_idle_ms: 0,
    hold_trigger_on_release: false,
    hold_trigger_mask: 0n,
  };
}

// ---- Layers ----------------------------------------------------------------

export const CORNE_LAYER_NAMES = ["Base", "Nav", "Num", "System"] as const;

const BASE: Action[] = [
  KP("ESC"), KP("Q"), KP("W"), KP("E"), KP("R"), KP("T"),
  KP("Y"), KP("U"), KP("I"), KP("O"), KP("P"), KP("BSLH"),
  KP("LSHFT"), KP("A"), KP("S"), KP("D"), HT(HML_PROFILE_ID, "LGUI", "F"), KP("G"),
  KP("H"), HT(HMR_PROFILE_ID, "LGUI", "J"), KP("K"), KP("L"), KP("SEMI"), KP("SQT"),
  KP("LCTRL"), KP("Z"), KP("X"), KP("C"), KP("V"), KP("B"),
  KP("N"), KP("M"), KP("COMMA"), KP("DOT"), KP("FSLH"), KP("RET"),
  KP("LALT"), MO(2), KP("SPACE"),
  KP("BSPC"), MO(1), KP("TAB"),
];

const NAV: Action[] = [
  KP("GRAVE"), KP("F1"), KP("F2"), KP("F3"), KP("F10"), BT_SEL(0),
  TRANS, KP("MINUS"), KP("EQUAL"), TRANS, TRANS, TRANS,
  TRANS, KP("F4"), KP("F5"), KP("F6"), KP("F11"), BT_SEL(1),
  TRANS, KP("LEFT"), KP("DOWN"), KP("UP"), KP("RIGHT"), TRANS,
  TRANS, KP("F7"), KP("F8"), KP("F9"), KP("F12"), BT_SEL(2),
  TRANS, KP("N9", MOD_LSHIFT), KP("N0", MOD_LSHIFT), KP("LBKT"), KP("RBKT"), KP("C_PLAY_PAUSE"),
  TRANS, MO(3), TRANS,
  TRANS, TRANS, TRANS,
];

const NUM: Action[] = [
  KP("TAB"), KP("N1"), KP("N2"), KP("N3"), KP("N0"), TRANS,
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  TRANS, KP("N4"), KP("N5"), KP("N6"), TRANS, TRANS,
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  TRANS, KP("N7"), KP("N8"), KP("N9"), TRANS, TRANS,
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  TRANS, TRANS, TRANS,
  KP("DEL"), MO(3), TRANS,
];

/** Hold the Nav or Num layer key, then the other one. */
const SYSTEM: Action[] = [
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  BT_CLR, TRANS, TRANS, TRANS, TRANS, BOOT("Dongle"),
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  TRANS, TRANS, TRANS, TRANS, TRANS, BOOT("Left"),
  TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,
  TRANS, TRANS, TRANS, TRANS, TRANS, BOOT("Right"),
  TRANS, TRANS, TRANS,
  TRANS, TRANS, TRANS,
];

/** Returns fresh copies of all `MAX_LAYERS` layers (4 defined + 4 transparent). */
export function defaultCorneLayers(): Action[][] {
  const defined = [BASE, NAV, NUM, SYSTEM];
  return Array.from({ length: MAX_LAYERS }, (_, i) =>
    (defined[i] ?? new Array<Action>(CORNE_KEY_COUNT).fill(TRANS)).map((a) => ({ ...a })),
  );
}

export function defaultHoldTapProfiles(): HoldTapProfile[] {
  return Array.from({ length: MAX_HOLD_TAP_PROFILES }, (_, i) =>
    i === HML_PROFILE_ID ? { ...HML_PROFILE } : i === HMR_PROFILE_ID ? { ...HMR_PROFILE } : blankHoldTapProfile(i),
  );
}

export function blankCombo(id: number): ComboDef {
  return { id, enabled: false, layer_mask: 0xff, timeout_ms: 50, keys: [], action: { kind: "NoOp" } };
}

export function defaultCombos(): ComboDef[] {
  return Array.from({ length: MAX_COMBOS }, (_, i) => blankCombo(i));
}

export const DEFAULT_DONGLE_POWER: Readonly<DonglePower> = Object.freeze({
  short_idle_ms: 0,
  deep_idle_ms: 0,
  sleep_timeout_ms: 0,
  short_idle_subrate: 4,
  deep_idle_subrate: 16,
});

export const DEFAULT_POWER_POLICY: Readonly<PowerPolicy> = Object.freeze({
  short_idle_ms: 60_000,
  deep_idle_ms: 300_000,
  sleep_timeout_ms: 7_200_000,
  short_idle_subrate: 4,
  deep_idle_subrate: 16,
  split_tx_power_dbm: -4,
  host_tx_power_dbm: 0,
  battery_report_interval_s: 300,
  debounce_press_ms: 1,
  debounce_release_ms: 10,
});

/**
 * Dongle screen defaults, matching `DisplaySettings::default()`: screen 1 at
 * 100 %, never turning off, Bluetooth profiles 0 and 1 named DESK and MAC.
 */
export function defaultDisplaySettings(): DisplaySettings {
  return {
    screen: 1,
    brightness_pct: 100,
    off_after_min: 0,
    host_names: ["", "DESK", "MAC", "", ""],
    layer_names: ["Base", "Nav", "Num", "Sys", "", "", "", ""],
  };
}

export const MOCK_DEVICE_INFO: Readonly<DeviceInfo> = Object.freeze({
  protocol_version: PROTOCOL_VERSION,
  firmware_major: 0,
  firmware_minor: 1,
  firmware_patch: 0,
  key_count: CORNE_KEY_COUNT,
  layer_count: MAX_LAYERS,
  hold_tap_profile_count: MAX_HOLD_TAP_PROFILES,
  combo_count: MAX_COMBOS,
  has_rc_clock: false,
});
