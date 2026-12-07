import { useEffect, useMemo, useRef, useState } from "react";
import {
  ALL_KEYS_MASK,
  HOLD_TAP_FLAVORS,
  LEFT_HAND_MASK,
  MAX_COMBO_KEYS,
  RIGHT_HAND_MASK,
  actionLabel,
  blankCombo,
  maskToPositions,
  validateCombo,
  validateHoldTapProfile,
  type ComboDef,
  type HoldTapFlavor,
  type HoldTapProfile,
} from "../protocol";
import { useDevice, type DeviceConfig } from "../state/device";
import { ActionEditor } from "./ActionEditor";
import { Keyboard } from "./Keyboard";
import { renderActionKey } from "./Keycap";
import { Button, Card, ErrorList, RangeField, Segmented, Toggle, cx } from "./ui";

const FLAVOR_HINT: Record<HoldTapFlavor, string> = {
  HoldPreferred: "Hold as soon as another key is pressed or the tapping term expires.",
  Balanced: "Hold if another key is pressed and released within the hold; tap otherwise.",
  TapPreferred: "Hold only when the tapping term expires.",
};

const jsonEq = (a: unknown, b: unknown) =>
  JSON.stringify(a, (_k, v) => (typeof v === "bigint" ? v.toString() : v)) ===
  JSON.stringify(b, (_k, v) => (typeof v === "bigint" ? v.toString() : v));

function limits(cfg: DeviceConfig) {
  return {
    keyCount: cfg.info.key_count,
    layerCount: cfg.info.layer_count,
    profileCount: cfg.info.hold_tap_profile_count,
    comboCount: cfg.info.combo_count,
  };
}

export function BehaviorsTab() {
  return (
    <div className="tab-body">
      <HoldTapPanel />
      <CombosPanel />
    </div>
  );
}

