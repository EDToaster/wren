import { describe, expect, it } from "vitest";
import { DEFAULT_POWER_POLICY, type LinkDiagnostics, type PowerPolicy } from "../protocol";
import { SAMPLE_DIAGNOSTICS } from "../protocol/__tests__/vectors";
import {
  DEFAULT_DAILY_PROFILE,
  DEFAULT_MODEL_INPUTS,
  NICE_NANO_V2_QUIESCENT_UA,
  applyDiagnostics,
  dayHours,
  enableTier,
  estimateBattery,
  estimateFromResidency,
  estimateStates,
  linkCurrentUa,
  txCurrentMa,
  type PowerModelInputs,
  type StateEstimate,
} from "./powerModel";

/** The 2 s / 15 s / 1 h tiers `tools/wren-sim` models, not the factory policy. */
const policy: PowerPolicy = { ...DEFAULT_POWER_POLICY, short_idle_ms: 2_000, deep_idle_ms: 15_000, sleep_timeout_ms: 3_600_000 };
const inputs = (patch: Partial<PowerModelInputs> = {}): PowerModelInputs => ({ ...DEFAULT_MODEL_INPUTS, ...patch });
const byState = (rows: StateEstimate[]) => Object.fromEntries(rows.map((r) => [r.state, r])) as Record<StateEstimate["state"], StateEstimate>;

/** The workday `tools/wren-sim` integrates: 63 min of typing in 12 s bursts, one per minute. */
const SIM_WORKDAY = { typingHours: 1.05, idleHours: 4.2, pauseSeconds: 48 };

describe("radio calibration", () => {
  it("uses the nRF52840 DC/DC 3 V TX currents and interpolates the unlisted levels", () => {
    expect(txCurrentMa(0)).toBe(4.8);
    expect(txCurrentMa(-4)).toBe(3.1);
    expect(txCurrentMa(8)).toBe(14.8);
    expect(txCurrentMa(-40)).toBe(2.3);
    // +2 dBm is not in the product specification: halfway between 0 and +4 dBm.
    expect(txCurrentMa(2)).toBe(7.2);
  });

  it("matches the wren-sim per-link formula", () => {
    // Host link, 7.5 ms × 31 attended spacing, 0 dBm, 1M, crystal: ZMK's 23 µA
    // reference plus 4.6 mA of window widening over (50 + 20) ppm.
    expect(linkCurrentUa({ role: "host", intervalMs: 232.5, txDbm: 0, txPhy: "Le1M", rxPhy: "Le1M", rcClock: false })).toBeCloseTo(23.322, 3);
    // Split central, 7.5 ms, −4 dBm, 2M: (3.675 − 0.752 + 0.044 × 8.3) µC per event.
    expect(linkCurrentUa({ role: "splitCentral", intervalMs: 7.5, txDbm: -4, txPhy: "Le2M", rxPhy: "Le2M", rcClock: false })).toBeCloseTo(438.427, 3);
    // Split peripheral, 7.5 ms × 16 × 5: (4.65 − 0.752 + 0.3652 + 5.2 × 600 × 40e-6) µC.
    expect(linkCurrentUa({ role: "splitPeripheral", intervalMs: 600, txDbm: -4, txPhy: "Le2M", rxPhy: "Le2M", rcClock: false })).toBeCloseTo(7.313, 3);
  });

  it("charges 2M and lower TX power less per event than the 1M 0 dBm reference", () => {
    const at = (txDbm: number, phy: "Le1M" | "Le2M") =>
      linkCurrentUa({ role: "splitCentral", intervalMs: 7.5, txDbm, txPhy: phy, rxPhy: phy, rcClock: false });
    expect(at(0, "Le1M")).toBeCloseTo(490, 6);
    expect(at(0, "Le2M")).toBeLessThan(at(0, "Le1M"));
    expect(at(-4, "Le2M")).toBeLessThan(at(0, "Le2M"));
    expect(at(8, "Le2M")).toBeGreaterThan(at(0, "Le2M"));
  });
});

