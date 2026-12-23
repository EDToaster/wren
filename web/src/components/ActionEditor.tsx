import { useEffect, useState } from "react";
import {
  ACTION_KIND_LABELS,
  COMPONENT_LABELS,
  MAX_BT_PROFILES,
  actionLabel,
  kc,
  type Action,
  type ActionKind,
  type Component,
  type HoldTapProfile,
} from "../protocol";
import { KeyChip, KeyPicker, ModifierPicker } from "./KeyPicker";
import { useDevice } from "../state/device";
import { cx } from "./ui";

const GROUPS: { label: string; kinds: ActionKind[] }[] = [
  { label: "Keys", kinds: ["Key", "HoldTap", "LayerTap"] },
  { label: "Layers", kinds: ["MomentaryLayer", "ToggleLayer"] },
  { label: "Wireless", kinds: ["BtSelect", "BtDisconnect", "BtClear", "OutputToggle"] },
  { label: "System", kinds: ["BootloaderOn", "SleepNow"] },
  { label: "Pass", kinds: ["Transparent", "NoOp"] },
];

type CodeField = "code" | "hold" | "tap";

/** Builds a sensible action of a new kind, carrying over codes where possible. */
export function convertAction(from: Action, kind: ActionKind): Action {
  const tap =
    from.kind === "Key"
      ? { code: from.code, mods: from.mods }
      : from.kind === "HoldTap" || from.kind === "LayerTap"
        ? { code: from.tap_code, mods: from.tap_mods }
        : { code: kc("A"), mods: 0 };
  const layer = from.kind === "MomentaryLayer" || from.kind === "ToggleLayer" || from.kind === "LayerTap" ? from.layer : 1;
  const profile_id = from.kind === "HoldTap" || from.kind === "LayerTap" ? from.profile_id : 0;
  switch (kind) {
    case "Key":
      return { kind, code: tap.code, mods: tap.mods };
    case "HoldTap":
      return {
        kind,
        profile_id,
        hold_code: from.kind === "HoldTap" ? from.hold_code : kc("LGUI"),
        hold_mods: from.kind === "HoldTap" ? from.hold_mods : 0,
        tap_code: tap.code,
        tap_mods: tap.mods,
      };
    case "LayerTap":
      return { kind, profile_id, layer, tap_code: tap.code, tap_mods: tap.mods };
    case "MomentaryLayer":
    case "ToggleLayer":
      return { kind, layer };
    case "BtSelect":
    case "BtDisconnect":
      return { kind, profile: from.kind === "BtSelect" || from.kind === "BtDisconnect" ? from.profile : 0 };
    case "BootloaderOn":
      return { kind, component: "Left" };
    default:
      return { kind } as Action;
  }
}

/** `value` is `null` for a key saved before bootloader keys had a target. */
function BootloaderTarget({ value, onChange }: { value: Component | null; onChange: (c: Component) => void }) {
  const { readComponents } = useDevice();
  const [hasDongle, setHasDongle] = useState(false);
  useEffect(() => {
    let live = true;
    void readComponents().then((c) => live && setHasDongle(c?.local === "Dongle"));
    return () => {
      live = false;
    };
  }, [readComponents]);
  // A half that is offline right now can still be chosen.
  const options: Component[] = hasDongle || value === "Dongle" ? ["Left", "Right", "Dongle"] : ["Left", "Right"];
  return (
    <div className="action-fields">
      <div className="field-row">
        <span className="field-label">Reboot</span>
        <div className="layer-pills" role="radiogroup" aria-label="Board to reboot">
          {options.map((c) => (
            <button key={c} type="button" role="radio" aria-checked={c === value} className={cx("chip", c === value && "active")} onClick={() => onChange(c)}>
              {COMPONENT_LABELS[c]}
            </button>
          ))}
        </div>
      </div>
      <p className="muted small action-note">
        {value
          ? "Reboots this board into its UF2 bootloader so you can drag-and-drop new firmware. Does nothing if the board isn't connected."
          : "Choose which board to reboot. Until you do, this key reboots the dongle, or the left half without one."}
      </p>
    </div>
  );
}

