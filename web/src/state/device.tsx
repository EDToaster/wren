import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  CORNE_LAYER_NAMES,
  HML_PROFILE_ID,
  HMR_PROFILE_ID,
  type Action,
  type ComboDef,
  type Component,
  type Components,
  type DeviceInfo,
  type DisplaySettings,
  type DonglePower,
  type HoldTapProfile,
  type LinkDiagnostics,
  type DeviceStatus,
  type OutputMode,
  type PowerPolicy,
  type ReconnectDiagnostics,
} from "../protocol";
import {
  MockWrenTransport,
  NoDeviceSelectedError,
  RpcRemoteError,
  WebBleTransport,
  WebHidTransport,
  WrenClient,
  type ConnectionInfo,
  type TrafficEvent,
  type TransportKind,
  type WrenTransport,
} from "../transport";

import { desktop, NativeTransport, type NativeChoice, type PickDevice } from "../transport/native";
import { startPolling } from "../lib/poll";
import { mergeDisplay } from "./display";

interface Picker {
  choices: NativeChoice[];
  select: (device: NativeChoice | null) => void;
}

export type Phase = "idle" | "connecting" | "loading" | "ready";

export interface Toast {
  id: number;
  tone: "info" | "success" | "error";
  text: string;
}

export interface DeviceConfig {
  info: DeviceInfo;
  layers: Action[][];
  profiles: HoldTapProfile[];
  combos: ComboDef[];
  power: PowerPolicy;
  donglePower: DonglePower | null;
  local: Component | null;
  display: Awaited<ReturnType<WrenClient["display"]>> | null;
}

export interface DiagnosticsState {
  /** Most recent snapshot, kept while a newer capture is in flight. */
  snapshot: LinkDiagnostics | null;
  /** Boot reconnect timing taken with `snapshot`; `null` on firmware without `GetReconnectDiagnostics`. */
  reconnect: ReconnectDiagnostics | null;
  /** `null` until the keyboard has answered once; `false` for firmware without the RPC. */
  supported: boolean | null;
  /** Wall-clock time the snapshot was taken (ms since epoch). */
  capturedAt: number | null;
  busy: boolean;
  /** Last capture failure. Shown inline: a failed read is not worth a toast. */
  error: string | null;
}

const NO_DIAGNOSTICS: DiagnosticsState = { snapshot: null, reconnect: null, supported: null, capturedAt: null, busy: false, error: null };

export interface DeviceState {
  phase: Phase;
  progress: number;
  connection: ConnectionInfo | null;
  /** Why the last connection attempt failed; stays up until dismissed or the next attempt. */
  connectError: string | null;
  config: DeviceConfig | null;
  status: DeviceStatus | null;
  diagnostics: DiagnosticsState;
  traffic: TrafficEvent[];
  toasts: Toast[];
  busy: boolean;
  layerNames: string[];
  profileNames: string[];
  picker: Picker | null;
  connect(kind: TransportKind): Promise<void>;
  disconnect(): Promise<void>;
  setKey(layer: number, index: number, action: Action): Promise<boolean>;
  setProfile(p: HoldTapProfile): Promise<boolean>;
  setCombo(c: ComboDef): Promise<boolean>;
  setDonglePower(p: DonglePower): Promise<boolean>;
  setPower(p: PowerPolicy): Promise<boolean>;
  refreshDisplay(): Promise<void>;
  setDisplay(base: DisplaySettings, draft: DisplaySettings): Promise<boolean>;
  setOutputMode(m: OutputMode): Promise<void>;
  save(): Promise<void>;
  resetDefaults(): Promise<void>;
  /** Reads which boards are connected; `null` if the read fails. */
  readComponents(): Promise<Components | null>;
  enterBootloader(component: Component, local: boolean): Promise<void>;
  refresh(): Promise<void>;
  /**
   * Captures one `GetDiagnostics` snapshot. The provider never calls this on a
   * timer: every read is traffic on the link whose idle behaviour it reports,
   * so only the Power tab asks, and only when the user is looking.
   */
  refreshDiagnostics(): Promise<void>;
  dismissToast(id: number): void;
  dismissConnectError(): void;
  clearTraffic(): void;
}

const Ctx = createContext<DeviceState | null>(null);

export function useDevice(): DeviceState {
  const v = useContext(Ctx);
  if (!v) throw new Error("useDevice outside DeviceProvider");
  return v;
}

