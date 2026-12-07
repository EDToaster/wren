import { useEffect, useState } from "react";
import { actionLabel, actionsEqual, defaultCorneLayers, type Action } from "../protocol";
import { describePosition } from "../layout/corne";
import { useDevice } from "../state/device";
import { ActionEditor } from "./ActionEditor";
import { Keyboard } from "./Keyboard";
import { renderActionKey } from "./Keycap";
import { Button, Card, cx } from "./ui";

const FACTORY = defaultCorneLayers();

export function KeymapTab() {
  const { config, layerNames, profileNames, setKey, status } = useDevice();
  const [layer, setLayer] = useState(0);
  const [selected, setSelected] = useState<number | null>(16);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
      if (e.key === "Escape") setSelected(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  if (!config) return null;
  const keys = config.layers[layer] ?? [];
  const keyCount = config.info.key_count;
  const action = selected !== null ? keys[selected] : undefined;
  const activeMask = status?.active_layer_mask ?? 0;

  const apply = (a: Action) => {
    if (selected === null) return;
    void setKey(layer, selected, a);
  };

  const used = (l: number) => config.layers[l]?.some((a) => a.kind !== "Transparent") ?? false;
  const changedFromFactory = (l: number, i: number) => {
    const f = FACTORY[l]?.[i];
    const cur = config.layers[l]?.[i];
    return !!f && !!cur && !actionsEqual(f, cur);
  };

  return (
    <div className="tab-body">
      <Card
        title="Keymap"
        subtitle="Click a key to edit it. Changes apply live to RAM — Save to Flash to keep them across power cycles."
        actions={
          <div className="layer-tabs" role="tablist" aria-label="Layers">
            {layerNames.map((name, i) => (
              <button
                key={i}
                role="tab"
                type="button"
                aria-selected={i === layer}
                className={cx("layer-tab", i === layer && "active", !used(i) && "unused")}
                onClick={() => setLayer(i)}
                title={`Layer ${i}${activeMask & (1 << i) ? " · currently active on device" : ""}`}
              >
                <span className="layer-idx">{i}</span>
                {name}
                {activeMask & (1 << i) ? <span className="live-dot" aria-label="active" /> : null}
              </button>
            ))}
          </div>
        }
      >
        <Keyboard
          selected={selected}
          onKeyClick={(i) => setSelected((s) => (s === i ? null : i))}
          render={(i) =>
            i < keyCount
              ? renderActionKey(keys[i], layerNames, profileNames, changedFromFactory(layer, i) ? "modified" : undefined)
              : { content: null, className: "disabled" }
          }
          ariaLabel={`Layer ${layerNames[layer]} keymap`}
        />
        <div className="legend">
          <span><i className="tone-dot tone-key" /> Key</span>
          <span><i className="tone-dot tone-mod" /> Modifier</span>
          <span><i className="tone-dot tone-holdtap" /> Hold-tap</span>
          <span><i className="tone-dot tone-layer" /> Layer</span>
          <span><i className="tone-dot tone-bt" /> Bluetooth</span>
          <span><i className="tone-dot tone-system" /> System</span>
          <span><i className="tone-dot tone-trans" /> Transparent</span>
          <span><i className="mod-marker" /> Changed from factory</span>
        </div>
      </Card>

      {selected !== null && action ? (
        <Card
          title={
            <>
              Key #{selected} <span className="muted">· {describePosition(selected)} · {layerNames[layer]}</span>
            </>
          }
          subtitle={actionLabel(action, layerNames, profileNames).title}
          actions={
            <>
              {FACTORY[layer]?.[selected] && !actionsEqual(FACTORY[layer]![selected]!, action) && (
                <Button size="sm" variant="ghost" onClick={() => apply(FACTORY[layer]![selected]!)}>
                  Revert to factory
                </Button>
              )}
              {layer > 0 && action.kind !== "Transparent" && (
                <Button size="sm" variant="ghost" onClick={() => apply({ kind: "Transparent" })}>
                  Make transparent
                </Button>
              )}
              <Button size="sm" variant="ghost" onClick={() => setSelected(null)} aria-label="Close editor">
                ✕
              </Button>
            </>
          }
        >
          <ActionEditor action={action} onChange={apply} layerNames={layerNames} profileNames={profileNames} profiles={config.profiles} />
        </Card>
      ) : (
        <div className="empty-hint">Select a key above to change what it does on the {layerNames[layer]} layer.</div>
      )}
    </div>
  );
}
