import { useState } from "react";
import { BehaviorsTab } from "./components/BehaviorsTab";
import { KeymapTab } from "./components/KeymapTab";
import { PowerTab } from "./components/PowerTab";
import { Toasts } from "./components/Toasts";
import { TopBar } from "./components/TopBar";
import { Welcome } from "./components/Welcome";
import { WireInspector } from "./components/WireInspector";
import { cx } from "./components/ui";
import { DeviceProvider, useDevice } from "./state/device";

type Tab = "keymap" | "behaviors" | "power";

const TABS: { id: Tab; label: string }[] = [
  { id: "keymap", label: "Keymap" },
  { id: "behaviors", label: "Behaviors" },
  { id: "power", label: "Power" },
];

function Shell() {
  const { phase, connection } = useDevice();
  const [tab, setTab] = useState<Tab>("keymap");

  return (
    <div className="app">
      <TopBar />
      {phase === "ready" ? (
        <>
          <nav className="tabs" role="tablist" aria-label="Sections">
            {TABS.map((t) => (
              <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} className={cx("tab", tab === t.id && "active")} onClick={() => setTab(t.id)}>
                {t.label}
              </button>
            ))}
            {connection?.kind === "mock" && <span className="demo-note">Demo mode · simulated keyboard</span>}
          </nav>
          <main className="main">
            {tab === "keymap" && <KeymapTab />}
            {tab === "behaviors" && <BehaviorsTab />}
            {tab === "power" && <PowerTab />}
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
