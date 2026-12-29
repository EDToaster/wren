import { useEffect, useState, type ReactNode } from "react";
import type { BlePhy, DirectedOutcome, HostLinkDiag, LinkDiagnostics, ParamTuneState, PowerPolicy, ReconnectDiagnostics } from "../protocol";
import { estimateFromResidency, formatCurrent, type PowerModelInputs } from "../lib/powerModel";
import { useDevice } from "../state/device";
import { Badge, Button, Card, cx } from "./ui";

/** Slow enough that the reads themselves stay a small share of link traffic. */
const AUTO_REFRESH_MS = 3_000;

type Tone = "neutral" | "good" | "warn" | "bad" | "accent" | "info";

const TUNE: Record<ParamTuneState, { label: string; tone: Tone; title: string }> = {
  Idle: { label: "Idle", tone: "neutral", title: "No parameter negotiation has run on this slot." },
  Negotiating: { label: "Negotiating", tone: "info", title: "A connection parameter request is in flight." },
  Optimal: { label: "Optimal", tone: "good", title: "The host granted a fast interval and peripheral latency." },
  IntervalOnlyNoLatency: {
    label: "No latency",
    tone: "warn",
    title: "The host granted the interval but refused peripheral latency, so the keyboard attends every event while idle.",
  },
  HostSlowOverride: {
    label: "Slow override",
    tone: "bad",
    title: "The host kept a slower interval than requested after every fallback, which adds typing latency.",
  },
};

const PHY_LABEL: Record<BlePhy, string> = { Unknown: "—", Le1M: "1M", Le2M: "2M", LeCoded: "Coded" };

const count = (n: number) => n.toLocaleString("en-US");
const intervalMs = (us: number) => `${+(us / 1000).toFixed(2)} ms`;
const seconds = (ms: number) => `${+(ms / 1000).toFixed(2)} s`;
const phyPair = (tx: BlePhy, rx: BlePhy) => `${PHY_LABEL[tx]} / ${PHY_LABEL[rx]}`;
const microseconds = (us: number) => (us < 1000 ? `${us} µs` : `${+(us / 1000).toFixed(2)} ms`);

/** Elapsed time, unlike `formatDuration` where 0 means a disabled timeout. */
export function formatSpan(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const s = ms / 1000;
  if (s < 60) return `${+s.toFixed(1)} s`;
  const min = s / 60;
  if (min < 60) return `${+min.toFixed(1)} min`;
  const h = Math.floor(min / 60);
  return `${h} h ${String(Math.floor(min - h * 60)).padStart(2, "0")} min`;
}

export function LinkDiagnosticsCard({ policy, model }: { policy: PowerPolicy; model: PowerModelInputs }) {
  const { diagnostics, refreshDiagnostics } = useDevice();
  const { snapshot, reconnect, supported, capturedAt, busy, error } = diagnostics;
  const [auto, setAuto] = useState(false);

  // One snapshot each time the Power tab opens, so the panel is never stale on
  // arrival. Firmware known not to answer is not asked again.
  useEffect(() => {
    if (supported !== false) void refreshDiagnostics();
    // Mount only: the answer arriving must not trigger another read.
  }, []);

  // This component unmounts with the Power tab, which stops the timer.
  useEffect(() => {
    if (!auto || supported === false) return;
    const id = setInterval(() => {
      if (!document.hidden) void refreshDiagnostics();
    }, AUTO_REFRESH_MS);
    return () => clearInterval(id);
  }, [auto, supported, refreshDiagnostics]);

  return (
    <Card
      className="diag-card"
      title="Live BLE & power diagnostics"
      subtitle="What the keyboard reports about its own links: the parameters each host actually granted, queue health and time per power tier. Captured on demand, never polled in the background."
      actions={
        <>
          {snapshot && capturedAt !== null && (
            <span className="diag-captured" title="When this snapshot was read from the keyboard">
              Captured {new Date(capturedAt).toLocaleTimeString()}
            </span>
          )}
          {supported !== false && (
            <label className="diag-auto" title={`Re-read every ${AUTO_REFRESH_MS / 1000} s while this tab is open`}>
              <span>Auto {AUTO_REFRESH_MS / 1000} s</span>
              <button type="button" role="switch" aria-checked={auto} aria-label="Auto-refresh diagnostics" className={cx("switch", auto && "on")} onClick={() => setAuto(!auto)}>
                <span className="knob" />
              </button>
            </label>
          )}
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void refreshDiagnostics()}>
            {busy ? "Capturing…" : supported === false ? "Check again" : "Capture snapshot"}
          </Button>
        </>
      }
    >
      {error && (
        <p className="diag-error" role="status">
          Could not read diagnostics: {error}
        </p>
      )}
      {supported === false ? (
        <div className="empty-hint diag-empty">
          <strong>This firmware does not report diagnostics.</strong>
          <span>
            It answered <code>GetDiagnostics</code> the way builds without the RPC do. Everything else works as before, and the estimate above stays on modeled link parameters.
          </span>
        </div>
      ) : snapshot ? (
        <Snapshot d={snapshot} reconnect={reconnect} policy={policy} model={model} />
      ) : (
        !error && <div className="empty-hint diag-empty">Reading a snapshot from the keyboard…</div>
      )}
    </Card>
  );
}

