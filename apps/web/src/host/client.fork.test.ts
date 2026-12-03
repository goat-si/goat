import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

describe("fork command results", () => {
  class ScriptedTransport implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
  }

  it("accepts a fork result after the normal command deadline without resending", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      const result = client.command({ type: "fork_thread", threadId: "source", runId: "run" }, "fork-key");
      const frame = transport.sent.find((f) => f.type === "fork_thread")!;
      if (frame.type !== "fork_thread") throw new Error("expected fork_thread");
      await vi.advanceTimersByTimeAsync(121_000);
      let settled = false;
      void result.then(() => { settled = true; });
      transport.emit({ type: "command_result", reqId: "unrelated", ok: true, value: { threadId: "other-child" } });
      await Promise.resolve();
      expect(settled).toBe(false);
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "child" } });
      expect(await result).toMatchObject({ ok: true, value: { threadId: "child" } });
      expect(transport.sent.filter((f) => f.type === "fork_thread")).toEqual([expect.objectContaining({ clientRequestId: "fork-key" })]);
      transport.close();
    } finally { vi.useRealTimers(); }
  });

  it("reports an unknown fork outcome on disconnect without resending", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      const result = client.command({ type: "fork_thread", threadId: "source" }, "fork-key");
      const frame = transport.sent.find((f) => f.type === "fork_thread")!;
      if (frame.type !== "fork_thread") throw new Error("expected fork_thread");
      await vi.advanceTimersByTimeAsync(121_000);
      transport.close();
      expect(await result).toMatchObject({ ok: false, error: { code: "unknown_outcome", reason: "disconnected" } });
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "late-child" } });
      expect(transport.sent.filter((f) => f.type === "fork_thread")).toHaveLength(1);
    } finally { vi.useRealTimers(); }
  });

});
