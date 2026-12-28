import { useState } from "react";
import { BehaviorsTab } from "./components/BehaviorsTab";
import { KeymapTab } from "./components/KeymapTab";
import { PowerTab } from "./components/PowerTab";
import { ScreenTab } from "./components/ScreenTab";
import { Toasts } from "./components/Toasts";
import { TopBar } from "./components/TopBar";
import { Welcome } from "./components/Welcome";
import { WireInspector } from "./components/WireInspector";
import { cx } from "./components/ui";
import { DeviceProvider, useDevice } from "./state/device";
import { usedLayers, useDisplayDraft } from "./state/display";

type Tab = "keymap" | "behaviors" | "power" | "screen";

const TABS: { id: Tab; label: string }[] = [
  { id: "keymap", label: "Keymap" },
  { id: "behaviors", label: "Behaviors" },
  { id: "power", label: "Power" },
  { id: "screen", label: "Screen" },
];

function Shell() {
  const { phase, connection, config } = useDevice();
  const [selected, setTab] = useState<Tab>("keymap");
  const hasScreen = !!config?.display?.screens;
  const editor = useDisplayDraft(`${connection?.kind}:${connection?.name}`, config?.display?.settings);
  const tab = selected === "screen" && !hasScreen ? "keymap" : selected;

  return (
    <div className="app">
      <TopBar />
      {phase === "ready" ? (
        <>
          <nav className="tabs" role="tablist" aria-label="Sections">
            {TABS.filter((t) => t.id !== "screen" || hasScreen).map((t) => (
              <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} className={cx("tab", tab === t.id && "active")} onClick={() => setTab(t.id)}>
                {t.label}
                {t.id === "screen" && editor?.dirty && <span className="pending-screen" role="img" aria-label="unapplied changes" title="Unapplied screen changes" />}
              </button>
            ))}
            {connection?.kind === "mock" && <span className="demo-note">Demo mode · simulated keyboard</span>}
          </nav>
          <main className="main">
            {tab === "keymap" && <KeymapTab />}
            {tab === "behaviors" && <BehaviorsTab />}
            {tab === "power" && <PowerTab />}
            {tab === "screen" && config?.display && editor &&
              <ScreenTab display={config.display} layers={usedLayers(config.layers, config.info.key_count)} editor={editor} />}
          </main>
          <WireInspector />
        </>
      ) : (
        <main className="main">
          <Welcome />
        </main>
      )}
      <Toasts />
    </div>
  );
}

export default function App() {
  return (
    <DeviceProvider>
      <Shell />
    </DeviceProvider>
  );
}