function HoldTapPanel() {
  const { config, profileNames, layerNames, setProfile } = useDevice();
  const [id, setId] = useState(0);
  const saved = config?.profiles[id];
  const [draft, setDraft] = useState<HoldTapProfile | undefined>(saved);
  useEffect(() => setDraft(saved), [saved]);

  const usage = useMemo(() => {
    const counts = new Map<number, { layer: number; index: number }[]>();
    config?.layers.forEach((l, li) =>
      l.forEach((a, ki) => {
        if (a.kind === "HoldTap" || a.kind === "LayerTap") {
          const arr = counts.get(a.profile_id) ?? [];
          arr.push({ layer: li, index: ki });
          counts.set(a.profile_id, arr);
        }
      }),
    );
    return counts;
  }, [config?.layers]);

  if (!config || !draft || !saved) return null;
  const dirty = !jsonEq(draft, saved);
  const errors = validateHoldTapProfile(draft, limits(config));
  const maskSet = new Set(maskToPositions(draft.hold_trigger_mask, config.info.key_count));
  const users = usage.get(id) ?? [];
  const userSet = new Set(users.filter((u) => u.layer === 0).map((u) => u.index));
  const set = (patch: Partial<HoldTapProfile>) => setDraft({ ...draft, ...patch });
  const toggleKey = (i: number) => set({ hold_trigger_mask: draft.hold_trigger_mask ^ (1n << BigInt(i)) });

  return (
    <Card
      title="Hold-tap profiles"
      subtitle="Named, bilateral hold-tap behaviors referenced by Hold-Tap and Layer-Tap keys."
      actions={
        <>
          <Button size="sm" variant="ghost" disabled={!dirty} onClick={() => setDraft(saved)}>
            Revert
          </Button>
          <Button size="sm" variant="primary" disabled={!dirty || errors.length > 0} onClick={() => void setProfile(draft)}>
            Apply to keyboard
          </Button>
        </>
      }
    >
      <div className="split-layout">
        <nav className="profile-list" aria-label="Hold-tap profiles">
          {config.profiles.map((p, i) => {
            const n = usage.get(i)?.length ?? 0;
            return (
              <button key={i} type="button" className={cx("profile-item", i === id && "active", n === 0 && "unused")} onClick={() => setId(i)}>
                <span className="profile-name">
                  <span className="chip-num">{i}</span>
                  {profileNames[i]}
                </span>
                <span className="profile-meta">
                  {p.flavor} · {p.tapping_term_ms} ms · {n} key{n === 1 ? "" : "s"}
                </span>
              </button>
            );
          })}
        </nav>

        <div className="profile-editor">
          <div className="field">
            <div className="field-head">
              <span className="field-label">Flavor</span>
            </div>
            <Segmented
              value={draft.flavor}
              onChange={(flavor) => set({ flavor })}
              options={HOLD_TAP_FLAVORS.map((f) => ({ value: f, label: f.replace("Preferred", "-preferred") }))}
              ariaLabel="Flavor"
            />
            <div className="field-hint">{FLAVOR_HINT[draft.flavor]}</div>
          </div>
          <div className="grid-3">
            <RangeField label="Tapping term" value={draft.tapping_term_ms} onChange={(v) => set({ tapping_term_ms: v })} min={1} max={65535} sliderMax={600} step={5} suffix="ms" hint="How long a press may last and still count as a tap." />
            <RangeField label="Quick tap" value={draft.quick_tap_ms} onChange={(v) => set({ quick_tap_ms: v })} min={0} max={65535} sliderMax={500} step={5} suffix="ms" hint="Tap-then-hold within this window repeats the tap." />
            <RangeField label="Require prior idle" value={draft.require_prior_idle_ms} onChange={(v) => set({ require_prior_idle_ms: v })} min={0} max={65535} sliderMax={500} step={5} suffix="ms" hint="Typing faster than this always resolves to tap." />
          </div>
          <Toggle
            checked={draft.hold_trigger_on_release}
            onChange={(v) => set({ hold_trigger_on_release: v })}
            label="Hold trigger on release"
            hint="Evaluate hold-trigger positions when the other key is released (enables same-hand mod chords)."
          />

          <div className="mask-head">
            <div>
              <span className="field-label">Hold-trigger key positions</span>
              <div className="field-hint">
                Pressing a highlighted key while this hold-tap is undecided resolves it as a hold. {maskSet.size} of {config.info.key_count} keys ·
                <code className="mask-hex"> 0x{draft.hold_trigger_mask.toString(16).padStart(11, "0")}</code>
              </div>
            </div>
            <div className="preset-row">
              <Button size="sm" onClick={() => set({ hold_trigger_mask: LEFT_HAND_MASK })}>Left hand</Button>
              <Button size="sm" onClick={() => set({ hold_trigger_mask: RIGHT_HAND_MASK })}>Right hand</Button>
              <Button size="sm" onClick={() => set({ hold_trigger_mask: ALL_KEYS_MASK })}>All</Button>
              <Button size="sm" onClick={() => set({ hold_trigger_mask: ~draft.hold_trigger_mask & ALL_KEYS_MASK })}>Invert</Button>
              <Button size="sm" variant="ghost" onClick={() => set({ hold_trigger_mask: 0n })}>Clear</Button>
            </div>
          </div>
          <Keyboard
            size="sm"
            selected={maskSet}
            onKeyClick={toggleKey}
            ariaLabel="Hold-trigger mask"
            render={(i) => {
              const r = renderActionKey(config.layers[0]?.[i], layerNames, profileNames);
              return { ...r, className: cx(r.className, "mask-key", maskSet.has(i) && "mask-on", userSet.has(i) && "uses-profile") };
            }}
          />
          <div className="legend">
            <span><i className="legend-swatch mask-on" /> Triggers hold</span>
            <span><i className="legend-swatch uses-profile" /> Uses this profile (Base)</span>
          </div>
          <ErrorList errors={errors} />
        </div>
      </div>
    </Card>
  );
}

