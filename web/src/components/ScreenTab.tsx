import { useCallback, useEffect, useRef, useState } from "react";
import { HEIGHT, PRESETS, WIDTH, loadSimulator, startSimulator } from "../lib/simulator";
import { validName } from "../protocol";
import type { useDisplayDraft } from "../state/display";
import screens from "../screens.json";
import { useDevice, type DeviceConfig } from "../state/device";
import { Button, Card, RangeField } from "./ui";

export function ScreenTab({ display, layers, editor }: {
  display: NonNullable<DeviceConfig["display"]>;
  layers: number;
  editor: NonNullable<ReturnType<typeof useDisplayDraft>>;
}) {
  const { setDisplay, refreshDisplay, busy } = useDevice();
  const { draft, change, dirty, revert } = editor;
  const [preset, setPreset] = useState(0);
  const [sim, setSim] = useState<Awaited<ReturnType<typeof loadSimulator>> | null>();
  const canvas = useRef<HTMLCanvasElement>(null);
  const preview = useRef<ReturnType<typeof startSimulator>>(null);
  const choose = useCallback((screen: number) => change({ screen }), [change]);
  useEffect(() => {
    void refreshDisplay();
    window.addEventListener("focus", refreshDisplay);
    return () => window.removeEventListener("focus", refreshDisplay);
  }, [refreshDisplay]);
  useEffect(() => {
    let active = true;
    loadSimulator().then((s) => { if (active) setSim(s); }, () => { if (active) setSim(null); });
    return () => { active = false; };
  }, []);
  useEffect(() => {
    if (!sim || !canvas.current) return;
    const live = startSimulator(sim.panel, canvas.current, draft.screen, preset, choose);
    preview.current = live;
    return () => { live.stop(); preview.current = null; };
  }, [sim, draft.screen, preset, choose]);
  useEffect(() => preview.current?.configure(draft, layers), [sim, draft, layers, preset]);

  const valid = draft.host_names.every((n) => validName(n, 10)) && draft.layer_names.every((n) => validName(n, 6));
  async function apply() {
    if (await setDisplay(display.settings, draft)) revert();
  }
  const designs = Array.from({ length: display.screens }, (_, i) => screens[i] ?? `Design ${i + 1}`);

  return (
    <Card
      title="Dongle screen"
      subtitle={dirty ? "Unapplied changes. Apply to keyboard before saving to flash." : "Try changes here, then apply them to the keyboard. Save to Flash to keep them after unplugging."}
      actions={<>
        <Button size="sm" variant="ghost" disabled={!dirty} onClick={revert}>Revert</Button>
        <Button size="sm" variant="primary" disabled={!dirty || !valid || busy} onClick={() => void apply()}>Apply to keyboard</Button>
      </>}
    >
      <div className="screen-layout">
        <section className="subcard screen-preview">
          <div className="field-head">
            <h3>Preview</h3>
            <select className="select" aria-label="Preview state" value={preset} disabled={!sim || !screens[draft.screen]}
              onChange={(e) => setPreset(Number(e.target.value))}>
              {PRESETS.map((name, i) => <option key={name} value={i}>{name}</option>)}
            </select>
          </div>
          {sim && screens[draft.screen] ? <>
            <canvas ref={canvas} width={WIDTH} height={HEIGHT} tabIndex={0} role="application"
              aria-label={`${designs[draft.screen]} simulator`} aria-describedby="screen-help"
              onContextMenu={(e) => e.preventDefault()} />
            <div className="small muted" id="screen-help">
              Tap a layer or computer. Swipe sideways to switch computers, up for the list or down for batteries.
              <details>
                <summary>Keyboard controls</summary>
                Focus the preview and use arrow keys to swipe. Enter taps the layer or warning. In the list, press 0–4 for a visible computer.
              </details>
            </div>
          </> : <div role="status" className="small muted">
            {sim === undefined ? "Loading preview…" : sim === null
              ? "Preview unavailable. Enable WebAssembly and reload to try the screen. You can still edit settings."
              : "This design needs a newer configurator to preview."}
          </div>}
        </section>
        <section className="subcard">
          <h3>Design</h3>
          <div className="screen-designs">
            {designs.map((name, i) => (
              <label key={i}>
                {sim?.pictures[i] && <img src={sim.pictures[i]} alt="" />}
                <span><input type="radio" name="design" checked={draft.screen === i} onChange={() => choose(i)} />{name}</span>
              </label>
            ))}
          </div>
          <RangeField label="Brightness" value={draft.brightness_pct} min={1} max={100} suffix="%"
            onChange={(brightness_pct) => change({ brightness_pct })} />
          <RangeField label="Turn off after" value={draft.off_after_min} min={0} max={255} suffix="min"
            hint="Set to 0 to keep the screen on while idle." onChange={(off_after_min) => change({ off_after_min })} />
        </section>
        <section className="subcard screen-names">
          <Names title="Computers" names={draft.host_names} limit={10} label={(i) => i === 0 ? "USB" : `BT${i}`}
            onChange={(host_names) => change({ host_names })} />
          <Names title="Layers" names={draft.layer_names} limit={6} label={(i) => `L${i}`}
            onChange={(layer_names) => change({ layer_names })} />
        </section>
      </div>
    </Card>
  );
}

function Names({ title, names, limit, label, onChange }: {
  title: string; names: string[]; limit: number; label: (i: number) => string; onChange: (names: string[]) => void;
}) {
  return (
    <div>
      <h3>{title}</h3>
      <div className="field-hint">Up to {limit} printable ASCII characters each.</div>
      <div className="name-grid">
        {names.map((value, i) => (
          <label key={i}>
            {label(i)}
            <input className="search" value={value} placeholder={label(i)} maxLength={limit}
              spellCheck={false} aria-invalid={!validName(value, limit)}
              onChange={(e) => onChange(names.map((n, j) => i === j ? e.target.value : n))} />
          </label>
        ))}
      </div>
      {names.some((n) => !validName(n, limit)) &&
        <div className="small" role="alert">Use English letters, digits, spaces or ASCII punctuation.</div>}
    </div>
  );
}
