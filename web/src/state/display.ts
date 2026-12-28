import { useCallback, useMemo, useState } from "react";
import type { Action, DisplaySettings } from "../protocol";

export function usedLayers(layers: Action[][], keyCount: number): number {
  for (let i = layers.length - 1; i > 0; i--) {
    if (layers[i].some((key, index) => index < keyCount && key.kind !== "Transparent")) return i + 1;
  }
  return 1;
}

export function mergeDisplay(base: DisplaySettings, draft: DisplaySettings, latest: DisplaySettings): DisplaySettings {
  return {
    screen: draft.screen !== base.screen ? draft.screen : latest.screen,
    brightness_pct: draft.brightness_pct !== base.brightness_pct ? draft.brightness_pct : latest.brightness_pct,
    off_after_min: draft.off_after_min !== base.off_after_min ? draft.off_after_min : latest.off_after_min,
    host_names: draft.host_names.map((n, i) => n !== base.host_names[i] ? n : latest.host_names[i]),
    layer_names: draft.layer_names.map((n, i) => n !== base.layer_names[i] ? n : latest.layer_names[i]),
  };
}

interface Edit {
  device: string;
  base: DisplaySettings;
  value: DisplaySettings;
}

// Keep the draft above the tabs and separate from settings read from the device.
export function useDisplayDraft(device: string, saved?: DisplaySettings) {
  const [edit, setEdit] = useState<Edit | null>(null);
  const draft = useMemo(() => saved && edit?.device === device
    ? mergeDisplay(edit.base, edit.value, saved) : saved, [edit, device, saved]);
  const change = useCallback((patch: Partial<DisplaySettings>) => {
    if (!saved) return;
    setEdit((prev) => {
      const current = prev?.device === device ? mergeDisplay(prev.base, prev.value, saved) : saved;
      const value = { ...current, ...patch };
      return JSON.stringify(value) === JSON.stringify(saved) ? null : { device, base: saved, value };
    });
  }, [saved, device]);
  const dirty = draft !== saved && JSON.stringify(draft) !== JSON.stringify(saved);
  const revert = () => setEdit((prev) => prev === edit ? null : prev);
  return draft && { draft, dirty, change, revert };
}