describe("daily projection", () => {
  it("lands on the wren-sim BENCHMARK projections for the same workday", () => {
    const within = (actual: number, expected: number) => expect(Math.abs(actual - expected) / expected).toBeLessThan(0.05);
    // "macOS example": host grants 15 ms / latency 30.
    const mac = estimateBattery(policy, 110, SIM_WORKDAY, inputs());
    within(mac.central.boardUa, 76.6);
    within(mac.central.boardDays, 59.8);
    within(mac.central.socUa, 58.6);
    // "BlueZ example": host grants 7.5 ms / latency 30.
    const bluez = estimateBattery(policy, 110, SIM_WORKDAY, inputs({ host: { ...DEFAULT_MODEL_INPUTS.host, intervalMs: 7.5 } }));
    within(bluez.central.boardUa, 98.1);
    within(bluez.peripheral.boardUa, 32.7);
    within(bluez.peripheral.boardDays, 140.3);
    // LFRC builds.
    const rc = estimateBattery(policy, 110, SIM_WORKDAY, inputs({ rcClock: true, host: { ...DEFAULT_MODEL_INPUTS.host, intervalMs: 7.5 } }));
    within(rc.central.boardUa, 99.4);
    within(rc.peripheral.boardUa, 34.8);
  });

  it("divides the whole day across tiers and never sleeps with the timeout disabled", () => {
    const sum = (h: ReturnType<typeof dayHours>) => h.typing + h.activeTail + h.shortIdle + h.deepIdle + h.sleep;
    const h = dayHours(policy, DEFAULT_DAILY_PROFILE);
    expect(sum(h)).toBeCloseTo(24, 9);
    // 60 s pauses under 2 s / 15 s thresholds: 2 s Active, 13 s ShortIdle, 45 s DeepIdle.
    expect(h.activeTail).toBeCloseTo((5 * 2) / 60 + 4 / 3600, 9);
    expect(h.shortIdle).toBeCloseTo((5 * 13) / 60 + 26 / 3600, 9);
    // Each of the two absences also spends 2 s active and 13 s in short idle before deep idle.
    expect(h.sleep).toBeCloseTo(14, 9);

    const awake = dayHours({ ...policy, sleep_timeout_ms: 0 }, DEFAULT_DAILY_PROFILE);
    expect(awake.sleep).toBe(0);
    expect(sum(awake)).toBeCloseTo(24, 9);
    // A pause shorter than the short-idle threshold never leaves Active.
    expect(dayHours(policy, { typingHours: 23, idleHours: 1, pauseSeconds: 1 })).toMatchObject({ activeTail: 1, shortIdle: 0 });
  });

  it("restores a default time inside valid neighbours or makes room for it", () => {
    expect(enableTier({ ...policy, short_idle_ms: 0, deep_idle_ms: 1000 }, "short_idle_ms")).toEqual({ short_idle_ms: 900 });
    expect(enableTier({ ...policy, short_idle_ms: 20_000, deep_idle_ms: 0 }, "deep_idle_ms")).toEqual({ deep_idle_ms: DEFAULT_POWER_POLICY.deep_idle_ms });
    expect(enableTier({ ...policy, short_idle_ms: 400_000, deep_idle_ms: 0 }, "deep_idle_ms")).toEqual({ deep_idle_ms: 401_000 });
    expect(enableTier({ ...policy, short_idle_ms: 59_900, deep_idle_ms: 0, sleep_timeout_ms: 60_000 }, "deep_idle_ms"))
      .toEqual({ deep_idle_ms: 60_000, sleep_timeout_ms: 120_000 });
    expect(enableTier({ ...policy, sleep_timeout_ms: 0 }, "sleep_timeout_ms")).toEqual({ sleep_timeout_ms: DEFAULT_POWER_POLICY.sleep_timeout_ms });
    expect(enableTier({ ...policy, deep_idle_ms: 7_200_000, sleep_timeout_ms: 0 }, "sleep_timeout_ms")).toEqual({ sleep_timeout_ms: 7_260_000 });
  });

  it("skips disabled tiers during pauses and absences, including sleep directly from active", () => {
    const off = { ...policy, short_idle_ms: 0, deep_idle_ms: 0, sleep_timeout_ms: 0 };
    expect(dayHours(off, DEFAULT_DAILY_PROFILE)).toEqual({ typing: 3, activeTail: 21, shortIdle: 0, deepIdle: 0, sleep: 0 });
    expect(estimateStates(off).map((s) => s.state)).toEqual(["Active"]);
    const day = { typingHours: 0, idleHours: 24, pauseSeconds: 60 };
    expect(dayHours({ ...off, deep_idle_ms: 15_000 }, day)).toMatchObject({ activeTail: 6, shortIdle: 0, deepIdle: 18 });
    expect(dayHours({ ...off, short_idle_ms: 10_000 }, day)).toMatchObject({ activeTail: 4, shortIdle: 20, deepIdle: 0 });
    expect(dayHours({ ...off, sleep_timeout_ms: 30_000 }, day)).toMatchObject({ activeTail: 12, sleep: 12 });
  });

  it("models both halves as peripherals, without charging host events or multiplying the idle factor twice", () => {
    const row = byState(estimateStates(policy, inputs({ dongle: true }))).DeepIdle;
    expect(row.splitIntervalMs).toBe(7.5);
    expect(row.peripheralIntervalMs).toBe(600);
    expect(row.hostIntervalMs).toBeNull();
    expect(row.central).toEqual(row.peripheral);
  });

  it("reports board current as SoC plus regulator quiescent, and fewer days for it", () => {
    const b = estimateBattery(policy, 110, DEFAULT_DAILY_PROFILE, inputs());
    for (const side of [b.central, b.peripheral]) {
      expect(side.boardUa - side.socUa).toBeCloseTo(NICE_NANO_V2_QUIESCENT_UA, 9);
      expect(side.boardDays).toBeLessThan(side.socDays);
      expect(side.boardDays).toBeCloseTo((110 * 1000) / side.boardUa / 24, 9);
    }
    // In System OFF the regulator is nearly all of the draw.
    const sleep = byState(estimateStates(policy, inputs())).CoordinatedSleep;
    expect(sleep.central.boardUa).toBeCloseTo(19, 9);
  });

  it("projects longer life for the retuned 2 s / 15 s tiers than the old 5 s / 60 s", () => {
    const old = estimateBattery({ ...policy, short_idle_ms: 5_000, deep_idle_ms: 60_000 }, 110, DEFAULT_DAILY_PROFILE, inputs());
    const tuned = estimateBattery(policy, 110, DEFAULT_DAILY_PROFILE, inputs());
    expect(tuned.central.boardDays).toBeGreaterThan(old.central.boardDays);
    expect(tuned.peripheral.boardDays).toBeGreaterThan(old.peripheral.boardDays);
  });
});

