import { expect, it } from "vitest";
import { defaultCorneLayers } from "../protocol";
import { mergeDisplay, usedLayers } from "./display";

it("counts layers through the last non-transparent physical key, like DynamicConfig::used_layers", () => {
  const layers = defaultCorneLayers();
  for (const layer of layers) layer.push({ kind: "NoOp" });
  expect(usedLayers(layers, 42)).toBe(4);
  layers[6][41] = { kind: "NoOp" };
  expect(usedLayers(layers, 42)).toBe(7);
  for (const layer of layers) layer.fill({ kind: "Transparent" });
  expect(usedLayers(layers, 42)).toBe(1);
});

it("applies only edited fields and individual names over the latest keyboard settings", () => {
  const base = {
    screen: 0, brightness_pct: 80, off_after_min: 10,
    host_names: ["USB", "BT1"], layer_names: ["Base", "Nav"],
  };
  const draft = { ...base, off_after_min: 0, host_names: ["", "BT1"], layer_names: ["Base", "Mouse"] };
  const latest = { ...base, screen: 1, brightness_pct: 55, host_names: ["USB", "Desk"], layer_names: ["Main", "Nav"] };
  expect(mergeDisplay(base, draft, latest)).toEqual({
    screen: 1, brightness_pct: 55, off_after_min: 0,
    host_names: ["", "Desk"], layer_names: ["Main", "Mouse"],
  });
});
