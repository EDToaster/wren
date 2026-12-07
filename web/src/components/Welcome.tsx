import { USB_PID, USB_VID } from "../protocol";
import { isWebBluetoothSupported, isWebHidSupported } from "../transport";
import { useDevice } from "../state/device";
import { Keyboard } from "./Keyboard";
import { renderActionKey } from "./Keycap";
import { Button } from "./ui";
import wrenLogo from "../assets/wren-logo.webp";
import { defaultCorneLayers } from "../protocol";

const PREVIEW = defaultCorneLayers()[0]!;

export function Welcome() {
  const { connect, phase, progress, connection } = useDevice();
  const hid = isWebHidSupported();
  const ble = isWebBluetoothSupported();
  const secure = typeof window === "undefined" || window.isSecureContext;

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
          Remap keys, tune bilateral hold-tap and combos, and shape the radio power policy of your wireless Corne — live, from the browser, no
          reflashing.
        </p>
      </div>
      <div className="hero-kb" aria-hidden="true">
        <Keyboard size="sm" render={(i) => renderActionKey(PREVIEW[i], ["Base", "Nav", "Num"], ["hml", "hmr"])} />
      </div>
      <div className="connect-grid">
        <ConnectCard
          title="USB"
          body={`Plug in the left (central) half. Uses WebHID raw reports on usage page 0xFF60 (VID ${hex(USB_VID)} / PID ${hex(USB_PID)}).`}
          supported={hid && secure}
          unsupported={!secure ? "Requires HTTPS or localhost." : "WebHID needs Chrome, Edge or Opera on desktop."}
          action={() => void connect("usb")}
          cta="Connect USB"
        />
        <ConnectCard
          title="Bluetooth"
          body="Pair over BLE using the Wren Config GATT service. Works wirelessly while the keyboard is in use."
          supported={ble && secure}
          unsupported={!secure ? "Requires HTTPS or localhost." : "Web Bluetooth needs Chrome or Edge (desktop or Android)."}
          action={() => void connect("ble")}
          cta="Connect BLE"
        />
        <ConnectCard
          title="Demo"
          body="Explore with a simulated Corne running Howard's default keymap. Every request runs through the real postcard + framing codec."
          supported
          action={() => void connect("mock")}
          cta="Start demo"
          primary
        />
      </div>
    </div>
  );
}

const hex = (n: number) => `0x${n.toString(16).toUpperCase().padStart(4, "0")}`;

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