describe("link parameters", () => {
  it("host latency 0 costs the left half in every idle tier and leaves the right half alone", () => {
    const granted = byState(estimateStates(policy, inputs()));
    const refused = byState(estimateStates(policy, inputs({ host: { ...DEFAULT_MODEL_INPUTS.host, latency: 0 } })));
    // 15 ms attended every event instead of every 31st.
    expect(refused.DeepIdle.central.socUa - granted.DeepIdle.central.socUa).toBeGreaterThan(300);
    expect(refused.ShortIdle.central.socUa).toBeGreaterThan(granted.ShortIdle.central.socUa);
    // Active already attends every event, so latency changes nothing there.
    expect(refused.Active.central.socUa).toBeCloseTo(granted.Active.central.socUa, 9);
    expect(refused.DeepIdle.peripheral.socUa).toBeCloseTo(granted.DeepIdle.peripheral.socUa, 9);
    expect(refused.DeepIdle.hostIntervalMs).toBe(15);
    expect(granted.DeepIdle.hostIntervalMs).toBe(465);
  });

  it("split peripheral latency cuts the right half and cannot help the left", () => {
    const split = (peripheralLatency: number) => byState(estimateStates(policy, inputs({ split: { ...DEFAULT_MODEL_INPUTS.split, peripheralLatency } })));
    const none = split(0);
    const four = split(4);
    for (const state of ["Active", "ShortIdle", "DeepIdle"] as const) {
      expect(four[state].peripheral.socUa).toBeLessThan(none[state].peripheral.socUa / 2);
      expect(four[state].central.socUa).toBeCloseTo(none[state].central.socUa, 9);
    }
    expect(four.DeepIdle.splitIntervalMs).toBe(120);
    expect(four.DeepIdle.peripheralIntervalMs).toBe(600);
  });

  it("an LFRC build draws more than a crystal build in every awake tier", () => {
    const xtal = byState(estimateStates(policy, inputs()));
    const rc = byState(estimateStates(policy, inputs({ rcClock: true })));
    for (const state of ["Active", "ShortIdle", "DeepIdle"] as const) {
      expect(rc[state].central.socUa).toBeGreaterThan(xtal[state].central.socUa);
      expect(rc[state].peripheral.socUa).toBeGreaterThan(xtal[state].peripheral.socUa);
    }
    // The LF clock is stopped in System OFF.
    expect(rc.CoordinatedSleep.central.socUa).toBe(xtal.CoordinatedSleep.central.socUa);
  });

  it("a USB-powered left half pays for no host link", () => {
    const ble = byState(estimateStates(policy, inputs()));
    const usb = byState(estimateStates(policy, inputs({ hostOverBle: false })));
    expect(usb.DeepIdle.central.socUa).toBeLessThan(ble.DeepIdle.central.socUa);
    expect(usb.DeepIdle.hostIntervalMs).toBeNull();
    expect(usb.DeepIdle.peripheral.socUa).toBe(ble.DeepIdle.peripheral.socUa);
  });
});