export function ActionEditor({
  action,
  onChange,
  layerNames,
  profileNames,
  profiles,
  compact = false,
}: {
  action: Action;
  onChange: (a: Action) => void;
  layerNames: string[];
  profileNames: string[];
  profiles: HoldTapProfile[];
  compact?: boolean;
}) {
  const [field, setField] = useState<CodeField>(action.kind === "HoldTap" ? "tap" : "code");
  useEffect(() => {
    if (action.kind === "Key") setField("code");
    else if ((action.kind === "HoldTap" || action.kind === "LayerTap") && field === "code") setField("tap");
    else if (action.kind === "LayerTap" && field === "hold") setField("tap");
  }, [action.kind, field]);

  const label = actionLabel(action, layerNames, profileNames);

  const pickedCode = (() => {
    if (action.kind === "Key") return action.code;
    if (action.kind === "HoldTap") return field === "hold" ? action.hold_code : action.tap_code;
    if (action.kind === "LayerTap") return action.tap_code;
    return -1;
  })();

  const onPick = (code: number) => {
    if (action.kind === "Key") onChange({ ...action, code });
    else if (action.kind === "HoldTap") onChange(field === "hold" ? { ...action, hold_code: code } : { ...action, tap_code: code });
    else if (action.kind === "LayerTap") onChange({ ...action, tap_code: code });
  };

  const layerSelect = (value: number, set: (l: number) => void) => (
    <div className="layer-pills" role="radiogroup" aria-label="Target layer">
      {layerNames.map((n, i) => (
        <button key={i} type="button" role="radio" aria-checked={i === value} className={cx("chip", i === value && "active")} onClick={() => set(i)}>
          <span className="chip-num">{i}</span> {n}
        </button>
      ))}
    </div>
  );

  const profileSelect = (value: number, set: (p: number) => void) => (
    <select className="select" value={value} onChange={(e) => set(Number(e.target.value))} aria-label="Hold-tap profile">
      {profileNames.map((n, i) => {
        const p = profiles[i];
        return (
          <option key={i} value={i}>
            {n}
            {p ? ` — ${p.flavor}, ${p.tapping_term_ms} ms` : ""}
          </option>
        );
      })}
    </select>
  );

  return (
    <div className={cx("action-editor", compact && "compact")}>
      <div className="kind-groups">
        {GROUPS.map((g) => (
          <div key={g.label} className="kind-group">
            <span className="kind-group-label">{g.label}</span>
            <div className="kind-buttons">
              {g.kinds.map((k) => (
                <button
                  key={k}
                  type="button"
                  className={cx("chip", (action.kind === k || (action.kind === "Bootloader" && k === "BootloaderOn")) && "active")}
                  onClick={() => action.kind !== k && onChange(convertAction(action, k))}
                >
                  {ACTION_KIND_LABELS[k]}
                </button>
              ))}
            </div>
          </div>
        ))}
      </div>

      <div className="action-summary">
        <span className={cx("tone-dot", `tone-${label.tone}`)} />
        <code>{label.title}</code>
      </div>

      {action.kind === "Key" && (
        <div className="action-fields">
          <div className="field-row">
            <span className="field-label">Modifiers</span>
            <ModifierPicker value={action.mods} onChange={(mods) => onChange({ ...action, mods })} />
          </div>
        </div>
      )}

      {action.kind === "HoldTap" && (
        <div className="action-fields">
          <div className="field-row">
            <span className="field-label">Profile</span>
            {profileSelect(action.profile_id, (profile_id) => onChange({ ...action, profile_id }))}
          </div>
          <div className="target-row">
            <button type="button" className={cx("target", field === "tap" && "active")} onClick={() => setField("tap")}>
              <span className="target-label">Tap</span>
              <KeyChip code={action.tap_code} mods={action.tap_mods} />
            </button>
            <button type="button" className={cx("target", field === "hold" && "active")} onClick={() => setField("hold")}>
              <span className="target-label">Hold</span>
              <KeyChip code={action.hold_code} mods={action.hold_mods} />
            </button>
          </div>
          <div className="field-row">
            <span className="field-label">{field === "hold" ? "Hold" : "Tap"} modifiers</span>
            <ModifierPicker
              value={field === "hold" ? action.hold_mods : action.tap_mods}
              onChange={(m) => onChange(field === "hold" ? { ...action, hold_mods: m } : { ...action, tap_mods: m })}
            />
          </div>
        </div>
      )}

      {action.kind === "LayerTap" && (
        <div className="action-fields">
          <div className="field-row">
            <span className="field-label">Profile</span>
            {profileSelect(action.profile_id, (profile_id) => onChange({ ...action, profile_id }))}
          </div>
          <div className="field-row">
            <span className="field-label">Hold layer</span>
            {layerSelect(action.layer, (layer) => onChange({ ...action, layer }))}
          </div>
          <div className="field-row">
            <span className="field-label">Tap modifiers</span>
            <ModifierPicker value={action.tap_mods} onChange={(tap_mods) => onChange({ ...action, tap_mods })} />
          </div>
        </div>
      )}

      {(action.kind === "MomentaryLayer" || action.kind === "ToggleLayer") && (
        <div className="action-fields">
          <div className="field-row">
            <span className="field-label">Layer</span>
            {layerSelect(action.layer, (layer) => onChange({ ...action, layer }))}
          </div>
        </div>
      )}

      {(action.kind === "BtSelect" || action.kind === "BtDisconnect") && (
        <div className="action-fields">
          <div className="field-row">
            <span className="field-label">Host profile</span>
            <div className="layer-pills">
              {Array.from({ length: MAX_BT_PROFILES }, (_, i) => (
                <button key={i} type="button" className={cx("chip", action.profile === i && "active")} onClick={() => onChange({ ...action, profile: i })}>
                  BT {i}
                </button>
              ))}
            </div>
          </div>
          {action.kind === "BtDisconnect" && (
            <p className="muted small action-note">
              Drops only this host's live connection; its bond is kept, so it reconnects without re-pairing. Other connected hosts stay up.
            </p>
          )}
        </div>
      )}

      {(action.kind === "Bootloader" || action.kind === "BootloaderOn") && (
        <BootloaderTarget value={action.kind === "BootloaderOn" ? action.component : null} onChange={(component) => onChange({ kind: "BootloaderOn", component })} />
      )}

      {(action.kind === "SleepNow" || action.kind === "BtClear" || action.kind === "OutputToggle") && (
        <p className="muted small action-note">
          {action.kind === "SleepNow" && "Both halves coordinate and enter System OFF immediately; any key press wakes them."}
          {action.kind === "BtClear" && "Clears the bond for the currently selected BLE host profile."}
          {action.kind === "OutputToggle" && "Toggles host output preference between USB and BLE."}
        </p>
      )}

      {pickedCode >= 0 && <KeyPicker value={pickedCode} onPick={onPick} />}
    </div>
  );
}
