import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { decodeRpcRequest, encodeFrames, encodeRpcResponse, FrameReassembler, type FrameOptions } from "../../protocol";
import { RpcChannel } from "../channel";

// 4 payload bytes per packet, so a `Pong` with a large value spans packets.
const FRAME: FrameOptions = { packetSize: 8, pad: false };
const PONG = encodeRpcResponse({ kind: "Pong", value: 0xffff_ffff });

function setup() {
  const sent: Uint8Array[] = [];
  const channel = new RpcChannel(async (p) => void sent.push(p), FRAME, 1_000);
  const msgIdOf = (i: number) => sent[i]![0]!;
  return { channel, sent, msgIdOf };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("RpcChannel buffers", () => {
  it("drops a partly received response when its request times out", async () => {
    const { channel, sent, msgIdOf } = setup();
    expect(PONG.length).toBeGreaterThan(FRAME.packetSize - 4);
    const pending = channel.request({ kind: "Ping", value: 1 });
    const failed = expect(pending).rejects.toThrow(/timed out/);
    await vi.advanceTimersByTimeAsync(0);
    expect(sent).toHaveLength(1);
    const [first] = encodeFrames(msgIdOf(0), PONG, FRAME);
    channel.receive(first!);
    expect(channel.partialResponses).toBe(1);

    await vi.advanceTimersByTimeAsync(1_000);
    await failed;
    expect(channel.partialResponses).toBe(0);
  });

  it("never completes a new response with chunks left from a reused msg_id", async () => {
    const { channel, sent, msgIdOf } = setup();
    // Use up every msg_id once, leaving a partial response on the first.
    const first = channel.request({ kind: "Ping", value: 1 }, { timeoutMs: 1 });
    const firstFailed = expect(first).rejects.toThrow(/timed out/);
    await vi.advanceTimersByTimeAsync(0);
    const stale = encodeFrames(msgIdOf(0), PONG, FRAME);
    await vi.advanceTimersByTimeAsync(1);
    await firstFailed;
    for (let i = 1; i < 255; i++) {
      const p = channel.request({ kind: "Ping", value: i }, { timeoutMs: 1 });
      const done = expect(p).rejects.toThrow(/timed out/);
      await vi.advanceTimersByTimeAsync(2);
      await done;
    }
    // A late first chunk of the old response arrives after its request timed out.
    channel.receive(stale[0]!);

    const again = channel.request({ kind: "Ping", value: 2 });
    await vi.advanceTimersByTimeAsync(0);
    expect(msgIdOf(sent.length - 1)).toBe(msgIdOf(0));
    expect(decodeRpcRequest(sent.at(-1)!.subarray(4))).toEqual({ kind: "Ping", value: 2 });
    // Without the stale first chunk, the rest of a new response must not
    // complete a message: the stale chunk would answer with the old value.
    const fresh = encodeFrames(msgIdOf(0), encodeRpcResponse({ kind: "Pong", value: 0xffff_fffe }), FRAME);
    const outcome = again.then(
      (res) => res,
      (e: Error) => e.message,
    );
    for (const p of fresh.slice(1)) channel.receive(p);
    expect(channel.partialResponses).toBe(1);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(await outcome).toMatch(/timed out/);
    expect(channel.partialResponses).toBe(0);
  });
});

describe("FrameReassembler bounds", () => {
  it("keeps at most 16 incomplete messages, evicting the oldest", () => {
    const r = new FrameReassembler();
    const frames = (id: number) => encodeFrames(id, PONG, FRAME);
    for (let id = 1; id <= 40; id++) r.push(frames(id)[0]!);
    expect(r.pendingCount).toBe(16);
    // The newest still completes; the oldest is gone and needs a fresh start.
    for (const p of frames(40).slice(1, -1)) r.push(p);
    expect(r.push(frames(40).at(-1)!)?.payload).toEqual(PONG);
    for (const p of frames(1).slice(1)) expect(r.push(p)).toBeNull();
  });

  it("discards one message", () => {
    const r = new FrameReassembler();
    const a = encodeFrames(1, PONG, FRAME);
    r.push(a[0]!);
    r.discard(1);
    expect(r.pendingCount).toBe(0);
    for (const p of a.slice(1)) expect(r.push(p)).toBeNull();
  });
});
