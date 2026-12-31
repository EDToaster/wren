import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startPolling } from "./poll";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("startPolling", () => {
  it("waits for a slow run to settle before scheduling the next", async () => {
    let running = 0;
    let maxRunning = 0;
    let runs = 0;
    const stop = startPolling(async () => {
      runs++;
      running++;
      maxRunning = Math.max(maxRunning, running);
      // Slower than the period, like a status request waiting out its timeout.
      await new Promise((resolve) => setTimeout(resolve, 2_000));
      running--;
    }, 1_500);

    await vi.advanceTimersByTimeAsync(1_499);
    expect(runs).toBe(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(runs).toBe(1);
    // A fixed interval would have started a second run at 3 s.
    await vi.advanceTimersByTimeAsync(1_500);
    expect(runs).toBe(1);
    // The first run settles at 3.5 s and the next starts 1.5 s later, at 5 s.
    await vi.advanceTimersByTimeAsync(2_000);
    expect(runs).toBe(2);
    expect(maxRunning).toBe(1);
    stop();
  });

  it("keeps polling after a run rejects", async () => {
    let runs = 0;
    const stop = startPolling(() => {
      runs++;
      return Promise.reject(new Error("timed out"));
    }, 100);
    await vi.advanceTimersByTimeAsync(350);
    expect(runs).toBe(3);
    stop();
  });

  it("schedules nothing after stop, even when a run is in flight", async () => {
    let runs = 0;
    let finish!: () => void;
    const stop = startPolling(
      () =>
        new Promise<void>((resolve) => {
          runs++;
          finish = resolve;
        }),
      100,
    );
    await vi.advanceTimersByTimeAsync(100);
    expect(runs).toBe(1);
    stop();
    finish();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(runs).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("stops before the first run", async () => {
    const task = vi.fn(() => Promise.resolve());
    const stop = startPolling(task, 100);
    stop();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(task).not.toHaveBeenCalled();
  });
});
