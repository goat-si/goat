import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

describe("late mutation results", () => {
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

  it("keeps a start pending past 15 seconds and accepts its late result", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      let settled = false;
      const result = client.command({ type: "start_thread", kind: "user", cwd: "/repo", workspaceStrategy: { type: "worktree", baseRef: "HEAD" } }, "start-key").then((r) => { settled = true; return r; });
      const request = transport.sent.find((f) => f.type === "start_thread");
      if (!request || request.type !== "start_thread") throw new Error("no start request");
      await vi.advanceTimersByTimeAsync(16_000);
      expect(settled).toBe(false);
      transport.emit({ type: "command_result", reqId: request.reqId, ok: true, value: { threadId: "late-thread" } });
      expect(await result).toMatchObject({ ok: true, value: { threadId: "late-thread" } });
      const cardSubscription = transport.sent.find((f) => f.type === "subscribe_cards");
      if (!cardSubscription || cardSubscription.type !== "subscribe_cards") throw new Error("no card subscription");
      const card = { ...demoWorld().threads["t-main"]!.card, id: "late-thread", title: "Created worktree" };
      transport.emit({ type: "card_changed", subId: cardSubscription.subId, card });
      transport.emit({ type: "cards_caught_up", subId: cardSubscription.subId, cursor: { epoch: "epoch", cardSeq: card.cardSeq } });
      await vi.advanceTimersByTimeAsync(100);
      expect(client.getSnapshot().state.cards["late-thread"]).toMatchObject({ title: "Created worktree" });
      transport.close();
    } finally {
      vi.useRealTimers();
    }
  });

  it("reports an unknown outcome if a pending start disconnects", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const result = client.command({ type: "start_thread", kind: "user" }, "start-key");
    transport.close();
    expect(await result).toMatchObject({ ok: false, error: { code: "unknown_outcome", reason: "disconnected" } });
  });

  it("holds one start across callers and refuses to resend after reconnect", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const body = { type: "start_thread" as const, kind: "user" as const, text: "first" };
    const first = client.startThread(body);
    expect(client.isStartPending()).toBe(true);
    const second = client.startThread(body);
    expect(transport.sent.filter(f => f.type === "start_thread")).toHaveLength(1);
    expect(await client.startThread({ ...body, text: "changed" })).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    const sent = transport.sent.find(f => f.type === "start_thread");
    if (!sent || sent.type !== "start_thread") throw new Error("missing start");
    transport.close();
    expect(await first).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    expect(await second).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    expect(await client.startThread(body)).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    transport.open();
    const retry = await client.startThread(body);
    const starts = transport.sent.filter(f => f.type === "start_thread");
    expect(starts).toHaveLength(1);
    expect(retry.error?.message).toContain(sent.clientRequestId);
    expect(retry.error?.message).toContain("reconcile manually");
    expect(client.isStartPending()).toBe(false);
    transport.close();
  });

  it("retains an unknown reservation after a refusal and beyond the host retention window", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      const body = { type: "start_thread" as const, kind: "user" as const, text: "first" };
      const first = client.startThread(body);
      const sent = transport.sent.find(f => f.type === "start_thread");
      if (!sent || sent.type !== "start_thread") throw new Error("missing start");
      transport.emit({ type: "command_result", reqId: sent.reqId, ok: false, error: { code: "unavailable", reason: "unknown_outcome", message: "unknown", retryable: true } });
      expect((await first).error?.message).toContain(sent.clientRequestId);
      await vi.advanceTimersByTimeAsync(31 * 60_000);
      // A remounted consumer uses the same client; neither the same nor a changed draft can clear the key.
      for (const next of [body, { ...body, text: "changed" }, body]) {
        const result = await client.startThread(next);
        expect(result).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
        expect(result.error?.message).toContain(sent.clientRequestId);
      }
      expect(transport.sent.filter(f => f.type === "start_thread")).toHaveLength(1);
      transport.close();
    } finally { vi.useRealTimers(); }
  });

});
