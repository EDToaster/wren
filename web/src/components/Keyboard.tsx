import type { CSSProperties, ReactNode } from "react";
import { CORNE_HEIGHT_U, CORNE_KEYS, CORNE_WIDTH_U, describePosition } from "../layout/corne";
import { cx } from "./ui";

export interface KeyRender {
  content: ReactNode;
  className?: string;
  title?: string;
}

/** Interactive Corne physical layout. Rendering of each keycap is delegated. */
export function Keyboard({
  render,
  onKeyClick,
  selected,
  size = "lg",
  ariaLabel = "Corne keyboard",
}: {
  render: (index: number) => KeyRender;
  onKeyClick?: (index: number, e: React.MouseEvent) => void;
  selected?: ReadonlySet<number> | number | null;
  size?: "lg" | "sm";
  ariaLabel?: string;
}) {
  const isSelected = (i: number) => (typeof selected === "number" ? selected === i : selected?.has(i) ?? false);
  return (
    <div className={cx("kb-wrap", `kb-${size}`)}>
      <div
        className="kb"
        role="group"
        aria-label={ariaLabel}
        style={{ "--kb-w": CORNE_WIDTH_U, "--kb-h": CORNE_HEIGHT_U } as CSSProperties}
      >
        {CORNE_KEYS.map((k) => {
          const r = render(k.index);
          return (
            <button
              key={k.index}
              type="button"
              className={cx("key", r.className, isSelected(k.index) && "selected", k.thumb && "thumb")}
              style={
                {
                  "--x": k.x,
                  "--y": k.y,
                  "--w": k.w,
                  "--h": k.h,
                  "--rot": `${k.rot}deg`,
                } as CSSProperties
              }
              title={`#${k.index} · ${describePosition(k.index)}${r.title ? `\n${r.title}` : ""}`}
              aria-pressed={isSelected(k.index)}
              onClick={(e) => onKeyClick?.(k.index, e)}
            >
              {r.content}
            </button>
          );
        })}
      </div>
    </div>
  );
}