function CombosPanel() {
  const { config, layerNames, profileNames, setCombo } = useDevice();
  const [id, setId] = useState<number | null>(null);
  const saved = id !== null ? config?.combos[id] : undefined;
  const [draft, setDraft] = useState<ComboDef | undefined>(saved);
  // When starting a brand-new combo, keep the seeded draft instead of syncing to the blank slot.
  const keepDraft = useRef(false);
  useEffect(() => {
    if (keepDraft.current) {
      keepDraft.current = false;
      return;
    }
    setDraft(saved);
  }, [saved]);

  if (!config) return null;
  const configured = config.combos.filter((c) => c.enabled || c.keys.length > 0);
  const free = config.combos.find((c) => !c.enabled && c.keys.length === 0);
  const errors = draft ? validateCombo(draft, limits(config)) : [];
  const dirty = !!draft && !!saved && !jsonEq(draft, saved);
  const keySet = new Set(draft?.keys ?? []);

  const toggleKey = (i: number) => {
    if (!draft) return;
    if (keySet.has(i)) setDraft({ ...draft, keys: draft.keys.filter((k) => k !== i) });
    else if (draft.keys.length < MAX_COMBO_KEYS) setDraft({ ...draft, keys: [...draft.keys, i].sort((a, b) => a - b) });
  };

  const comboSummary = (c: ComboDef) =>
    `${c.keys.map((k) => `#${k}`).join(" + ") || "no keys"} → ${actionLabel(c.action, layerNames, profileNames).tap}`;

  return (
    <Card
      title="Combos"
      subtitle={`Press up to ${MAX_COMBO_KEYS} keys together within the timeout to emit an action. ${configured.length}/${config.info.combo_count} slots used.`}
      actions={
        <Button
          size="sm"
          variant="primary"
          disabled={!free}
          onClick={() => {
            if (!free) return;
            keepDraft.current = true;
            setId(free.id);
            setDraft({ ...blankCombo(free.id), enabled: true, action: { kind: "Key", code: 0x29, mods: 0 } });
          }}
        >
          + New combo
        </Button>
      }
    >
      <div className="split-layout">
        <nav className="profile-list" aria-label="Combos">
          {configured.length === 0 && !draft && <div className="muted small pad">No combos yet. Click “New combo” to create one.</div>}
          {configured.map((c) => (
            <button key={c.id} type="button" className={cx("profile-item", c.id === id && "active", !c.enabled && "unused")} onClick={() => setId(c.id)}>
              <span className="profile-name">
                <span className="chip-num">{c.id}</span>
                {c.enabled ? "Enabled" : "Disabled"}
              </span>
              <span className="profile-meta">{comboSummary(c)}</span>
            </button>
          ))}
          {id !== null && draft && !configured.some((c) => c.id === id) && (
            <div className="profile-item active">
              <span className="profile-name">
                <span className="chip-num">{id}</span>New (unsaved)
              </span>
              <span className="profile-meta">{comboSummary(draft)}</span>
            </div>
          )}
        </nav>

        {draft ? (
          <div className="profile-editor">
            <div className="grid-2">
              <Toggle checked={draft.enabled} onChange={(enabled) => setDraft({ ...draft, enabled })} label="Enabled" />
              <RangeField label="Timeout" value={draft.timeout_ms} onChange={(timeout_ms) => setDraft({ ...draft, timeout_ms })} min={1} max={65535} sliderMax={200} suffix="ms" />
            </div>
            <div className="field">
              <div className="field-head">
                <span className="field-label">Active on layers</span>
                <span className="field-value">
                  <Button size="sm" variant="ghost" onClick={() => setDraft({ ...draft, layer_mask: 0xff })}>All</Button>
                  <Button size="sm" variant="ghost" onClick={() => setDraft({ ...draft, layer_mask: 0 })}>None</Button>
                </span>
              </div>
              <div className="layer-pills">
                {Array.from({ length: 8 }, (_, l) => (
                  <button
                    key={l}
                    type="button"
                    className={cx("chip", draft.layer_mask & (1 << l) && "active")}
                    aria-pressed={!!(draft.layer_mask & (1 << l))}
                    onClick={() => setDraft({ ...draft, layer_mask: draft.layer_mask ^ (1 << l) })}
                  >
                    <span className="chip-num">{l}</span> {layerNames[l] ?? `L${l}`}
                  </button>
                ))}
              </div>
              <div className="field-hint">
                layer_mask = <code>0x{draft.layer_mask.toString(16).padStart(2, "0")}</code> (combo fires when the highest active layer is selected)
              </div>
            </div>
            <div className="field">
              <span className="field-label">
                Trigger keys <span className="muted">({draft.keys.length}/{MAX_COMBO_KEYS})</span>
              </span>
              <Keyboard
                size="sm"
                selected={keySet}
                onKeyClick={toggleKey}
                ariaLabel="Combo trigger keys"
                render={(i) => {
                  const r = renderActionKey(config.layers[0]?.[i], layerNames, profileNames);
                  return { ...r, className: cx(r.className, "mask-key", keySet.has(i) && "mask-on") };
                }}
              />
            </div>
            <div className="field">
              <span className="field-label">Output action</span>
              <ActionEditor action={draft.action} onChange={(action) => setDraft({ ...draft, action })} layerNames={layerNames} profileNames={profileNames} profiles={config.profiles} compact />
            </div>
            <ErrorList errors={errors} />
            <div className="form-actions">
              <Button
                variant="danger"
                size="sm"
                onClick={async () => {
                  if (await setCombo(blankCombo(draft.id))) setId(null);
                }}
              >
                Delete combo
              </Button>
              <span className="spacer" />
              <Button size="sm" variant="ghost" disabled={!dirty} onClick={() => setDraft(saved)}>
                Revert
              </Button>
              <Button size="sm" variant="primary" disabled={errors.length > 0 || (!dirty && configured.some((c) => c.id === draft.id))} onClick={() => void setCombo(draft)}>
                Apply to keyboard
              </Button>
            </div>
          </div>
        ) : (
          <div className="empty-hint">Select a combo to edit it.</div>
        )}
      </div>
    </Card>
  );
}
