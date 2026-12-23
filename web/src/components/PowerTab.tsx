import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  DEFAULT_POWER_POLICY,
  NRF52840_TX_POWER_DBM,
  SPLIT_BASE_INTERVAL_MS,
  validatePowerPolicy,
  type PowerPolicy,
  type PowerState,
} from "../protocol";
import {
  DEFAULT_DAILY_PROFILE,
  DEFAULT_MODEL_INPUTS,
  NICE_NANO_V2_QUIESCENT_UA,
  applyDiagnostics,
  estimateBattery,
  estimateStates,
  formatCurrent,
  formatDays,
  formatDuration,
  isSpecifiedTxPower,
  txCurrentMa,
  type DayHours,
  type HalfBattery,
  type HalfCurrent,
  type HostLinkModel,
  type ModelPhy,
  type ParameterSource,
  type PowerModelInputs,
} from "../lib/powerModel";
import { useDevice } from "../state/device";
import { LinkDiagnosticsCard } from "./LinkDiagnostics";
import { Badge, Button, Card, ErrorList, NumberInput, RangeField, Segmented, Toggle, cx } from "./ui";

const STATE_LABEL: Record<PowerState, string> = {
  Active: "Active",
  ShortIdle: "Short idle",
  DeepIdle: "Deep idle",
  CoordinatedSleep: "Sleep",
};

const eq = (a: PowerPolicy, b: PowerPolicy) => JSON.stringify(a) === JSON.stringify(b);

const PHY_SHORT: Record<ModelPhy, string> = { Le1M: "1M", Le2M: "2M", LeCoded: "Coded" };
const phys = (tx: ModelPhy, rx: ModelPhy) => (tx === rx ? `${PHY_SHORT[tx]} PHY` : `${PHY_SHORT[tx]} / ${PHY_SHORT[rx]} PHY`);
const ms = (v: number) => `${+v.toFixed(2)} ms`;
const hostSummary = (h: HostLinkModel) => `${ms(h.intervalMs)} · latency ${h.latency} · ${phys(h.txPhy, h.rxPhy)}`;
const txHint = (dbm: number) => `≈${txCurrentMa(dbm)} mA TX${isSpecifiedTxPower(dbm) ? "" : " (interpolated)"}`;