const STATUS_POLL_MS = 1_500;

function makeTransport(kind: TransportKind, pick: PickDevice): WrenTransport {
  if (desktop && kind !== "mock") return new NativeTransport(kind, pick);
  switch (kind) {
    case "hid":
      return new WebHidTransport();
    case "ble":
      return new WebBleTransport();
    case "mock":
      return new MockWrenTransport({ latencyMs: 6, dongle: new URLSearchParams(location.search).get("mock") !== "left" });
  }
}

/** The user backed out of the browser's device picker — not a failure worth dwelling on. */
function isPickerDismissed(e: unknown): boolean {
  return e instanceof NoDeviceSelectedError || (e instanceof DOMException && e.name === "NotFoundError");
}

function errorText(e: unknown): string {
  if (e instanceof RpcRemoteError) return `Keyboard rejected ${e.request}: ${e.error}`;
  if (e instanceof DOMException && e.name === "NotFoundError") return "No device selected.";
  if (e instanceof Error) return e.message;
  return String(e);
}

// Older keyboards may not recognize a newer request. Other failures still matter.
async function optionalRead<T>(request: Promise<T>): Promise<T | null> {
  try {
    return await request;
  } catch (e) {
    if (e instanceof RpcRemoteError && (e.error === "CodecError" || e.error === "Unsupported")) return null;
    throw e;
  }
}

async function loadConfig(client: WrenClient, onProgress: (p: number) => void): Promise<DeviceConfig> {
  const info = await client.deviceInfo();
  const total = info.layer_count + info.hold_tap_profile_count + info.combo_count + 4;
  let done = 0;
  const tick = () => onProgress(++done / total);
  const layers: Action[][] = [];
  for (let l = 0; l < info.layer_count; l++) {
    layers.push(await client.layer(l));
    tick();
  }
  const profiles: HoldTapProfile[] = [];
  for (let i = 0; i < info.hold_tap_profile_count; i++) {
    profiles.push(await client.holdTapProfile(i));
    tick();
  }
  const combos: ComboDef[] = [];
  for (let i = 0; i < info.combo_count; i++) {
    combos.push(await client.combo(i));
    tick();
  }
  const power = await client.powerPolicy();
  tick();
  const components = await optionalRead(client.components());
  tick();
  const donglePower = components?.local === "Dongle" ? await optionalRead(client.donglePower()) : null;
  tick();
  const display = await optionalRead(client.display());
  tick();
  return { info, layers, profiles, combos, power, donglePower, local: components?.local ?? null, display };
}

