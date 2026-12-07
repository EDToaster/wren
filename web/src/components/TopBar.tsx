import { BATTERY_UNKNOWN, SPLIT_BASE_INTERVAL_MS, type LiveStatus, type OutputMode, type PowerState } from "../protocol";
import { isWebBluetoothSupported, isWebHidSupported } from "../transport";
import { useDevice } from "../state/device";
import { Badge, Button, Segmented } from "./ui";

const POWER_TONE: Record<PowerState, "good" | "info" | "accent" | "neutral"> = {
  Active: "good",
  ShortIdle: "info",
  DeepIdle: "accent",
  CoordinatedSleep: "neutral",
};
const POWER_LABEL: Record<PowerState, string> = {
  Active: "Active",
  ShortIdle: "Short idle",
  DeepIdle: "Deep idle",
  CoordinatedSleep: "Sleeping",
};

export function Logo() {
  return (
    <svg viewBox="0 0 32 32" width="28" height="28" aria-hidden="true">
      <rect width="32" height="32" rx="8" fill="var(--surface-3)" />
      <path d="M7 10l4 13 5-9 5 9 4-13" fill="none" stroke="var(--accent)" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function Battery({ label, pct }: { label: string; pct: number }) {
  const unknown = pct === BATTERY_UNKNOWN || pct > 100;
  const tone = unknown ? "neutral" : pct <= 15 ? "bad" : pct <= 35 ? "warn" : "good";
  return (
    <Badge tone={tone} title={`${label} half battery`}>
      <span className="batt" aria-hidden="true">
        <span className="batt-fill" style={{ width: unknown ? 0 : `${pct}%` }} />
      </span>
      {label} {unknown ? "—" : `${pct}%`}
    </Badge>
  );
}

function StatusBadges({ status }: { status: LiveStatus }) {
  const { setOutputMode } = useDevice();
  const subrateMs = SPLIT_BASE_INTERVAL_MS * Math.max(1, status.split_subrate_factor);
  return (
    <div className="status-badges">
      <Badge tone={POWER_TONE[status.power_state]} dot title="Firmware power state">
        {POWER_LABEL[status.power_state]}
      </Badge>
      <Segmented<OutputMode>
        size="sm"
        value={status.output_mode}
        onChange={(m) => void setOutputMode(m)}
        ariaLabel="Output mode"
        options={[
          { value: "Auto", label: "Auto", title: "USB when VBUS is present, otherwise BLE" },
          { value: "Usb", label: "USB" },
          { value: "Ble", label: `BLE${status.output_mode === "Ble" || status.ble_connected ? ` ${status.active_bt_profile}` : ""}` },
        ]}
      />
      <Battery label="L" pct={status.central_battery_pct} />
      <Battery label="R" pct={status.split_connected ? status.peripheral_battery_pct : BATTERY_UNKNOWN} />
      <Badge
        tone={status.split_connected ? "neutral" : "bad"}
        title={status.split_connected ? `Split link subrate factor ${status.split_subrate_factor} → ${subrateMs.toFixed(1)} ms effective interval` : "Peripheral half not connected"}
      >
        {status.split_connected ? `Split ×${status.split_subrate_factor} · ${subrateMs.toFixed(1)} ms` : "Split offline"}
      </Badge>
    </div>
  );
}

export function TopBar() {
  const { phase, connection, status, connect, disconnect, save, resetDefaults, busy, enterBootloader, refresh } = useDevice();
  const hid = isWebHidSupported();
  const ble = isWebBluetoothSupported();
  const ready = phase === "ready";
  const dirty = !!status?.config_dirty;

  return (
    <header className="topbar">
      <div className="brand">
        <Logo />
        <div className="brand-text">
          <span className="brand-name">Wren</span>
          <span className="brand-sub">Configurator</span>
        </div>
      </div>

      {ready && connection ? (
        <>
          <div className="conn" title={connection.detail}>
            <span className={`conn-kind conn-${connection.kind}`}>{connection.kind === "mock" ? "DEMO" : connection.kind.toUpperCase()}</span>
            <span className="conn-name">{connection.name}</span>
          </div>
          {status && <StatusBadges status={status} />}
          <div className="topbar-actions">
            <Button
              variant={dirty ? "primary" : "secondary"}
              onClick={() => void save()}
              disabled={busy}
              title={dirty ? "RAM config has unsaved changes" : "Flash is up to date"}
              className="save-btn"
            >
              {dirty && <span className="dirty-dot" aria-label="unsaved changes" />}
              Save to Flash
            </Button>
            <Button
              variant="ghost"
              onClick={() => {
                if (confirm("Restore factory Corne defaults? This overwrites RAM and flash.")) void resetDefaults();
              }}
              disabled={busy}
              title="Restore factory Corne defaults (RAM + flash)"
            >
              Reset Defaults
            </Button>
            <details className="menu">
              <summary className="btn btn-ghost" aria-label="More actions">
                ⋯
              </summary>
              <div className="menu-pop">
                <button type="button" onClick={() => void refresh()}>Reload from keyboard</button>
                <button
                  type="button"
                  onClick={() => {
                    if (confirm("Reboot the keyboard into the UF2 bootloader? The connection will drop.")) void enterBootloader();
                  }}
                >
                  Enter bootloader…
                </button>
                <hr />
                <button type="button" onClick={() => void disconnect()}>Disconnect</button>
              </div>
            </details>
          </div>
        </>
      ) : (
        <div className="topbar-actions">
          <Button onClick={() => void connect("usb")} disabled={!hid || phase !== "idle"} title={hid ? "Connect over USB Raw HID" : "WebHID is not supported in this browser"}>
            Connect USB
          </Button>
          <Button onClick={() => void connect("ble")} disabled={!ble || phase !== "idle"} title={ble ? "Connect over Bluetooth LE" : "Web Bluetooth is not supported in this browser"}>
            Connect BLE
          </Button>
          <Button variant="primary" onClick={() => void connect("mock")} disabled={phase !== "idle"}>
            Demo mode
          </Button>
        </div>
      )}
    </header>
  );
}
