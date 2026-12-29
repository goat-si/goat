import { describe, expect, it, vi } from "vitest";
import { connectClient, ScriptedTransport } from "./__tests__/clientFixtures.ts";

describe("fork command results", () => {
  it("accepts a fork result after the normal command deadline without resending", async () => {
    vi.useFakeTimers();
    try {
      const { transport, client } = connectClient(new ScriptedTransport());
      const result = client.command({ type: "fork_thread", threadId: "source", runId: "run" }, "fork-key");
      const frame = transport.firstFrame("fork_thread");
      await vi.advanceTimersByTimeAsync(121_000);
      let settled = false;
      void result.then(() => { settled = true; });
      transport.emit({ type: "command_result", reqId: "unrelated", ok: true, value: { threadId: "other-child" } });
      await Promise.resolve();
      expect(settled).toBe(false);
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "child" } });
      expect(await result).toMatchObject({ ok: true, value: { threadId: "child" } });
      expect(transport.sentFrames("fork_thread")).toEqual([expect.objectContaining({ clientRequestId: "fork-key" })]);
      transport.close();
    } finally { vi.useRealTimers(); }
  });

  it("reports an unknown fork outcome on disconnect without resending", async () => {
    vi.useFakeTimers();
    try {
      const { transport, client } = connectClient(new ScriptedTransport());
      const result = client.command({ type: "fork_thread", threadId: "source" }, "fork-key");
      const frame = transport.firstFrame("fork_thread");
      await vi.advanceTimersByTimeAsync(121_000);
      transport.close();
      expect(await result).toMatchObject({ ok: false, error: { code: "unknown_outcome", reason: "disconnected" } });
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "late-child" } });
      expect(transport.sentFrames("fork_thread")).toHaveLength(1);
    } finally { vi.useRealTimers(); }
  });

});