function Snapshot({ d, reconnect, policy, model }: { d: LinkDiagnostics; reconnect: ReconnectDiagnostics | null; policy: PowerPolicy; model: PowerModelInputs }) {
  return (
    <div className="diag">
      <section className="diag-section">
        <SectionHead title="Host links" note="Slots 0–3" />
        <table className="table diag-hosts">
          <thead>
            <tr>
              <th>Slot</th>
              <th>Link</th>
              <th>Interval</th>
              <th>Latency</th>
              <th>Timeout</th>
              <th>PHY TX / RX</th>
              <th>ATT MTU</th>
              <th>Negotiation</th>
            </tr>
          </thead>
          <tbody>
            {d.hosts.map((h, slot) => (
              <HostRow key={slot} h={h} slot={slot} active={slot === d.active_slot} />
            ))}
          </tbody>
        </table>
      </section>

      <div className="diag-grid">
        <SplitLink d={d} dongle={model.dongle} />
        <Throughput d={d} />
        <Residency d={d} policy={policy} model={model} />
        {reconnect && <Reconnect r={reconnect} />}
      </div>
    </div>
  );
}

function SectionHead({ title, note, measured = true }: { title: string; note?: ReactNode; measured?: boolean }) {
  return (
    <div className="diag-head">
      <h3>{title}</h3>
      {note && <span className="diag-note">{note}</span>}
      {measured && (
        <Badge tone="good" dot title="Read from the firmware, not estimated">
          Measured
        </Badge>
      )}
    </div>
  );
}

function HostRow({ h, slot, active }: { h: HostLinkDiag; slot: number; active: boolean }) {
  const tune = TUNE[h.tune_state];
  const off = !h.connected;
  return (
    <tr className={cx(active && "live-row", off && "diag-off")}>
      <td data-label="Slot">
        <span className="diag-slot">{slot}</span>
        {active && <Badge tone="good">Active</Badge>}
      </td>
      <td data-label="Link">
        <span className={cx("link-dot", h.connected && "on")} />
        {h.connected ? "Connected" : "Not connected"}
      </td>
      <td data-label="Interval">{off ? "—" : intervalMs(h.conn_interval_us)}</td>
      <td data-label="Latency">{off ? "—" : h.peripheral_latency}</td>
      <td data-label="Timeout">{off ? "—" : seconds(h.supervision_timeout_ms)}</td>
      <td data-label="PHY TX / RX">{off ? "—" : phyPair(h.tx_phy, h.rx_phy)}</td>
      <td data-label="ATT MTU">{off ? "—" : h.att_mtu}</td>
      <td data-label="Negotiation">
        <Badge tone={tune.tone} dot title={tune.title}>
          {tune.label}
        </Badge>
        {h.tune_rung > 0 && (
          <span className="diag-rung" title="Which fallback request the firmware reached (1 = widest range)">
            rung {h.tune_rung}
          </span>
        )}
      </td>
    </tr>
  );
}

function Stat({ label, value, sub, tone, title }: { label: string; value: ReactNode; sub?: ReactNode; tone?: "good" | "warn" | "bad"; title?: string }) {
  return (
    <div className="stat" title={title}>
      <span className="stat-label">{label}</span>
      <span className={cx("stat-value", tone && `stat-${tone}`)}>{value}</span>
      {sub && <span className="stat-sub">{sub}</span>}
    </div>
  );
}