export function DeviceProvider({ children }: { children: ReactNode }) {
  const [picker, setPicker] = useState<Picker | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const [progress, setProgress] = useState(0);
  const [connection, setConnection] = useState<ConnectionInfo | null>(null);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [config, setConfig] = useState<DeviceConfig | null>(null);
  const [status, setStatus] = useState<DeviceStatus | null>(null);
  const [diagnostics, setDiagnostics] = useState<DiagnosticsState>(NO_DIAGNOSTICS);
  const diagnosticsInFlight = useRef(false);
  const [traffic, setTraffic] = useState<TrafficEvent[]>([]);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [busy, setBusy] = useState(false);
  const clientRef = useRef<WrenClient | null>(null);
  const unsubs = useRef<(() => void)[]>([]);
  const toastId = useRef(0);

  const toast = useCallback((tone: Toast["tone"], text: string) => {
    const id = ++toastId.current;
    setToasts((t) => [...t.slice(-3), { id, tone, text }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), tone === "error" ? 6_000 : 3_000);
  }, []);

  const reset = useCallback(() => {
    for (const u of unsubs.current) u();
    unsubs.current = [];
    clientRef.current = null;
    setPhase("idle");
    setConnection(null);
    setConfig(null);
    setStatus(null);
    setDiagnostics(NO_DIAGNOSTICS);
    diagnosticsInFlight.current = false;
    setProgress(0);
  }, []);

  const refreshStatus = useCallback(async () => {
    const c = clientRef.current;
    if (!c) return;
    try {
      const status = await c.status();
      // A reply that lands after a disconnect or reconnect belongs to a dead link.
      if (clientRef.current === c) setStatus(status);
    } catch {
      /* transient — next poll retries */
    }
  }, []);

  const refreshDiagnostics = useCallback(async () => {
    const c = clientRef.current;
    if (!c || diagnosticsInFlight.current) return;
    diagnosticsInFlight.current = true;
    setDiagnostics((d) => ({ ...d, busy: true }));
    // A reply that lands after a disconnect or reconnect belongs to a dead link.
    const stillCurrent = () => clientRef.current === c;
    try {
      const snapshot = await c.getDiagnostics();
      // Firmware with link diagnostics may still predate reconnect timing.
      const reconnect = snapshot ? await c.getReconnectDiagnostics() : null;
      if (!stillCurrent()) return;
      setDiagnostics(
        snapshot
          ? { snapshot, reconnect, supported: true, capturedAt: Date.now(), busy: false, error: null }
          : { ...NO_DIAGNOSTICS, supported: false },
      );
    } catch (e) {
      if (!stillCurrent()) return;
      setDiagnostics((d) => ({ ...d, busy: false, error: errorText(e) }));
    } finally {
      if (stillCurrent()) diagnosticsInFlight.current = false;
    }
  }, []);

  const connect = useCallback(
    async (kind: TransportKind) => {
      if (clientRef.current) await clientRef.current.transport.disconnect().catch(() => undefined);
      reset();
      setConnectError(null);
      const transport = makeTransport(kind, (choices) => new Promise((resolve) => {
        setPicker({ choices, select: (device) => { setPicker(null); resolve(device); } });
      }));
      setPhase("connecting");
      try {
        const info = await transport.connect();
        const client = new WrenClient(transport);
        clientRef.current = client;
        unsubs.current.push(
          transport.onTraffic((e) => setTraffic((t) => [...t.slice(-199), e])),
          transport.onDisconnect((reason) => {
            toast("error", reason);
            reset();
          }),
        );
        setConnection(info);
        setPhase("loading");
        const cfg = await loadConfig(client, setProgress);
        setConfig(cfg);
        setStatus(await client.status());
        setPhase("ready");
        toast("success", `Connected to ${info.name}`);
      } catch (e) {
        await transport.disconnect().catch(() => undefined);
        reset();
        // Connection failures often need a trip to system settings, so they stay on
        // the welcome screen instead of flashing past as a toast.
        if (isPickerDismissed(e)) toast("error", errorText(e));
        else setConnectError(errorText(e));
      }
    },
    [reset, toast],
  );

  const disconnect = useCallback(async () => {
    const c = clientRef.current;
    reset();
    await c?.transport.disconnect().catch(() => undefined);
  }, [reset]);

  useEffect(() => {
    if (phase !== "ready") return;
    return startPolling(refreshStatus, STATUS_POLL_MS);
  }, [phase, refreshStatus]);

  /** Runs an RPC mutation with error reporting; returns success. */
  const mutate = useCallback(
    async (fn: (c: WrenClient) => Promise<void>, onOk?: () => void): Promise<boolean> => {
      const c = clientRef.current;
      if (!c) return false;
      try {
        await fn(c);
        onOk?.();
        void refreshStatus();
        return true;
      } catch (e) {
        toast("error", errorText(e));
        return false;
      }
    },
    [refreshStatus, toast],
  );

  const setKey = useCallback(
    (layer: number, index: number, action: Action) =>
      mutate(
        (c) => c.setKey(layer, index, action),
        () =>
          setConfig((cfg) => {
            if (!cfg) return cfg;
            const layers = cfg.layers.map((l, i) => (i === layer ? l.map((a, j) => (j === index ? action : a)) : l));
            return { ...cfg, layers };
          }),
      ),
    [mutate],
  );

  const setProfile = useCallback(
    (p: HoldTapProfile) =>
      mutate(
        (c) => c.setHoldTapProfile(p),
        () => setConfig((cfg) => cfg && { ...cfg, profiles: cfg.profiles.map((x) => (x.id === p.id ? p : x)) }),
      ),
    [mutate],
  );

  const setCombo = useCallback(
    (combo: ComboDef) =>
      mutate(
        (c) => c.setCombo(combo),
        () => setConfig((cfg) => cfg && { ...cfg, combos: cfg.combos.map((x) => (x.id === combo.id ? combo : x)) }),
      ),
    [mutate],
  );

  const setDonglePower = useCallback(
    (p: DonglePower) => mutate((c) => c.setDonglePower(p), () => setConfig((cfg) => cfg && { ...cfg, donglePower: p })),
    [mutate],
  );

  const setPower = useCallback(
    (p: PowerPolicy) => mutate((c) => c.setPowerPolicy(p), () => setConfig((cfg) => cfg && { ...cfg, power: p })),
    [mutate],
  );

  const refreshDisplay = useCallback(async () => {
    const c = clientRef.current;
    if (!c) return;
    try {
      const display = await optionalRead(c.display());
      if (clientRef.current !== c) return;
      // Refocusing with unchanged settings should not restart a running preview.
      setConfig((cfg) => !cfg || JSON.stringify(cfg.display) === JSON.stringify(display) ? cfg : { ...cfg, display });
    } catch (e) {
      if (clientRef.current === c) toast("error", errorText(e));
    }
  }, [toast]);

  const setDisplay = useCallback(
    (base: DisplaySettings, draft: DisplaySettings) => mutate(async (c) => {
      // A hold on the dongle may have changed the design since the tab opened.
      const display = await c.display();
      const settings = mergeDisplay(base, draft, display.settings);
      await c.setDisplay(settings);
      if (clientRef.current === c) setConfig((cfg) => cfg && { ...cfg, display: { ...display, settings } });
    }),
    [mutate],
  );

  const setOutputMode = useCallback(
    async (m: OutputMode) => {
      await mutate((c) => c.setOutputMode(m));
    },
    [mutate],
  );

  const withBusy = useCallback(async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } finally {
      setBusy(false);
    }
  }, []);

  const save = useCallback(
    () =>
      withBusy(async () => {
        if (await mutate((c) => c.saveConfig())) toast("success", "Configuration saved to flash");
      }),
    [mutate, toast, withBusy],
  );

  const refresh = useCallback(
    () =>
      withBusy(async () => {
        const c = clientRef.current;
        if (!c) return;
        try {
          setConfig(await loadConfig(c, () => undefined));
          setStatus(await c.status());
        } catch (e) {
          toast("error", errorText(e));
        }
      }),
    [toast, withBusy],
  );

  const resetDefaults = useCallback(
    () =>
      withBusy(async () => {
        const c = clientRef.current;
        if (!c) return;
        if (await mutate((cl) => cl.resetDefaults())) {
          setConfig(await loadConfig(c, () => undefined));
          toast("success", "Factory Corne defaults restored");
        }
      }),
    [mutate, toast, withBusy],
  );

  const readComponents = useCallback(async (): Promise<Components | null> => {
    try {
      return (await clientRef.current?.components()) ?? null;
    } catch (e) {
      toast("error", errorText(e));
      return null;
    }
  }, [toast]);

  const enterBootloader = useCallback(
    async (component: Component, local: boolean) => {
      // Rebooting the board we talk to ends in a disconnect, which reports itself.
      if ((await mutate((c) => c.enterBootloader(component))) && !local) {
        toast("success", `${component} half is rebooting into its bootloader`);
      }
    },
    [mutate, toast],
  );

  const layerNames = useMemo(
    () => Array.from({ length: config?.info.layer_count ?? 3 }, (_, i) =>
      config?.display?.screens ? config.display.settings.layer_names[i] || `L${i}` : CORNE_LAYER_NAMES[i] ?? `Layer ${i}`,
    ),
    [config?.info.layer_count, config?.display],
  );
  const profileNames = useMemo(
    () =>
      Array.from({ length: config?.info.hold_tap_profile_count ?? 2 }, (_, i) =>
        i === HML_PROFILE_ID ? "hml" : i === HMR_PROFILE_ID ? "hmr" : `ht${i}`,
      ),
    [config?.info.hold_tap_profile_count],
  );

  const value: DeviceState = {
    phase,
    progress,
    picker,
    connection,
    connectError,
    config,
    status,
    diagnostics,
    traffic,
    toasts,
    busy,
    layerNames,
    profileNames,
    connect,
    disconnect,
    setKey,
    setProfile,
    setCombo,
    setPower,
    setDonglePower,
    refreshDisplay,
    setDisplay,
    setOutputMode,
    save,
    resetDefaults,
    readComponents,
    enterBootloader,
    refresh,
    refreshDiagnostics,
    dismissToast: (id) => setToasts((t) => t.filter((x) => x.id !== id)),
    dismissConnectError: () => setConnectError(null),
    clearTraffic: () => setTraffic([]),
  };

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
