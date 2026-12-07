import { useEffect, useMemo, useState } from "react";
import {
  DEFAULT_POWER_POLICY,
  NRF52840_TX_POWER_DBM,
  SPLIT_BASE_INTERVAL_MS,
  validatePowerPolicy,
  type PowerPolicy,
  type PowerState,
} from "../protocol";
import { estimateBattery, estimateStates, formatCurrent, formatDuration, txCurrentMa } from "../lib/powerModel";
import { useDevice } from "../state/device";
import { Badge, Button, Card, ErrorList, NumberInput, RangeField, Segmented, Toggle, cx } from "./ui";

const STATE_LABEL: Record<PowerState, string> = {
  Active: "Active",
  ShortIdle: "Short idle",
  DeepIdle: "Deep idle",
  CoordinatedSleep: "Sleep",
};

const eq = (a: PowerPolicy, b: PowerPolicy) => JSON.stringify(a) === JSON.stringify(b);

export function PowerTab() {
  const { config, setPower, status } = useDevice();
  const saved = config?.power;
  const [draft, setDraft] = useState<PowerPolicy | undefined>(saved);
  useEffect(() => setDraft(saved), [saved]);
  const [capacity, setCapacity] = useState(110);
  const [typingHours, setTypingHours] = useState(3);
  const [idleHours, setIdleHours] = useState(5);
  const [hostBle, setHostBle] = useState(true);

  const states = useMemo(() => (draft ? estimateStates(draft, hostBle) : []), [draft, hostBle]);
  const battery = useMemo(
    () => (draft ? estimateBattery(draft, capacity, { typingHours, idleHours }, hostBle) : null),
    [draft, capacity, typingHours, idleHours, hostBle],
  );
  const savedBattery = useMemo(
    () => (saved ? estimateBattery(saved, capacity, { typingHours, idleHours }, hostBle) : null),
    [saved, capacity, typingHours, idleHours, hostBle],
  );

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
                <span className="field-value eff">≈{txCurrentMa(draft.split_tx_power_dbm)} mA TX</span>
              </div>
              <Segmented size="sm" value={draft.split_tx_power_dbm} onChange={(v) => set({ split_tx_power_dbm: v })} options={txOptions} ariaLabel="Split TX power (dBm)" />
              <div className="field-hint">dBm. Halves sit ~30 cm apart; −4 dBm is plenty.</div>
            </div>
            <div className="field">
              <div className="field-head">
                <span className="field-label">Host link</span>
                <span className="field-value eff">≈{txCurrentMa(draft.host_tx_power_dbm)} mA TX</span>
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
              hint={`SAADC VDDH/5 sample every ${formatDuration(draft.battery_report_interval_s * 1000)}.`}
            />
            <div className="grid-2">
              <RangeField label="Debounce press" value={draft.debounce_press_ms} onChange={(v) => set({ debounce_press_ms: v })} min={0} max={50} suffix="ms" hint="Eager: report on first edge." />
              <RangeField label="Debounce release" value={draft.debounce_release_ms} onChange={(v) => set({ debounce_release_ms: v })} min={0} max={100} suffix="ms" hint="Deferred: wait for bounce to settle." />
            </div>
          </section>
        </div>
      </Card>

      <Card title="Estimated power profile" subtitle="Rough nRF52840 model (3 V, DC/DC, 2M PHY split link). Measure with a PPK2 for real numbers.">
        <div className="estimate-layout">
          <table className="table">
            <thead>
              <tr>
                <th>State</th>
                <th>Split interval</th>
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
                  <td>{s.splitIntervalMs === null ? "disconnected" : `${s.splitIntervalMs.toFixed(1)} ms`}</td>
                  <td>{formatCurrent(s.peripheralUa)}</td>
                  <td>{formatCurrent(s.centralUa)}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <div className="estimate-side">
            <div className="estimate-inputs">
              <label>
                Battery <NumberInput value={capacity} onChange={setCapacity} min={20} max={5000} suffix="mAh" width={110} ariaLabel="Battery capacity" />
              </label>
              <label>
                Typing / day <NumberInput value={typingHours} onChange={setTypingHours} min={0} max={24} suffix="h" width={80} ariaLabel="Typing hours per day" />
              </label>
              <label>
                Idle at desk / day <NumberInput value={idleHours} onChange={(v) => setIdleHours(Math.min(v, 24 - typingHours))} min={0} max={24} suffix="h" width={80} ariaLabel="Idle hours per day" />
              </label>
              <Toggle checked={hostBle} onChange={setHostBle} label="Host over BLE" hint="Off = USB powers the central's host link." />
            </div>
            {battery && (
              <div className="estimate-result">
                <Estimate label="Peripheral (right)" days={battery.peripheralDays} ua={battery.peripheralUaAvg} before={savedBattery?.peripheralDays} />
                <Estimate label="Central (left)" days={battery.centralDays} ua={battery.centralUaAvg} before={savedBattery?.centralDays} />
              </div>
            )}
          </div>
        </div>
      </Card>
    </div>
  );
}

function Estimate({ label, days, ua, before }: { label: string; days: number; ua: number; before?: number }) {
  const delta = before !== undefined && Math.abs(days - before) > 0.05 ? days - before : 0;
  return (
    <div className="estimate">
      <span className="estimate-label">{label}</span>
      <span className="estimate-days">{days >= 365 ? `${(days / 365).toFixed(1)} yr` : `${days.toFixed(days < 10 ? 1 : 0)} days`}</span>
      <span className="estimate-sub">
        avg {formatCurrent(ua)}
        {delta !== 0 && (
          <Badge tone={delta > 0 ? "good" : "warn"}>
            {delta > 0 ? "+" : ""}
            {delta.toFixed(1)} d vs applied
          </Badge>
        )}
      </span>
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
