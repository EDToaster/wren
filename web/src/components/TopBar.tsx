import { desktop } from "../transport/native";
import { useState } from "react";
import { BATTERY_UNKNOWN, COMPONENTS, COMPONENT_LABELS, SPLIT_BASE_INTERVAL_MS, isConnected, type Component, type Components, type DeviceStatus, type OutputMode, type PowerState } from "../protocol";
import { connectionLabel, isWebBluetoothSupported, isWebHidSupported } from "../transport";
import { useDevice } from "../state/device";
import { Badge, Button, Segmented, cx } from "./ui";
import wrenLogo from "../assets/wren-logo.webp";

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

function Battery({ side, pct, mv = 0 }: { side: "Left" | "Right"; pct: number; mv?: number }) {
  const unknown = pct === BATTERY_UNKNOWN || pct > 100;
  const tone = unknown ? "neutral" : pct <= 15 ? "bad" : pct <= 35 ? "warn" : "good";
  const title = mv > 0
    ? `${side} half · Last measured voltage. USB power can affect this reading.`
    : `${side} half battery${unknown ? " · No reading" : ""}`;
  const level = unknown ? (mv > 0 ? "" : "—") : `${pct}%`;
  return (
    <Badge tone={tone} title={title}>
      <span className="batt" aria-hidden="true">
        <span className="batt-fill" style={{ width: unknown ? 0 : `${pct}%` }} />
      </span>
      {side[0]} {level}
      {mv > 0 && <span className="battery-mv">{unknown ? "" : "· "}{mv} mV</span>}
    </Badge>
  );
}

function StatusBadges({ status }: { status: DeviceStatus }) {
  const { config, setOutputMode } = useDevice();
  const dongle = config?.local === "Dongle";
  // A dongle reports whether ANY satellite is up, and the lowest connected subrate.
  const offline = dongle ? "Both halves offline" : "Right offline";
  const subrateMs = SPLIT_BASE_INTERVAL_MS * Math.max(1, status.split_subrate_factor);
  return (
    <div className="status-badges">
      <Badge tone={POWER_TONE[status.power_state]} dot title={dongle ? "Power state of the halves" : "Firmware power state"}>
        {dongle && "Halves · "}{POWER_LABEL[status.power_state]}
      </Badge>
      <Segmented<OutputMode>
        size="sm"
        value={status.output_mode}
        onChange={(m) => void setOutputMode(m)}
        ariaLabel="Output mode"
        options={[
          ...(dongle ? [] : [{ value: "Auto" as const, label: "Auto", title: "USB when VBUS is present, otherwise BLE" }]),
          { value: "Usb", label: "USB" },
          { value: "Ble", label: `BLE${status.output_mode === "Ble" || status.ble_connected ? ` ${status.active_bt_profile + 1}` : ""}` },
        ]}
      />
      <Battery side="Left" pct={status.central_battery_pct} mv={status.central_battery_mv} />
      <Battery side="Right" pct={status.peripheral_battery_pct} mv={status.peripheral_battery_mv} />
      <Badge
        tone={status.split_connected ? "neutral" : "bad"}
        title={!status.split_connected ? offline : dongle ? "Fastest connected split link. At ×1 the halves can still skip check-ins." : "Right half connected"}
      >
        {status.split_connected ? `${dongle ? "Fastest split" : "Split"} ×${status.split_subrate_factor} · ${subrateMs.toFixed(1)} ms` : offline}
      </Badge>
    </div>
  );
}

export function TopBar() {
  const { phase, connection, status, connect, disconnect, save, resetDefaults, busy, readComponents, enterBootloader, refresh } = useDevice();
  const hid = desktop || isWebHidSupported();
  const ble = desktop || isWebBluetoothSupported();
  const ready = phase === "ready";
  const dirty = !!status?.config_dirty;
  const [components, setComponents] = useState<Components | null>(null);

  // Which halves are connected can change since the initial read.
  const onMenuToggle = async (open: boolean) => setComponents(open ? await readComponents() : null);

  const rebootToBootloader = (button: HTMLElement, component: Component, local: boolean) => {
    const name = COMPONENT_LABELS[component].toLowerCase();
    const consequence = local
      ? "The configurator will disconnect."
      : "It stops typing until it restarts, and flashing it needs its own USB cable.";
    if (!confirm(`Reboot the ${name} into its UF2 bootloader? ${consequence}`)) return;
    button.closest("details")?.removeAttribute("open");
    void enterBootloader(component, local);
  };

  return (
    <header className="topbar">
      <div className="brand">
        <img className="brand-logo" src={wrenLogo} alt="Wren" width={75} height={38} draggable={false} />
        <span className="brand-rule" aria-hidden="true" />
        <span className="brand-sub">Configurator</span>
      </div>

      {ready && connection ? (
        <>
          <div className="conn" title={connection.detail}>
            <span className={cx("conn-kind", `conn-${connection.kind}`, connection.link && `conn-link-${connection.link}`)}>{connectionLabel(connection)}</span>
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
            <details className="menu" onToggle={(e) => void onMenuToggle(e.currentTarget.open)}>
              <summary className="btn btn-ghost" aria-label="More actions">
                ⋯
              </summary>
              <div className="menu-pop">
                <button type="button" onClick={() => void refresh()}>Reload from keyboard</button>
                {components && <hr />}
                {components &&
                  COMPONENTS.filter((c) => isConnected(components, c)).map((c) => (
                    <button type="button" key={c} onClick={(e) => rebootToBootloader(e.currentTarget, c, c === components.local)}>
                      {COMPONENT_LABELS[c]} bootloader…
                    </button>
                  ))}
                <hr />
                <button type="button" onClick={() => void disconnect()}>Disconnect</button>
              </div>
            </details>
          </div>
        </>
      ) : (
        <div className="topbar-actions">
          <Button
            variant={hid ? "primary" : "secondary"}
            onClick={() => void connect("hid")}
            disabled={!hid || phase !== "idle"}
            title={desktop ? "Connect through native HID" : hid ? "Connect over wired USB or to a paired Bluetooth keyboard (WebHID)" : "WebHID is not supported in this browser"}
          >
            Connect
          </Button>
          <Button
            variant={!hid && ble ? "primary" : "secondary"}
            onClick={() => void connect("ble")}
            disabled={!ble || phase !== "idle"}
            title={desktop ? "Scan for Wren’s Bluetooth configuration service" : ble ? "Direct BLE (GATT) — for Android or a keyboard that isn't paired with this computer" : "Web Bluetooth is not supported in this browser"}
          >
            Direct BLE
          </Button>
          <Button variant={!hid && !ble ? "primary" : "secondary"} onClick={() => void connect("mock")} disabled={phase !== "idle"}>
            Demo mode
          </Button>
        </div>
      )}
    </header>
  );
}