function SplitLink({ d, dongle }: { d: LinkDiagnostics; dongle?: boolean }) {
  const s = d.split;
  const up = s.connected;
  const dash = "—";
  const factor = Math.max(1, s.subrate_factor);
  return (
    <section className="subcard diag-panel">
      <SectionHead title="Split link" note={dongle ? "A half can skip check-ins even at ×1." : undefined} />
      <div className="stat-grid">
        <Stat label="Link" value={up ? "Connected" : "Not connected"} tone={up ? "good" : "bad"} />
        <Stat label="Interval" value={up ? intervalMs(s.conn_interval_us) : dash} sub={up && factor > 1 ? `${intervalMs(s.conn_interval_us * factor)} subrated` : undefined} />
        <Stat
          label="Peripheral latency"
          value={up ? s.peripheral_latency : dash}
          sub={up ? `Up to ${s.peripheral_latency} skipped events` : undefined}
          tone={up && !dongle && s.peripheral_latency === 0 ? "warn" : undefined}
        />
        <Stat label="Subrate factor" value={up ? `×${s.subrate_factor}` : dash} sub={up ? `continuation ${s.subrate_continuation}` : undefined} />
        <Stat label="PHY TX / RX" value={up ? phyPair(s.tx_phy, s.rx_phy) : dash} />
        <Stat label="Timeout" value={up ? seconds(s.supervision_timeout_ms) : dash} sub={up ? `ATT MTU ${s.att_mtu}` : undefined} />
        <Stat label="Subrate retries" value={count(s.subrate_retries)} tone={s.subrate_retries > 0 ? "warn" : undefined} title="Times the firmware had to re-request a subrate the controller did not apply" />
        <Stat label="Sequence gaps" value={count(s.seq_gaps)} tone={s.seq_gaps > 0 ? "bad" : "good"} title="Split batches that arrived out of sequence: key events were lost on the way" />
      </div>
    </section>
  );
}

function Throughput({ d }: { d: LinkDiagnostics }) {
  const batches = d.split_batches_rx;
  const perBatch = batches > 0 ? d.split_events_rx / batches : null;
  const saved = perBatch !== null && d.split_events_rx > 0 ? 1 - batches / d.split_events_rx : 0;
  return (
    <section className="subcard diag-panel">
      <SectionHead title="Throughput & queues" />
      <div className="stat-grid">
        <Stat label="HID reports sent" value={count(d.hid_reports_sent)} />
        <Stat label="HID queue peak" value={count(d.hid_queue_peak)} sub="deepest backlog since boot" />
        <Stat label="HID drops" value={count(d.hid_queue_drops)} tone={d.hid_queue_drops > 0 ? "bad" : "good"} title="Reports discarded because the queue was full" />
        <Stat label="Notify errors" value={count(d.ble_notify_errors)} tone={d.ble_notify_errors > 0 ? "warn" : "good"} title="BLE notifications that failed and were recovered without dropping the link" />
        <Stat label="Max notify await" value={microseconds(d.max_notify_us)} sub="longest report hand-off" />
        <Stat label="Split events" value={count(d.split_events_rx)} sub={`in ${count(batches)} batches`} />
      </div>
      <div className="batching">
        <div className="batching-head">
          <span className="stat-label">Split batching</span>
          <span className="stat-value">{perBatch === null ? "—" : `${perBatch.toFixed(2)} edges / batch`}</span>
        </div>
        <div className="meter" role="img" aria-label={`${Math.round(saved * 100)}% fewer split packets than one per key edge`}>
          <span className="meter-fill" style={{ width: `${Math.max(0, Math.min(1, saved)) * 100}%` }} />
        </div>
        <span className="stat-sub">
          {perBatch === null ? "No split traffic yet." : `${Math.round(saved * 100)}% fewer radio packets than one per key edge.`}
        </span>
      </div>
    </section>
  );
}

const DIRECTED: Record<DirectedOutcome, { label: string; tone?: "good" | "warn"; title: string }> = {
  NotAttempted: { label: "Not attempted", title: "No directed advertisement this boot: no wake or profile switch, an open profile, or a host whose address cannot be targeted." },
  Connected: { label: "Connected", tone: "good", title: "The host answered the directed advertisement." },
  TimedOut: { label: "Timed out", tone: "warn", title: "The host did not answer within 1.28 s; undirected advertising took over." },
  Refused: { label: "Refused", tone: "warn", title: "The controller rejected directed advertising; undirected advertising took over." },
  Cancelled: { label: "Cancelled", title: "A profile switch, sleep or USB handover ended the directed advertisement early." },
};

