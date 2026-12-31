import { desktop } from "../transport/native";
import { isWebBluetoothSupported, isWebHidSupported } from "../transport";
import { useDevice } from "../state/device";
import { Keyboard } from "./Keyboard";
import { renderActionKey } from "./Keycap";
import { Button } from "./ui";
import wrenLogo from "../assets/wren-logo.webp";
import { defaultCorneLayers } from "../protocol";

const PREVIEW = defaultCorneLayers()[0]!;

export function Welcome() {
  const { connect, picker, phase, progress, connection, connectError, dismissConnectError } = useDevice();
  const secure = typeof window === "undefined" || window.isSecureContext;
  const hid = desktop || (isWebHidSupported() && secure);
  const ble = desktop || (isWebBluetoothSupported() && secure);

  if (picker) {
    return (
      <div className="welcome">
        <div className="loading-card">
          <h2>Choose a Wren keyboard</h2>
          {picker.choices.map((device) => (
            <Button key={device.id} className="device-choice" onClick={() => picker.select(device)}>
              <span>{device.name} · {{ usb: "USB", bluetooth: "Bluetooth HID", gatt: "Direct BLE" }[device.link]}</span>
              <span className="muted small">{device.detail}</span>
            </Button>
          ))}
          <Button variant="ghost" onClick={() => picker.select(null)}>Cancel</Button>
        </div>
      </div>
    );
  }

  if (phase === "connecting" || phase === "loading") {
    return (
      <div className="welcome">
        <div className="loading-card">
          <div className="spinner" aria-hidden="true" />
          <h2>{phase === "connecting" ? "Waiting for device…" : `Reading configuration from ${connection?.name ?? "keyboard"}`}</h2>
          {phase === "loading" && (
            <div className="progress" role="progressbar" aria-valuenow={Math.round(progress * 100)} aria-valuemin={0} aria-valuemax={100}>
              <div className="progress-fill" style={{ width: `${progress * 100}%` }} />
            </div>
          )}
          <p className="muted small">Layers, hold-tap profiles, combos and power policy are fetched over chunked postcard RPC.</p>
        </div>
      </div>
    );
  }

  return (
    <div className="welcome">
      <div className="hero">
        <img className="hero-logo" src={wrenLogo} alt="Wren" width={252} height={128} draggable={false} />
        <h1>Configure your Wren keyboard</h1>
        <p className="muted">
          Remap keys, tune bilateral hold-tap and combos, and shape the radio power policy of your wireless Corne — live, {desktop ? "" : "from the browser, "}no
          reflashing.
        </p>
      </div>
      <div className="hero-kb" aria-hidden="true">
        <Keyboard size="sm" render={(i) => renderActionKey(PREVIEW[i], ["Base", "Nav", "Num"], ["hml", "hmr"])} />
      </div>
      {connectError && <ConnectNotice text={connectError} onDismiss={dismissConnectError} />}
      <div className="connect-grid">
        <ConnectCard
          title="USB / Bluetooth"
          body={desktop
            ? "Connect the left half (or your dongle) by USB or use a paired Wren keyboard through the system’s HID interface."
            : "Plug in the left (central) half or your dongle, or pick a Wren that is already paired over Bluetooth. Both connect through WebHID on macOS, Windows and Linux."}
          supported={hid}
          unsupported={!secure ? "Requires HTTPS or localhost." : "WebHID needs Chrome, Edge or Opera on desktop."}
          action={() => void connect("hid")}
          cta="Connect keyboard"
          primary
        />
        <ConnectCard
          title="Direct BLE (GATT)"
          body={desktop
            ? "Find Wren’s Bluetooth configuration service directly. Use this if your paired keyboard doesn’t appear under USB / Bluetooth."
            : "For Android, or a keyboard that isn't paired with this computer. On macOS, pair in System Settings and use USB / Bluetooth instead."}
          supported={ble}
          unsupported={!secure ? "Requires HTTPS or localhost." : "Web Bluetooth needs Chrome or Edge (desktop or Android)."}
          action={() => void connect("ble")}
          cta="Connect direct BLE"
          primary={!hid}
        />
        <ConnectCard
          title="Demo"
          body="Explore with a simulated Corne running Howard's default keymap. Every request runs through the real postcard + framing codec."
          supported
          action={() => void connect("mock")}
          cta="Start demo"
          primary={!hid && !ble}
        />
      </div>
      <p className="connect-hint muted small">
        {desktop ? "Only the left half, or the dongle if you use one, stores your keymap. Connect it to read or change your settings." :
          "Paired keyboard missing from the picker? Update its firmware, then forget Wren in Bluetooth settings and pair it again."}
      </p>
    </div>
  );
}

/** A failed connection attempt: headline, then one line per next step. */
function ConnectNotice({ text, onDismiss }: { text: string; onDismiss: () => void }) {
  const [headline, ...steps] = text.split("\n").filter(Boolean);
  return (
    <div className="connect-notice" role="alert">
      <div className="connect-notice-body">
        <p className="connect-notice-title">{headline}</p>
        {steps.length > 0 && (
          <ul>
            {steps.map((step) => (
              <li key={step}>{step}</li>
            ))}
          </ul>
        )}
      </div>
      <button type="button" onClick={onDismiss} aria-label="Dismiss">
        ✕
      </button>
    </div>
  );
}

function ConnectCard({
  title,
  body,
  supported,
  unsupported,
  action,
  cta,
  primary,
}: {
  title: string;
  body: string;
  supported: boolean;
  unsupported?: string;
  action: () => void;
  cta: string;
  primary?: boolean;
}) {
  return (
    <div className="connect-card">
      <h3>{title}</h3>
      <p className="muted small">{body}</p>
      {supported ? (
        <Button variant={primary ? "primary" : "secondary"} onClick={action}>
          {cta}
        </Button>
      ) : (
        <p className="unsupported small">{unsupported}</p>
      )}
    </div>
  );
}
