import { useEffect, useMemo, useState } from "react";
import { KEY_CATEGORIES, MODIFIER_BITS, keyLabel, keyName, searchKeycodes, type KeyCategory } from "../protocol";
import { hidFromDomCode } from "../lib/domKeys";
import { Button, cx } from "./ui";

export function KeyPicker({ value, onPick }: { value: number; onPick: (code: number) => void }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<KeyCategory | null>("Letters");
  const [listening, setListening] = useState(false);

  const results = useMemo(() => searchKeycodes(query, query ? null : category), [query, category]);

  useEffect(() => {
    if (!listening) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const code = hidFromDomCode(e.code);
      if (code !== undefined) onPick(code);
      setListening(false);
    };
    window.addEventListener("keydown", onKey, { capture: true });
    return () => window.removeEventListener("keydown", onKey, { capture: true });
  }, [listening, onPick]);

  return (
    <div className="picker">
      <div className="picker-bar">
        <input
          className="search"
          placeholder="Search keys — e.g. bspc, play, F11, ;"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search keycodes"
        />
        <Button
          size="sm"
          variant={listening ? "primary" : "secondary"}
          onClick={() => setListening((l) => !l)}
          title="Press a key on your current keyboard to select it"
        >
          {listening ? "Press a key…" : "⌨ Listen"}
        </Button>
      </div>
      {!query && (
        <div className="chips" role="tablist" aria-label="Key categories">
          {KEY_CATEGORIES.map((c) => (
            <button
              key={c}
              type="button"
              role="tab"
              aria-selected={c === category}
              className={cx("chip", c === category && "active")}
              onClick={() => setCategory(c)}
            >
              {c}
            </button>
          ))}
        </div>
      )}
      <div className="picker-grid">
        {results.length === 0 && <div className="muted small">No keys match “{query}”.</div>}
        {results.map((k) => (
          <button
            key={k.code}
            type="button"
            className={cx("pick", k.code === value && "active", k.label.length > 3 && "pick-wide")}
            title={`${k.id} — ${k.name} (0x${k.code.toString(16).toUpperCase().padStart(4, "0")})`}
            onClick={() => onPick(k.code)}
          >
            {k.label}
          </button>
        ))}
      </div>
    </div>
  );
}

export function ModifierPicker({ value, onChange }: { value: number; onChange: (mods: number) => void }) {
  return (
    <div className="mods" role="group" aria-label="Modifiers">
      {MODIFIER_BITS.map((m) => (
        <button
          key={m.bit}
          type="button"
          className={cx("chip mod-chip", value & m.bit && "active")}
          aria-pressed={!!(value & m.bit)}
          title={m.name}
          onClick={() => onChange(value ^ m.bit)}
        >
          {m.short}
          <span className="mod-glyph">{m.glyph}</span>
        </button>
      ))}
    </div>
  );
}

export function KeyChip({ code, mods }: { code: number; mods: number }) {
  return (
    <span className="keychip" title={keyName(code)}>
      {MODIFIER_BITS.filter((m) => mods & m.bit).map((m) => (
        <span key={m.bit} className="keychip-mod">
          {m.short}
        </span>
      ))}
      <span className="keychip-key">{keyLabel(code)}</span>
    </span>
  );
}