describe("applying live diagnostics", () => {
  it("keeps every assumption when there is no snapshot", () => {
    expect(applyDiagnostics(DEFAULT_MODEL_INPUTS, null)).toEqual({
      inputs: DEFAULT_MODEL_INPUTS,
      source: { host: "modeled", split: "modeled" },
    });
  });

  it("takes negotiated parameters from the active slot and the split link", () => {
    // Fixture: slot 1 is selected but only slot 0 is connected.
    const selected: LinkDiagnostics = { ...SAMPLE_DIAGNOSTICS, active_slot: 0 };
    const { inputs: m, source } = applyDiagnostics(DEFAULT_MODEL_INPUTS, selected);
    expect(source).toEqual({ host: "negotiated", split: "negotiated" });
    expect(m.host).toEqual({ intervalMs: 15, latency: 30, txPhy: "Le2M", rxPhy: "Le1M" });
    // The firmware on this link asked for no split peripheral latency.
    expect(m.split).toEqual({ intervalMs: 7.5, peripheralLatency: 0, centralTxPhy: "Le1M", centralRxPhy: "Le2M" });
    expect(m.backgroundHosts).toEqual([]);
    // Assumptions the firmware does not report are left alone.
    expect(m.boardQuiescentUa).toBe(DEFAULT_MODEL_INPUTS.boardQuiescentUa);
  });

  it("keeps the assumption for a link that is down or reports no PHY", () => {
    const down = applyDiagnostics(DEFAULT_MODEL_INPUTS, SAMPLE_DIAGNOSTICS);
    expect(down.source.host).toBe("modeled");
    expect(down.inputs.host).toEqual(DEFAULT_MODEL_INPUTS.host);

    const noPhy: LinkDiagnostics = {
      ...SAMPLE_DIAGNOSTICS,
      split: { ...SAMPLE_DIAGNOSTICS.split, connected: false },
      active_slot: 0,
      hosts: SAMPLE_DIAGNOSTICS.hosts.map((h, i) => (i === 0 ? { ...h, tx_phy: "Unknown", rx_phy: "Unknown" } : h)),
    };
    const applied = applyDiagnostics(DEFAULT_MODEL_INPUTS, noPhy);
    expect(applied.source).toEqual({ host: "negotiated", split: "modeled" });
    expect(applied.inputs.host).toMatchObject({ intervalMs: 15, txPhy: "Le1M", rxPhy: "Le1M" });
    expect(applied.inputs.split).toEqual(DEFAULT_MODEL_INPUTS.split);
  });

  it("charges every other connected host to the left half in all awake tiers", () => {
    const second = { ...SAMPLE_DIAGNOSTICS.hosts[0]!, conn_interval_us: 30_000, peripheral_latency: 0 };
    const two: LinkDiagnostics = { ...SAMPLE_DIAGNOSTICS, active_slot: 0, hosts: [SAMPLE_DIAGNOSTICS.hosts[0]!, second, SAMPLE_DIAGNOSTICS.hosts[2]!, SAMPLE_DIAGNOSTICS.hosts[3]!] };
    const one: LinkDiagnostics = { ...SAMPLE_DIAGNOSTICS, active_slot: 0 };
    const withTwo = applyDiagnostics(DEFAULT_MODEL_INPUTS, two).inputs;
    expect(withTwo.backgroundHosts).toEqual([{ intervalMs: 30, latency: 0, txPhy: "Le2M", rxPhy: "Le1M" }]);
    const a = byState(estimateStates(policy, withTwo));
    const b = byState(estimateStates(policy, applyDiagnostics(DEFAULT_MODEL_INPUTS, one).inputs));
    for (const state of ["Active", "ShortIdle", "DeepIdle"] as const) {
      expect(a[state].central.socUa - b[state].central.socUa).toBeGreaterThan(150);
      expect(a[state].peripheral.socUa).toBe(b[state].peripheral.socUa);
    }
  });
});

describe("measured residency", () => {
  it("weights modeled tier currents by the time the firmware counted", () => {
    const m = inputs();
    const rows = byState(estimateStates(policy, m));
    expect(estimateFromResidency(policy, m, { active_ms: 0, short_idle_ms: 0, deep_idle_ms: 0 })).toBeNull();
    const deepOnly = estimateFromResidency(policy, m, { active_ms: 0, short_idle_ms: 0, deep_idle_ms: 60_000 })!;
    expect(deepOnly.central).toEqual(rows.DeepIdle.central);
    const mixed = estimateFromResidency(policy, m, { active_ms: 1_000, short_idle_ms: 1_000, deep_idle_ms: 2_000 })!;
    expect(mixed.totalMs).toBe(4_000);
    expect(mixed.peripheral.socUa).toBeCloseTo(
      (rows.Active.peripheral.socUa + rows.ShortIdle.peripheral.socUa + 2 * rows.DeepIdle.peripheral.socUa) / 4,
      9,
    );
    expect(mixed.peripheral.boardUa - mixed.peripheral.socUa).toBeCloseTo(NICE_NANO_V2_QUIESCENT_UA, 9);
  });
});