/** Milliseconds since the firmware clock started; 0 means the milestone has not happened this boot. */
const since = (ms: number) => (ms === 0 ? "—" : formatSpan(ms));

function Reconnect({ r }: { r: ReconnectDiagnostics }) {
  const directed = DIRECTED[r.directed];
  const path = r.path === "None" ? "—" : r.path === "Directed" ? "Directed" : "Undirected";
  return (
    <section className="subcard diag-panel">
      <SectionHead title="Reconnect" note={r.woke_from_off ? "Woke from deep sleep" : "Cold boot or reset"} />
      <div className="stat-grid">
        <Stat label="Advertising" value={since(r.adv_start_ms)} sub={r.burst ? "20 ms wake burst" : "after boot"} title="First host advertisement, measured from boot" />
        <Stat label="Host connected" value={since(r.connect_ms)} sub={r.path === "None" ? undefined : `slot ${r.slot}`} title="First host link of this boot" />
        <Stat label="Encrypted" value={since(r.trusted_ms)} tone={r.trusted_ms > 0 ? "good" : undefined} sub="keys reach the host" title="First host link that passed the bond and encryption checks" />
        <Stat label="Path" value={path} title="Whether the first host link came from directed or undirected advertising" />
        <Stat label="Directed" value={directed.label} tone={directed.tone} title={directed.title} />
      </div>
    </section>
  );
}

const TIERS = [
  { key: "active_ms", state: "Active", label: "Active" },
  { key: "short_idle_ms", state: "ShortIdle", label: "Short idle" },
  { key: "deep_idle_ms", state: "DeepIdle", label: "Deep idle" },
] as const;

function Residency({ d, policy, model }: { d: LinkDiagnostics; policy: PowerPolicy; model: PowerModelInputs }) {
  const total = d.active_ms + d.short_idle_ms + d.deep_idle_ms;
  const share = (ms: number) => (total > 0 ? ms / total : 0);
  const weighted = estimateFromResidency(policy, model, d);
  return (
    <section className="subcard diag-panel">
      <SectionHead title={model.dongle ? "Halves’ power residency" : "Power residency"} />
      <div className="residency-bar" role="img" aria-label="Share of awake time in each power tier">
        {total === 0 && <span className="residency-none" />}
        {TIERS.map((t) =>
          d[t.key] > 0 ? <span key={t.key} className={cx("residency-seg", `state-${t.state}`)} style={{ flexGrow: d[t.key] }} title={`${t.label}: ${formatSpan(d[t.key])}`} /> : null,
        )}
      </div>
      <ul className="residency-legend">
        {TIERS.map((t) => (
          <li key={t.key}>
            <span className={cx("state-dot", `state-${t.state}`)} />
            <span className="residency-name">{t.label}</span>
            <span className="residency-time">{formatSpan(d[t.key])}</span>
            <span className="residency-pct">{(share(d[t.key]) * 100).toFixed(1)}%</span>
          </li>
        ))}
      </ul>
      <div className="stat-grid">
        <Stat label="Matrix wakes" value={count(d.matrix_wakes)} title="Times a key press brought the board back out of an idle tier" />
        <Stat label="Awake since boot" value={formatSpan(total)} />
      </div>
      {weighted && (
        <div className="residency-model">
          <div className="diag-head">
            <span className="stat-label">Draw over this residency</span>
            <Badge tone="accent" title="Measured time per tier multiplied by the modeled current of each tier. Active time is charged at the typing rate, so this errs high.">
              Modeled estimate
            </Badge>
          </div>
          <div className="stat-grid">
            <Stat label={model.dongle ? "Each half" : "Peripheral (right)"} value={formatCurrent(weighted.peripheral.boardUa)} sub={`SoC only ${formatCurrent(weighted.peripheral.socUa)}`} />
            {!model.dongle && <Stat label="Central (left)" value={formatCurrent(weighted.central.boardUa)} sub={`SoC only ${formatCurrent(weighted.central.socUa)}`} />}
          </div>
        </div>
      )}
    </section>
  );
}
