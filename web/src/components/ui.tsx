import { useEffect, useState, type ButtonHTMLAttributes, type ReactNode } from "react";

export function cx(...parts: (string | number | false | null | undefined)[]): string {
  return parts.filter((p) => typeof p === "string" && p).join(" ");
}

type Variant = "primary" | "secondary" | "ghost" | "danger";

export function Button({
  variant = "secondary",
  size = "md",
  className,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: "sm" | "md" }) {
  return <button type="button" className={cx("btn", `btn-${variant}`, size === "sm" && "btn-sm", className)} {...rest} />;
}

export function Segmented<T extends string | number>({
  value,
  options,
  onChange,
  size = "md",
  ariaLabel,
}: {
  value: T;
  options: readonly { value: T; label: ReactNode; title?: string; disabled?: boolean }[];
  onChange: (v: T) => void;
  size?: "sm" | "md";
  ariaLabel?: string;
}) {
  return (
    <div className={cx("segmented", size === "sm" && "segmented-sm")} role="radiogroup" aria-label={ariaLabel}>
      {options.map((o) => (
        <button
          key={String(o.value)}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          className={cx("segment", o.value === value && "active")}
          onClick={() => onChange(o.value)}
          title={o.title}
          disabled={o.disabled}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function Toggle({ checked, onChange, label, hint }: { checked: boolean; onChange: (v: boolean) => void; label: ReactNode; hint?: ReactNode }) {
  return (
    <label className="toggle-row">
      <span className="toggle-text">
        <span className="field-label">{label}</span>
        {hint && <span className="field-hint">{hint}</span>}
      </span>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        className={cx("switch", checked && "on")}
        onClick={() => onChange(!checked)}
      >
        <span className="knob" />
      </button>
    </label>
  );
}

/**
 * Integer input that keeps a local text buffer so users can type freely; the
 * value is clamped and committed on blur / Enter.
 */
export function NumberInput({
  value,
  onChange,
  min,
  max,
  step = 1,
  suffix,
  width,
  ariaLabel,
}: {
  value: number;
  onChange: (v: number) => void;
  min: number;
  max: number;
  step?: number;
  suffix?: string;
  width?: number;
  ariaLabel?: string;
}) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const n = Number(text);
    if (!Number.isFinite(n)) return setText(String(value));
    const decimals = (String(step).split(".")[1] ?? "").length;
    const clamped = Number(Math.min(max, Math.max(min, Math.round(n / step) * step)).toFixed(decimals));
    setText(String(clamped));
    if (clamped !== value) onChange(clamped);
  };
  return (
    <span className="num-input" style={width ? { width } : undefined}>
      <input
        inputMode="numeric"
        aria-label={ariaLabel}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") (e.target as HTMLInputElement).blur();
          if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            const decimals = (String(step).split(".")[1] ?? "").length;
            const n = Number(Math.min(max, Math.max(min, value + (e.key === "ArrowUp" ? step : -step))).toFixed(decimals));
            onChange(n);
          }
        }}
      />
      {suffix && <span className="num-suffix">{suffix}</span>}
    </span>
  );
}

/** Slider + numeric input pair. */
export function RangeField({
  label,
  hint,
  value,
  onChange,
  min,
  max,
  step = 1,
  sliderMax,
  suffix,
  extra,
}: {
  label: ReactNode;
  hint?: ReactNode;
  value: number;
  onChange: (v: number) => void;
  min: number;
  max: number;
  step?: number;
  /** Optional narrower slider range while the input accepts up to `max`. */
  sliderMax?: number;
  suffix?: string;
  extra?: ReactNode;
}) {
  const sMax = sliderMax ?? max;
  return (
    <div className="field">
      <div className="field-head">
        <span className="field-label">{label}</span>
        <span className="field-value">
          {extra}
          <NumberInput value={value} onChange={onChange} min={min} max={max} step={step} suffix={suffix} ariaLabel={typeof label === "string" ? label : undefined} />
        </span>
      </div>
      <input
        type="range"
        min={min}
        max={sMax}
        step={step}
        value={Math.min(value, sMax)}
        onChange={(e) => onChange(Number(e.target.value))}
        aria-label={typeof label === "string" ? `${label} slider` : undefined}
      />
      {hint && <div className="field-hint">{hint}</div>}
    </div>
  );
}

export function Card({ title, actions, children, className, subtitle }: { title?: ReactNode; subtitle?: ReactNode; actions?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={cx("card", className)}>
      {(title || actions) && (
        <header className="card-head">
          <div>
            {title && <h2 className="card-title">{title}</h2>}
            {subtitle && <p className="card-subtitle">{subtitle}</p>}
          </div>
          {actions && <div className="card-actions">{actions}</div>}
        </header>
      )}
      {children}
    </section>
  );
}

export function Badge({ tone = "neutral", children, title, dot }: { tone?: "neutral" | "good" | "warn" | "bad" | "accent" | "info"; children: ReactNode; title?: string; dot?: boolean }) {
  return (
    <span className={cx("badge", `badge-${tone}`)} title={title}>
      {dot && <span className="badge-dot" />}
      {children}
    </span>
  );
}

export function ErrorList({ errors }: { errors: string[] }) {
  if (!errors.length) return null;
  return (
    <ul className="error-list" role="alert">
      {errors.map((e) => (
        <li key={e}>{e}</li>
      ))}
    </ul>
  );
}
