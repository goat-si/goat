// Remote machines' cards and thread views in the HostClient store (L1 S2): machine-scoped keys, remote history
// paging and subscription failures (split out of client.test.ts to keep it under the file-size ratchet).
import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";
import { line } from "./fakeHost.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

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
const subscribes = (t: ScriptedTransport) => t.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread");

describe("remote machines' cards and thread views", () => {
  it("sends the typed PR checkout command with its idempotency key", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const result = client.gitPreparePullRequestThread({ cwd: "/repo", reference: "7", mode: "worktree" }, "checkout-key");
    const frame = transport.sent.at(-1);
    expect(frame).toMatchObject({ type: "git_prepare_pull_request_thread", cwd: "/repo", reference: "7", mode: "worktree", clientRequestId: "checkout-key" });
    if (!frame || !("reqId" in frame)) throw new Error("missing request id");
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
    expect((await result).ok).toBe(true);
  });
  it("sends typed PR read commands as reads", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const base = { cwd: "/repo", pullRequest: { host: "github.com", repository: "a/b", number: 1 } };
    for (const [method, type, extra] of [["pullRequestTimeline", "pull_request_timeline", {}], ["pullRequestDiff", "pull_request_diff", {}], ["pullRequestDiffFileContents", "pull_request_diff_file_contents", { changeType: "change", oldPath: "a", newPath: "a" }], ["pullRequestLinkedThreads", "pull_request_linked_threads", {}]] as const) {
      const read = (client as unknown as Record<string, (input: unknown) => Promise<unknown>>)[method]!({ ...base, ...extra });
      const frame = transport.sent.at(-1)!;
      expect(frame).toMatchObject({ type, ...base, ...extra });
      if (!("reqId" in frame)) throw new Error("missing request id");
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      await read;
    }
  });
  it("sends typed pull request writes with their request key", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const call = client.pullRequestComment({ cwd: "/repo", pullRequest: { host: "github.com", repository: "a/b", number: 1 }, input: { body: "hello" } }, "key");
    const frame = transport.sent.at(-1)!;
    expect(frame).toMatchObject({ type: "pull_request_comment", clientRequestId: "key", input: { body: "hello" } });
    if (!("reqId" in frame)) throw new Error("missing request id");
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
    await call;
  });
  it("keeps same-id cards and subscriptions on different machines separate", () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
      transport.open();
      const cardsSub = transport.sent.find(f => f.type === "subscribe_cards")!;
      if (cardsSub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      const card = demoWorld().threads["t-main"]!.card;
      const machine = { nodeId: "peer-a", name: "Peer A" };
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, machine, title: "Remote" } });
      vi.advanceTimersByTime(150);
      const key = `:remote:${JSON.stringify([machine.nodeId, card.id])}`;
      expect(client.getSnapshot().state.cards[card.id]?.title).toBe(card.title);
      expect(client.getSnapshot().state.cards[key]?.title).toBe("Remote");
      const unwatchLocal = client.watchThread(card.id);
      const unwatchRemote = client.watchThread(key);
      const [local, remote] = subscribes(transport).slice(-2);
      expect(local).toMatchObject({ threadId: card.id });
      expect(remote).toMatchObject({ threadId: card.id, machine });
      transport.emit({ type: "thread_caught_up", subId: remote!.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 1 } });
      expect(client.getSnapshot().state.threads[key]?.caughtUp).toBe(true);
      expect(client.getSnapshot().state.threads[card.id]?.caughtUp).toBe(false);
      transport.emit({ type: "card_removed", subId: cardsSub.subId, threadId: card.id, machine, cardSeq: card.cardSeq + 1 });
      vi.advanceTimersByTime(150);
      expect(client.getSnapshot().state.cards[key]).toBeUndefined();
      expect(client.getSnapshot().state.cards[card.id]).toBeDefined();
      unwatchLocal(); unwatchRemote();
    } finally {
      vi.useRealTimers();
    }
  });

  it("routes remote history and reports subscription failures until retry", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const cardsSub = transport.sent.find(f => f.type === "subscribe_cards")!;
    if (cardsSub.type !== "subscribe_cards") throw new Error("missing cards subscription");
    const card = demoWorld().threads["t-main"]!.card;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    const key = `:remote:${JSON.stringify([machine.nodeId, card.id])}`;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, machine } });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    client.getSnapshot();
    const stop = client.watchThread(key);
    const first = subscribes(transport).at(-1)!;
    transport.emit({ type: "error", subId: first.subId, code: "unavailable", message: "Peer offline" });
    expect(client.getSnapshot().state.threads[key]?.subscriptionError).toBe("Peer offline");
    client.retryThreadView(key);
    const retry = subscribes(transport).at(-1)!;
    expect(retry.subId).not.toBe(first.subId);
    expect(retry).toMatchObject({ threadId: card.id, machine, after: null });
    transport.emit({ type: "thread_caught_up", subId: first.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 1 } });
    expect(client.getSnapshot().state.threads[key]?.caughtUp).toBe(false);
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [], openRequests: [] };
    transport.emit({ type: "thread_event", subId: retry.subId, threadId: card.id, machine, line: { v: 1, seq: 10, at: "2026-11-30T00:00:00Z", type: "checkpoint", card, fold } });
    client.readOlder(key);
    const older = transport.sent.at(-1)!;
    expect(older).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (older.type !== "read_page") throw new Error("missing older request");
    transport.emit({ type: "error", reqId: older.reqId, code: "unavailable", message: "History unavailable" });
    expect(client.getSnapshot().state.threads[key]?.pageError).toBe("History unavailable");
    client.readOlder(key);
    const olderRetry = transport.sent.at(-1)!;
    expect(olderRetry).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (olderRetry.type !== "read_page") throw new Error("missing older retry");
    transport.emit({ type: "page", reqId: olderRetry.reqId, threadId: card.id, machine, lines: [], hasMore: false });
    expect(client.getSnapshot().state.threads[key]).toMatchObject({ pageError: null, hasOlder: false });
    const page = client.readAgentHistoryPage(key, 10);
    const request = transport.sent.at(-1)!;
    expect(request).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (request.type !== "read_page") throw new Error("missing page request");
    transport.emit({ type: "error", reqId: request.reqId, code: "unavailable", message: "Peer offline" });
    await expect(page.promise).rejects.toThrow("Peer offline");
    transport.emit({ type: "error", subId: retry.subId, code: "unavailable", message: "Peer offline" });
    stop();
    const stopAgain = client.watchThread(key);
    const reopened = subscribes(transport).at(-1)!;
    expect(client.getSnapshot().state.threads[key]?.subscriptionError).toBeNull();
    transport.emit({ type: "thread_caught_up", subId: reopened.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 10 } });
    expect(client.getSnapshot().state.threads[key]).toMatchObject({ caughtUp: true, subscriptionError: null });
    stopAgain();
  });

  // A remote thread replays 450-765 lines over the Pen relay (docs/lanes/remote-open-latency.md). One frame per line
  // meant one store update and one re-render of the open thread per line; batches (up to 128 lines) cut that ~100x.
  it("asks for replay batches and applies a batch as one store update", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const cardsSub = transport.sent.find(f => f.type === "subscribe_cards")!;
    if (cardsSub.type !== "subscribe_cards") throw new Error("missing cards subscription");
    const card = demoWorld().threads["t-main"]!.card;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    const key = `:remote:${JSON.stringify([machine.nodeId, card.id])}`;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, machine } });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    client.getSnapshot();
    const stop = client.watchThread(key);
    const sub = subscribes(transport).at(-1)!;
    expect(sub).toMatchObject({ threadId: card.id, machine, acceptBatches: true });
    const at = "2026-12-04T10:00:00Z";
    const lines = [
      line(1, at, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "hi", clientRequestId: "req-1" } as never),
      line(2, at, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null } as never),
      line(3, at, { type: "run.finished", runId: "run-1", outcome: "completed" } as never),
    ];
    let updates = 0;
    const off = client.subscribe(() => { updates += 1; });
    transport.emit({ type: "thread_event_batch", subId: sub.subId, threadId: card.id, machine, lines });
    expect(updates).toBe(1);
    expect(client.getSnapshot().state.threads[key]?.lines.map((l) => l.seq)).toEqual([1, 2, 3]);
    off();
    stop();
  });
});
