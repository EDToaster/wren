/** Human-readable rendering of `Action`s for keycaps, tooltips and lists. */
import { chordExpression, chordLabel, keyName } from "./keycodes";
import type { Action, ActionKind, Component } from "./types";

export interface ActionLabel {
  /** Main keycap legend (tap behavior). */
  tap: string;
  /** Secondary legend (hold behavior), if any. */
  hold?: string;
  /** Long description for tooltips. */
  title: string;
  /** Visual tone used by the keycap renderer. */
  tone: "key" | "mod" | "layer" | "holdtap" | "bt" | "system" | "trans" | "none";
}

export const COMPONENT_LABELS: Record<Component, string> = {
  Dongle: "Dongle",
  Left: "Left half",
  Right: "Right half",
};

export const ACTION_KIND_LABELS: Record<ActionKind, string> = {
  Key: "Key",
  HoldTap: "Hold-Tap",
  LayerTap: "Layer-Tap",
  MomentaryLayer: "Momentary Layer",
  ToggleLayer: "Toggle Layer",
  BtSelect: "BT Select",
  BtClear: "BT Clear",
  BtDisconnect: "BT Disconnect",
  OutputToggle: "Output Toggle",
  Bootloader: "Bootloader",
  BootloaderOn: "Bootloader",
  SleepNow: "Sleep Now",
  Transparent: "Transparent",
  NoOp: "None (NoOp)",
};

const isModifierCode = (code: number) => code >= 0xe0 && code <= 0xe7;

export function layerName(layer: number, names: readonly string[]): string {
  return names[layer] ?? `L${layer}`;
}

export function actionLabel(a: Action, layerNames: readonly string[] = [], profileNames: readonly string[] = []): ActionLabel {
  const profile = (id: number) => profileNames[id] ?? `ht${id}`;
  switch (a.kind) {
    case "NoOp":
      return { tap: "✕", title: "No-op (does nothing)", tone: "none" };
    case "Transparent":
      return { tap: "▽", title: "Transparent (falls through)", tone: "trans" };
    case "Key":
      return {
        tap: chordLabel(a.code, a.mods),
        title: `${chordExpression(a.code, a.mods)} — ${keyName(a.code)}`,
        tone: isModifierCode(a.code) && a.mods === 0 ? "mod" : "key",
      };
    case "MomentaryLayer":
      return { tap: layerName(a.layer, layerNames), hold: "MO", title: `Momentary layer ${a.layer} (${layerName(a.layer, layerNames)})`, tone: "layer" };
    case "ToggleLayer":
      return { tap: layerName(a.layer, layerNames), hold: "TG", title: `Toggle layer ${a.layer} (${layerName(a.layer, layerNames)})`, tone: "layer" };
    case "HoldTap":
      return {
        tap: chordLabel(a.tap_code, a.tap_mods),
        hold: chordLabel(a.hold_code, a.hold_mods),
        title: `&${profile(a.profile_id)} ${chordExpression(a.hold_code, a.hold_mods)} ${chordExpression(a.tap_code, a.tap_mods)} — hold ${keyName(a.hold_code)}, tap ${keyName(a.tap_code)}`,
        tone: "holdtap",
      };
    case "LayerTap":
      return {
        tap: chordLabel(a.tap_code, a.tap_mods),
        hold: layerName(a.layer, layerNames),
        title: `Layer-tap (${profile(a.profile_id)}): hold layer ${a.layer}, tap ${chordExpression(a.tap_code, a.tap_mods)}`,
        tone: "layer",
      };
    case "BtSelect":
      return { tap: `BT${a.profile}`, hold: "BT", title: `Select BLE host profile ${a.profile}`, tone: "bt" };
    case "BtClear":
      return { tap: "CLR", hold: "BT", title: "Clear bond on current BLE profile", tone: "bt" };
    case "BtDisconnect":
      return { tap: `DIS${a.profile}`, hold: "BT", title: `Disconnect BLE host profile ${a.profile} (keeps its bond)`, tone: "bt" };
    case "OutputToggle":
      return { tap: "OUT", hold: "USB/BLE", title: "Toggle USB / BLE output", tone: "system" };
    case "Bootloader":
      return { tap: "BOOT", title: "Reboot into UF2 bootloader (no board chosen)", tone: "system" };
    case "BootloaderOn":
      return { tap: "BOOT", hold: a.component.toUpperCase(), title: `Reboot the ${COMPONENT_LABELS[a.component].toLowerCase()} into its UF2 bootloader`, tone: "system" };
    case "SleepNow":
      return { tap: "SLEEP", title: "Coordinated deep sleep now", tone: "system" };
  }
}

export function actionsEqual(a: Action, b: Action): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}
