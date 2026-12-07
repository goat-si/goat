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
    expect(retry.error?.message).toContain("Check the sidebar");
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
      // A remounted consumer uses the same client. A different draft can start, but
      // neither its pending nor successful result clears the original reservation.
      const other = client.startThread({ ...body, text: "changed" });
      const starts = transport.sent.filter(f => f.type === "start_thread");
      expect(starts).toHaveLength(2);
      const otherSent = starts[1];
      if (!otherSent || otherSent.type !== "start_thread") throw new Error("missing second start");
      expect(otherSent.clientRequestId).not.toBe(sent.clientRequestId);
      expect(client.isStartPending()).toBe(true);
      const duplicate = client.startThread({ ...body, text: "changed" });
      expect(transport.sent.filter(f => f.type === "start_thread")).toHaveLength(2);
      const blocked = await client.startThread(body);
      expect(blocked).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
      expect(blocked.error?.message).toContain(sent.clientRequestId);
      transport.emit({ type: "command_result", reqId: otherSent.reqId, ok: true });
      expect(await other).toMatchObject({ ok: true });
      expect(await duplicate).toMatchObject({ ok: true });
      const retry = await client.startThread(body);
      expect(retry.error?.message).toContain(sent.clientRequestId);
      expect(transport.sent.filter(f => f.type === "start_thread")).toHaveLength(2);
      transport.close();
    } finally { vi.useRealTimers(); }
  });

  it("retains each uncertain draft when a later start also disconnects", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const firstBody = { type: "start_thread" as const, kind: "user" as const, text: "first" };
    const secondBody = { ...firstBody, text: "second" };
    transport.open();
    const first = client.startThread(firstBody);
    const firstSent = transport.sent.find(f => f.type === "start_thread");
    if (!firstSent || firstSent.type !== "start_thread") throw new Error("missing first start");
    transport.close();
    await first;
    transport.open();
    const second = client.startThread(secondBody);
    const starts = transport.sent.filter(f => f.type === "start_thread");
    expect(starts).toHaveLength(2);
    const secondSent = starts[1];
    if (!secondSent || secondSent.type !== "start_thread") throw new Error("missing second start");
    transport.close();
    await second;
    transport.open();
    expect((await client.startThread(firstBody)).error?.message).toContain(firstSent.clientRequestId);
    expect((await client.startThread(secondBody)).error?.message).toContain(secondSent.clientRequestId);
    expect(transport.sent.filter(f => f.type === "start_thread")).toHaveLength(2);
    transport.close();
  });

  it.each([
    { type: "git_run_action" as const, cwd: "/repo", action: "commit" as const, threadId: "t1" },
    { type: "git_run_action" as const, cwd: "/repo", action: "push" as const, threadId: "t1" },
    { type: "remove_worktree" as const, path: "/repo/tree" },
    { type: "delete_thread" as const, threadId: "t1" },
  ])("keeps $type pending until a late result arrives", async (body) => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      let settled = false;
      const result = client.command(body, "action-key").then((value) => { settled = true; return value; });
      const request = transport.sent.find((frame) => frame.type === body.type);
      if (!request || !("reqId" in request)) throw new Error("no action request");
      expect(request).toMatchObject({ clientRequestId: "action-key" });
      await vi.advanceTimersByTimeAsync(16_000);
      expect(settled).toBe(false);
      transport.emit({ type: "command_result", reqId: request.reqId, ok: true });
      expect(await result).toMatchObject({ ok: true });
      transport.close();
    } finally { vi.useRealTimers(); }
  });

  it.each(["git", "worktree", "delete"] as const)("coalesces a pending %s action and fails closed after disconnect", async (kind) => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const send = () => kind === "git"
      ? client.gitRunAction({ cwd: "/repo", action: "push", threadId: "t1" })
      : kind === "worktree" ? client.removeWorktree({ path: "/repo/tree" }) : client.deleteThread("t1");
    const first = send();
    const second = send();
    const type = kind === "git" ? "git_run_action" : kind === "worktree" ? "remove_worktree" : "delete_thread";
    const requests = () => transport.sent.filter((frame) => frame.type === type);
    expect(requests()).toHaveLength(1);
    transport.close();
    expect(await first).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
    expect(await second).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
    transport.open();
    expect(await send()).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
    expect(requests()).toHaveLength(1);
    transport.close();
  });

  it("keeps a worktree cleanup confirm pending for the whole run, and allows it again after a lost connection", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      let settled = false;
      const input = { previewId: "preview-1", response: "confirm" as const };
      const first = client.respondWorktreeCleanupPreview(input).then((value) => { settled = true; return value; });
      const confirms = () => transport.sent.filter((frame) => frame.type === "respond_worktree_cleanup_preview" && frame.response === "confirm");
      await vi.advanceTimersByTimeAsync(16_000);
      expect(settled).toBe(false);
      const request = confirms()[0];
      if (!request || !("reqId" in request)) throw new Error("no confirm request");
      transport.emit({ type: "command_result", reqId: request.reqId, ok: true });
      expect(await first).toMatchObject({ ok: true });
      // A connection lost mid-run leaves the outcome unknown, and the person can still confirm the same preview later.
      const lost = client.respondWorktreeCleanupPreview(input);
      transport.close();
      expect(await lost).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
      transport.open();
      void client.respondWorktreeCleanupPreview(input);
      expect(confirms()).toHaveLength(3);
      // "seen" is quick and keeps the ordinary bound.
      const seen = client.respondWorktreeCleanupPreview({ previewId: "preview-1", response: "seen" });
      await vi.advanceTimersByTimeAsync(16_000);
      expect(await seen).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
      transport.close();
    } finally { vi.useRealTimers(); }
  });

  it("sends a new action once the previous identical one has answered", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const first = client.gitRunAction({ cwd: "/repo", action: "push", threadId: "t1" });
    const sent = transport.sent.filter((frame) => frame.type === "git_run_action");
    const request = sent[0];
    if (!request || !("reqId" in request)) throw new Error("missing request");
    transport.emit({ type: "command_result", reqId: request.reqId, ok: true });
    expect(await first).toMatchObject({ ok: true });
    void client.gitRunAction({ cwd: "/repo", action: "push", threadId: "t1" });
    const again = transport.sent.filter((frame) => frame.type === "git_run_action");
    expect(again).toHaveLength(2);
    expect(again[1]).not.toMatchObject({ clientRequestId: request.clientRequestId });
    transport.close();
  });

});