export function PowerTab() {
  const { config, setPower, status, diagnostics } = useDevice();
  const saved = config?.power;
  const [draft, setDraft] = useState<PowerPolicy | undefined>(saved);
  useEffect(() => setDraft(saved), [saved]);
  const [capacity, setCapacity] = useState(110);
  const [typingHours, setTypingHours] = useState(DEFAULT_DAILY_PROFILE.typingHours);
  const [idleHours, setIdleHours] = useState(DEFAULT_DAILY_PROFILE.idleHours);
  const [pauseSeconds, setPauseSeconds] = useState(DEFAULT_DAILY_PROFILE.pauseSeconds);
  const [hostBle, setHostBle] = useState(true);
  // Assumptions used wherever the keyboard has not reported the real value.
  const [hostInterval, setHostInterval] = useState(DEFAULT_MODEL_INPUTS.host.intervalMs);
  const [hostLatency, setHostLatency] = useState(DEFAULT_MODEL_INPUTS.host.latency);
  const [splitLatency, setSplitLatency] = useState(DEFAULT_MODEL_INPUTS.split.peripheralLatency);
  const [boardUa, setBoardUa] = useState(NICE_NANO_V2_QUIESCENT_UA);
  /** `null` follows the firmware's `has_rc_clock`; a boolean is a what-if. */
  const [rcOverride, setRcOverride] = useState<boolean | null>(null);
  const [preferNegotiated, setPreferNegotiated] = useState(true);

  const firmwareRc = config?.info.has_rc_clock ?? false;
  const rcClock = rcOverride ?? firmwareRc;
  const snapshot = diagnostics.snapshot;
  const { inputs: model, source } = useMemo(() => {
    const assumed: PowerModelInputs = {
      ...DEFAULT_MODEL_INPUTS,
      rcClock,
      hostOverBle: hostBle,
      host: { ...DEFAULT_MODEL_INPUTS.host, intervalMs: hostInterval, latency: hostLatency },
      split: { ...DEFAULT_MODEL_INPUTS.split, peripheralLatency: splitLatency },
      boardQuiescentUa: boardUa,
    };
    return applyDiagnostics(assumed, preferNegotiated ? snapshot : null);
  }, [rcClock, hostBle, hostInterval, hostLatency, splitLatency, boardUa, preferNegotiated, snapshot]);

  const day = useMemo(() => ({ typingHours, idleHours, pauseSeconds }), [typingHours, idleHours, pauseSeconds]);
  const states = useMemo(() => (draft ? estimateStates(draft, model) : []), [draft, model]);
  const battery = useMemo(() => (draft ? estimateBattery(draft, capacity, day, model) : null), [draft, capacity, day, model]);
  const savedBattery = useMemo(() => (saved ? estimateBattery(saved, capacity, day, model) : null), [saved, capacity, day, model]);

  if (!draft || !saved) return null;
  const set = (patch: Partial<PowerPolicy>) => setDraft({ ...draft, ...patch });
  const dirty = !eq(draft, saved);
  const errors = validatePowerPolicy(draft);
  const isDefault = eq(draft, DEFAULT_POWER_POLICY as PowerPolicy);
  const sec = (ms: number) => Math.round(ms / 100) / 10;

  const txOptions = NRF52840_TX_POWER_DBM.map((d) => ({ value: d, label: `${d > 0 ? "+" : ""}${d}` }));

  return (
    <div className="tab-body">
      <Card
        title="Power policy"
        subtitle="Tiered idle states drive BLE connection subrating on the split link, TX power and sleep. Values apply live; Save to Flash to persist."
        actions={
          <>
            <Button size="sm" variant="ghost" disabled={isDefault} onClick={() => setDraft({ ...DEFAULT_POWER_POLICY })}>
              Load defaults
            </Button>
            <Button size="sm" variant="ghost" disabled={!dirty} onClick={() => setDraft(saved)}>
              Revert
            </Button>
            <Button size="sm" variant="primary" disabled={!dirty || errors.length > 0} onClick={() => void setPower(draft)}>
              Apply to keyboard
            </Button>
          </>
        }
      >
        <Timeline policy={draft} live={status?.power_state} />
        <ErrorList errors={errors} />

        <div className="power-grid">
          <section className="subcard">
            <h3>Idle tiers</h3>
            <RangeField
              label="Short idle after"
              value={sec(draft.short_idle_ms)}
              onChange={(v) => set({ short_idle_ms: Math.round(v * 1000) })}
              min={0.1}
              max={600}
              step={0.1}
              sliderMax={60}
              suffix="s"
              hint={`${draft.short_idle_ms.toLocaleString()} ms without a key event → ShortIdle.`}
            />
            <RangeField
              label="Deep idle after"
              value={sec(draft.deep_idle_ms)}
              onChange={(v) => set({ deep_idle_ms: Math.round(v * 1000) })}
              min={1}
              max={3600}
              step={1}
              sliderMax={600}
              suffix="s"
              hint={`${draft.deep_idle_ms.toLocaleString()} ms → DeepIdle.`}
            />
            <Toggle
              checked={draft.sleep_timeout_ms !== 0}
              onChange={(on) => set({ sleep_timeout_ms: on ? DEFAULT_POWER_POLICY.sleep_timeout_ms : 0 })}
              label="Coordinated deep sleep"
              hint="Both halves enter System OFF; any key wakes them."
            />
            {draft.sleep_timeout_ms !== 0 && (
              <RangeField
                label="Sleep after"
                value={Math.round(draft.sleep_timeout_ms / 60_000)}
                onChange={(v) => set({ sleep_timeout_ms: v * 60_000 })}
                min={1}
                max={1440}
                sliderMax={240}
                suffix="min"
                hint={`${draft.sleep_timeout_ms.toLocaleString()} ms (${formatDuration(draft.sleep_timeout_ms)}).`}
              />
            )}
          </section>

          <section className="subcard">
            <h3>Split link subrating</h3>
            <RangeField
              label="Short idle subrate"
              value={draft.short_idle_subrate}
              onChange={(v) => set({ short_idle_subrate: v })}
              min={1}
              max={500}
              sliderMax={64}
              suffix="×"
              extra={<span className="eff">{(SPLIT_BASE_INTERVAL_MS * draft.short_idle_subrate).toFixed(1)} ms</span>}
              hint={`Effective split interval = ${SPLIT_BASE_INTERVAL_MS} ms × ${draft.short_idle_subrate}. Worst-case added latency on first key: ${(SPLIT_BASE_INTERVAL_MS * draft.short_idle_subrate).toFixed(1)} ms.`}
            />
            <RangeField
              label="Deep idle subrate"
              value={draft.deep_idle_subrate}
              onChange={(v) => set({ deep_idle_subrate: v })}
              min={1}
              max={500}
              sliderMax={128}
              suffix="×"
              extra={<span className="eff">{(SPLIT_BASE_INTERVAL_MS * draft.deep_idle_subrate).toFixed(1)} ms</span>}
              hint={`Effective split interval = ${SPLIT_BASE_INTERVAL_MS} ms × ${draft.deep_idle_subrate}.`}
            />
          </section>

          <section className="subcard">
            <h3>Radio TX power</h3>
            <div className="field">
              <div className="field-head">
                <span className="field-label">Split link (half ↔ half)</span>
                <span className="field-value eff">{txHint(draft.split_tx_power_dbm)}</span>
              </div>
              <Segmented size="sm" value={draft.split_tx_power_dbm} onChange={(v) => set({ split_tx_power_dbm: v })} options={txOptions} ariaLabel="Split TX power (dBm)" />
              <div className="field-hint">dBm. Halves sit ~30 cm apart; −4 dBm is plenty.</div>
            </div>
            <div className="field">
              <div className="field-head">
                <span className="field-label">Host link</span>
                <span className="field-value eff">{txHint(draft.host_tx_power_dbm)}</span>
              </div>
              <Segmented size="sm" value={draft.host_tx_power_dbm} onChange={(v) => set({ host_tx_power_dbm: v })} options={txOptions} ariaLabel="Host TX power (dBm)" />
              <div className="field-hint">dBm. 0 dBm covers a desk; raise for distant hosts.</div>
            </div>
          </section>

          <section className="subcard">
            <h3>Sensing</h3>
            <RangeField
              label="Battery report interval"
              value={draft.battery_report_interval_s}
              onChange={(v) => set({ battery_report_interval_s: v })}
              min={10}
              max={65535}
              sliderMax={1800}
              step={10}
              suffix="s"
              hint={`Battery voltage measured every ${formatDuration(draft.battery_report_interval_s * 1000)}.`}
            />
            <div className="grid-2">
              <RangeField label="Debounce press" value={draft.debounce_press_ms} onChange={(v) => set({ debounce_press_ms: v })} min={0} max={50} suffix="ms" hint="Eager: report on first edge." />
              <RangeField label="Debounce release" value={draft.debounce_release_ms} onChange={(v) => set({ debounce_release_ms: v })} min={0} max={100} suffix="ms" hint="Deferred: wait for bounce to settle." />
            </div>
          </section>
        </div>
      </Card>

      <Card
        title="Estimated power profile"
        subtitle="Calibrated nRF52840 model: Nordic radio currents at 3 V with DC/DC, per-event overhead and regulator draw from ZMK's power profiler. The firmware cannot measure current, so every microamp below is a projection."
        actions={
          <>
            <Badge tone="accent" title="Currents and battery life are computed, not measured">
              Modeled estimate
            </Badge>
            <Segmented
              size="sm"
              value={snapshot && preferNegotiated ? "negotiated" : "modeled"}
              onChange={(v) => setPreferNegotiated(v === "negotiated")}
              ariaLabel="Link parameters used by the estimate"
              options={[
                { value: "negotiated", label: "Negotiated links", disabled: !snapshot, title: snapshot ? "Use the link parameters in the diagnostics snapshot" : "Needs a diagnostics snapshot from the keyboard" },
                { value: "modeled", label: "Assumed links", title: "Ignore the snapshot and use the assumptions below" },
              ]}
            />
          </>
        }
      >
        <div className="basis-grid">
          <Basis
            title="Host link"
            source={!hostBle ? "off" : source.host}
            summary={
              !hostBle
                ? "On USB: no BLE host link"
                : `${hostSummary(model.host)}${model.backgroundHosts.length ? ` · +${model.backgroundHosts.length} idle host${model.backgroundHosts.length === 1 ? "" : "s"}` : ""}`
            }
            hint={
              !hostBle
                ? "The left half is bus-powered, so only the split link is charged to it."
                : source.host === "negotiated"
                  ? model.host.latency === 0
                    ? "This host refused peripheral latency: the left half attends every event, even idle."
                    : `Idle, the left half attends 1 event in ${model.host.latency + 1}.`
                  : "What a cooperative host grants. Capture a snapshot to use the real values."
            }
          >
            {hostBle && source.host === "modeled" && (
              <div className="basis-inputs">
                <NumberInput value={hostInterval} onChange={setHostInterval} min={7.5} max={4000} step={1.25} suffix="ms" width={104} ariaLabel="Assumed host connection interval" />
                <Segmented
                  size="sm"
                  value={hostLatency}
                  onChange={setHostLatency}
                  ariaLabel="Assumed host peripheral latency"
                  options={[
                    { value: 30, label: "Latency 30", title: "Host grants the requested peripheral latency" },
                    { value: 0, label: "Latency 0", title: "Host refuses peripheral latency" },
                  ]}
                />
              </div>
            )}
            <Toggle checked={hostBle} onChange={setHostBle} label="Host over BLE" hint="Off = the left half runs from USB." />
          </Basis>

          <Basis
            title="Split link"
            source={source.split}
            summary={`${ms(model.split.intervalMs)} · peripheral latency ${model.split.peripheralLatency} · ${phys(model.split.centralTxPhy, model.split.centralRxPhy)}`}
            hint={
              model.split.peripheralLatency > 0
                ? `Idle, the right half attends 1 subrated event in ${model.split.peripheralLatency + 1}. The left half must attend all of them.`
                : "No peripheral latency: the right half attends every subrated event."
            }
          >
            {source.split === "modeled" && (
              <div className="basis-inputs">
                <NumberInput value={splitLatency} onChange={setSplitLatency} min={0} max={30} suffix="skipped" width={120} ariaLabel="Assumed split peripheral latency" />
              </div>
            )}
          </Basis>

          <Basis
            title="Low-frequency clock"
            source={rcOverride === null || rcOverride === firmwareRc ? "firmware" : "override"}
            summary={rcClock ? "Internal RC (rc-clock build)" : "32.768 kHz crystal"}
            hint={
              rcClock
                ? "±500 ppm: wider receive windows on every event, plus periodic calibration."
                : "±20 ppm: the narrowest receive windows."
            }
          >
            <div className="basis-inputs">
              <Segmented
                size="sm"
                value={rcClock ? "rc" : "xtal"}
                onChange={(v) => setRcOverride(v === "rc")}
                ariaLabel="Low-frequency clock source"
                options={[
                  { value: "xtal", label: "Crystal" },
                  { value: "rc", label: "RC" },
                ]}
              />
              <span className="field-hint">Firmware reports {firmwareRc ? "RC" : "crystal"}.</span>
            </div>
          </Basis>

          <Basis
            title="Board overhead"
            source="modeled"
            summary={`${boardUa} µA regulator and leakage`}
            hint="nice!nano v2: 15 µA LDO plus about 3 µA, drawn even in System OFF. Set 0 to see the SoC alone."
          >
            <div className="basis-inputs">
              <NumberInput value={boardUa} onChange={setBoardUa} min={0} max={500} suffix="µA" width={104} ariaLabel="Board quiescent current" />
            </div>
          </Basis>
        </div>

        <div className="estimate-layout">
          <div className="estimate-table">
            <table className="table">
              <thead>
                <tr>
                  <th>State</th>
                  <th>Split events</th>
                  <th className="col-host">Host events</th>
                  <th>Peripheral</th>
                  <th>Central</th>
                </tr>
              </thead>
              <tbody>
                {states.map((s) => (
                  <tr key={s.state} className={cx(status?.power_state === s.state && "live-row")}>
                    <td>
                      <span className={cx("state-dot", `state-${s.state}`)} /> {STATE_LABEL[s.state]}
                    </td>
                    <td>
                      {s.splitIntervalMs === null || s.peripheralIntervalMs === null ? (
                        "disconnected"
                      ) : (
                        <Stacked main={ms(s.splitIntervalMs)} sub={s.peripheralIntervalMs === s.splitIntervalMs ? "both halves" : `right ${ms(s.peripheralIntervalMs)}`} />
                      )}
                    </td>
                    <td className="col-host">{s.hostIntervalMs === null ? "—" : ms(s.hostIntervalMs)}</td>
                    <td>
                      <Current c={s.peripheral} />
                    </td>
                    <td>
                      <Current c={s.central} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            <p className="field-hint">
              Event columns are the spacing each radio actually wakes at. Currents are at the battery, with the SoC alone underneath. Active is the draw while typing.
            </p>
          </div>
          <div className="estimate-side">
            <div className="estimate-inputs">
              <label>
                Battery <NumberInput value={capacity} onChange={setCapacity} min={20} max={5000} suffix="mAh" width={110} ariaLabel="Battery capacity" />
              </label>
              <label>
                Typing / day <NumberInput value={typingHours} onChange={(v) => { setTypingHours(v); setIdleHours((h) => Math.min(h, 24 - v)); }} min={0} max={24} suffix="h" width={80} ariaLabel="Typing hours per day" />
              </label>
              <label>
                Idle at desk / day <NumberInput value={idleHours} onChange={(v) => setIdleHours(Math.min(v, 24 - typingHours))} min={0} max={24} suffix="h" width={80} ariaLabel="Idle hours per day" />
              </label>
              <label>
                Typical pause <NumberInput value={pauseSeconds} onChange={setPauseSeconds} min={1} max={3600} suffix="s" width={110} ariaLabel="Typical pause between typing bursts" />
              </label>
            </div>
            {battery && (
              <>
                <div className="estimate-result">
                  <Estimate label="Peripheral (right)" now={battery.peripheral} before={savedBattery?.peripheral} />
                  <Estimate label="Central (left)" now={battery.central} before={savedBattery?.central} usb={!hostBle} />
                </div>
                <DayBar hours={battery.hours} />
              </>
            )}
          </div>
        </div>
      </Card>

      <LinkDiagnosticsCard policy={draft} model={model} />
    </div>
  );
}

type BasisSource = ParameterSource | "firmware" | "override" | "off";

const SOURCE_BADGE: Record<BasisSource, { tone: "good" | "accent" | "info" | "neutral"; label: string; dot?: boolean; title: string }> = {
  negotiated: { tone: "good", label: "Negotiated", dot: true, title: "Reported by the keyboard in the diagnostics snapshot" },
  modeled: { tone: "accent", label: "Modeled", title: "An assumption, not a reading from the keyboard" },
  firmware: { tone: "info", label: "Firmware", dot: true, title: "Reported by the keyboard in its device info" },
  override: { tone: "accent", label: "What-if", title: "Differs from what the firmware reports" },
  off: { tone: "neutral", label: "Not used", title: "Not part of this estimate" },
};

function Basis({ title, source, summary, hint, children }: { title: string; source: BasisSource; summary: string; hint: string; children?: ReactNode }) {
  const badge = SOURCE_BADGE[source];
  return (
    <section className="basis">
      <div className="basis-head">
        <h3>{title}</h3>
        <Badge tone={badge.tone} dot={badge.dot} title={badge.title}>
          {badge.label}
        </Badge>
      </div>
      <div className="basis-value">{summary}</div>
      <div className="field-hint">{hint}</div>
      {children}
    </section>
  );
}

function Stacked({ main, sub }: { main: string; sub: string }) {
  return (
    <span className="stacked">
      <span>{main}</span>
      <span className="stacked-sub">{sub}</span>
    </span>
  );
}

function Current({ c }: { c: HalfCurrent }) {
  return <Stacked main={formatCurrent(c.boardUa)} sub={`SoC ${formatCurrent(c.socUa)}`} />;
}

const DAY_PARTS: { key: keyof DayHours; label: string; state: string }[] = [
  { key: "typing", label: "Typing", state: "Active" },
  { key: "activeTail", label: "Active, not typing", state: "ActiveTail" },
  { key: "shortIdle", label: "Short idle", state: "ShortIdle" },
  { key: "deepIdle", label: "Deep idle", state: "DeepIdle" },
  { key: "sleep", label: "Sleep", state: "CoordinatedSleep" },
];

const hoursLabel = (h: number) => (h >= 1 ? `${+h.toFixed(1)} h` : `${Math.round(h * 60)} min`);

/** How the modeled day divides across tiers under the draft policy. */
function DayBar({ hours }: { hours: DayHours }) {
  const parts = DAY_PARTS.filter((p) => hours[p.key] > 0);
  return (
    <div className="daybar">
      <div className="residency-bar" role="img" aria-label="Modeled share of the day in each power tier">
        {parts.map((p) => (
          <span key={p.key} className={cx("residency-seg", `state-${p.state}`)} style={{ flexGrow: hours[p.key] }} title={`${p.label}: ${hoursLabel(hours[p.key])}`} />
        ))}
      </div>
      <div className="field-hint">Modeled day: {parts.map((p) => `${hoursLabel(hours[p.key])} ${p.label.toLowerCase()}`).join(" · ")}.</div>
    </div>
  );
}

function Estimate({ label, now, before, usb }: { label: string; now: HalfBattery; before?: HalfBattery; usb?: boolean }) {
  const delta = before !== undefined && Math.abs(now.boardDays - before.boardDays) > 0.05 ? now.boardDays - before.boardDays : 0;
  return (
    <div className="estimate">
      <span className="estimate-label">{label}</span>
      <span className="estimate-days">{formatDays(now.boardDays)}</span>
      <span className="estimate-sub">
        avg {formatCurrent(now.boardUa)} at the battery
        {delta !== 0 && (
          <Badge tone={delta > 0 ? "good" : "warn"}>
            {delta > 0 ? "+" : ""}
            {delta.toFixed(1)} d vs applied
          </Badge>
        )}
      </span>
      <span className="estimate-soc">
        SoC only: {formatCurrent(now.socUa)} → {formatDays(now.socDays)}
      </span>
      {usb && <span className="estimate-soc">If it ran from its cell instead of USB.</span>}
    </div>
  );
}

/** Log-scale timeline of the idle tiers with the live state highlighted. */
function Timeline({ policy, live }: { policy: PowerPolicy; live?: PowerState }) {
  const end = policy.sleep_timeout_ms || policy.deep_idle_ms * 4;
  const max = Math.log10(end * 6);
  const min = Math.log10(500);
  const pos = (ms: number) => `${Math.max(0, Math.min(100, ((Math.log10(Math.max(ms, 500)) - min) / (max - min)) * 100))}%`;
  const segs: { state: PowerState; from: number; to: number | null; sub: string }[] = [
    { state: "Active", from: 0, to: policy.short_idle_ms, sub: `${SPLIT_BASE_INTERVAL_MS} ms` },
    { state: "ShortIdle", from: policy.short_idle_ms, to: policy.deep_idle_ms, sub: `${(SPLIT_BASE_INTERVAL_MS * policy.short_idle_subrate).toFixed(1)} ms` },
    { state: "DeepIdle", from: policy.deep_idle_ms, to: policy.sleep_timeout_ms || null, sub: `${(SPLIT_BASE_INTERVAL_MS * policy.deep_idle_subrate).toFixed(1)} ms` },
  ];
  if (policy.sleep_timeout_ms) segs.push({ state: "CoordinatedSleep", from: policy.sleep_timeout_ms, to: null, sub: "System OFF" });
  return (
    <div className="timeline" aria-label="Idle tier timeline">
      <div className="timeline-bar">
        {segs.map((s) => (
          <div
            key={s.state}
            className={cx("timeline-seg", `state-${s.state}`, live === s.state && "live")}
            style={{ left: s.from === 0 ? "0%" : pos(s.from), right: s.to === null ? "0%" : `calc(100% - ${pos(s.to)})` }}
            title={`${STATE_LABEL[s.state]} · split ${s.sub}`}
          >
            <span className="timeline-name">{STATE_LABEL[s.state]}</span>
            <span className="timeline-sub">{s.sub}</span>
          </div>
        ))}
      </div>
      <div className="timeline-ticks">
        {segs.slice(1).map((s) => (
          <span key={s.state} style={{ left: pos(s.from) }}>
            {formatDuration(s.from)}
          </span>
        ))}
      </div>
    </div>
  );
}
