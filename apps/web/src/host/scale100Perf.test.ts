// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { apply, deriveThread, emptyState, emptyThread, type HostState } from "./store.ts";
import { HostClient } from "./client.ts";
import { localStorageCache } from "./client/cache.ts";
import { type CacheStorage, CLOSED_THREADS_KEPT } from "@goat2/client";
import { blankCard, item, line } from "./fakeHost.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.state = "closed"; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const memoryStorage = () => {
  let entries: import("./outbox.ts").OutboxEntry[] = [];
  return { load: () => entries, save: (next: import("./outbox.ts").OutboxEntry[]) => { entries = next; } };
};

const card = (id: string, cardSeq: number, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, `2026-12-01T00:00:${String(cardSeq % 60).padStart(2, "0")}Z`, {
    botId: null,
    parent: null,
    model: "m",
    cwd: "/tmp",
  }),
  cardSeq,
  ...patch,
});

describe("100-machine host/renderer perf defenses", () => {
  it("bounds live ThreadView.lines on checkpoint arrival and marks hasOlder", () => {
    let s: HostState = { ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } };
    const fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed" as const,
      counters: { inputs: 1, runs: 1, items: 1 },
      queuedInputs: [],
      openRequests: [],
    };
    for (let seq = 1; seq <= 1700; seq++) {
      const l = seq % 400 === 0
        ? line(seq, "2026-12-01T00:00:00Z", { type: "checkpoint", card: card("t", 1), fold })
        : line(seq, "2026-12-01T00:00:00Z", { type: "run.finished", runId: `r-${seq}`, outcome: "completed" });
      s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: l }).state;
    }
    expect(s.threads.t!.lines.length).toBeLessThanOrEqual(1500);
    expect(s.threads.t!.hasOlder).toBe(true);
    expect(s.threads.t!.lines.at(-1)!.seq).toBe(1700);
  });

  it("preserves activeRunId and openRequests during a single long run (>3,100 lines without an internal checkpoint)", () => {
    let s: HostState = { ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } };
    const fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed" as const,
      counters: { inputs: 1, runs: 1, items: 1 },
      queuedInputs: [],
      openRequests: [],
    };
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(1, "2026-12-01T00:00:00Z", { type: "checkpoint", card: card("t", 1), fold }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(2, "2026-12-01T00:00:01Z", { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "go", clientRequestId: "c1" }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(3, "2026-12-01T00:00:02Z", { type: "run.started", runId: "R", inputIds: ["i1"], generation: 1, engineRef: null }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(4, "2026-12-01T00:00:03Z", { type: "request.opened", requestId: "ask1", runId: "R", itemId: null, kind: "approval", summary: "Proceed?" }) }).state;
    for (let seq = 5; seq <= 3105; seq++) {
      s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(seq, "2026-12-01T00:00:04Z", { type: "input.changed", inputId: `noop-${seq}`, text: "x" }) }).state;
    }
    const derived = deriveThread(s.threads.t);
    expect(derived.activeRunId).toBe("R");
    expect(derived.openRequests.map((r) => r.requestId)).toEqual(["ask1"]);
  });

  it("keeps the full latest turn (question + final assistant answer) when a >1,500-line run finishes with a checkpoint (G28)", () => {
    let s: HostState = { ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } };
    const fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed" as const,
      counters: { inputs: 1, runs: 1, items: 1 },
      queuedInputs: [],
      openRequests: [],
    };
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(1, "2026-12-01T00:00:00Z", { type: "checkpoint", card: card("t", 1), fold }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(2, "2026-12-01T00:00:01Z", { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "Build scale 100", clientRequestId: "c1" }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(3, "2026-12-01T00:00:02Z", { type: "run.started", runId: "R-long", inputIds: ["i1"], generation: 1, engineRef: null }) }).state;
    for (let seq = 4; seq <= 1603; seq++) {
      const l = seq % 2 === 0
        ? line(seq, "2026-12-01T00:00:03Z", { type: "item.completed", runId: "R-long", engineLocator: null, item: item("t", "R-long", `msg-${seq}`, "2026-12-01T00:00:03Z", { type: "assistant_message", messageId: `m-${seq}`, text: `step ${seq}`, streaming: false }) })
        : line(seq, "2026-12-01T00:00:03Z", { type: "input.changed", inputId: `noop-${seq}`, text: "x" });
      s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: l }).state;
    }
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(1604, "2026-12-01T00:00:04Z", { type: "item.completed", runId: "R-long", engineLocator: null, item: item("t", "R-long", "final-answer", "2026-12-01T00:00:04Z", { type: "assistant_message", messageId: "m-final", text: "Final answer!", streaming: false }) }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(1605, "2026-12-01T00:00:05Z", { type: "run.finished", runId: "R-long", outcome: "completed" }) }).state;
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(1606, "2026-12-01T00:00:06Z", { type: "checkpoint", card: card("t", 2), fold }) }).state;

    const derived = deriveThread(s.threads.t);
    expect(derived.entries.some((e) => e.kind === "user" && e.text === "Build scale 100")).toBe(true);
    expect(derived.entries.some((e) => e.kind === "bot" && e.text === "Final answer!")).toBe(true);
  });

  it("does not undo scroll-back pages when subsequent live events arrive", () => {
    let s: HostState = { ...emptyState(), cardsSubId: "c1", threads: { t: emptyThread("t", "s1") } };
    const fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed" as const,
      counters: { inputs: 1, runs: 1, items: 1 },
      queuedInputs: [],
      openRequests: [],
    };
    // Start at checkpoint seq 5001 and add 1,480 live lines (1,481 lines total).
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(5001, "2026-12-01T00:00:00Z", { type: "checkpoint", card: card("t", 1), fold }) }).state;
    for (let seq = 5002; seq <= 6481; seq++) {
      s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(seq, "2026-12-01T00:00:01Z", { type: "run.finished", runId: `r-${seq}`, outcome: "completed" }) }).state;
    }
    // User scrolls back and loads 50 older lines (4951..5000).
    s = { ...s, threads: { t: { ...s.threads.t!, pageReqId: "pg-1", hasOlder: true } } };
    const older = Array.from({ length: 50 }, (_, idx) =>
      line(4951 + idx, "2026-12-01T00:00:00Z", { type: "run.finished", runId: `old-${idx}`, outcome: "completed" }),
    );
    s = apply(s, { type: "page", reqId: "pg-1", threadId: "t", lines: older, hasMore: true }).state;
    expect(s.threads.t!.lines[0]!.seq).toBe(4951);
    expect(s.threads.t!.lines.length).toBe(1531);

    // Next live event must NOT trim away the older page the user just scrolled back to read.
    s = apply(s, { type: "thread_event", subId: "s1", threadId: "t", line: line(6482, "2026-12-01T00:00:02Z", { type: "run.finished", runId: "r-6482", outcome: "completed" }) }).state;
    expect(s.threads.t!.lines[0]!.seq).toBe(4951);
    expect(s.threads.t!.lines.length).toBe(1532);
  });

  it("caps saved cards and thread transcripts in saveCache() instead of serializing 400+ cards and 30+ watched threads", () => {
    const transport = new ScriptedTransport();
    let saved: Parameters<CacheStorage["save"]>[0] | null = null;
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: { load: () => null, save: (s) => { saved = s; } },
      demo: null,
    });
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    for (let i = 1; i <= 400; i++) {
      transport.emit({
        type: "card_changed",
        subId: sub.subId,
        card: card(`t-${i}`, i, {
          updatedAt: new Date(1_700_000_000_000 + i * 1000).toISOString(),
          ...(i === 1 ? { status: "needs_you", openAsks: 1 } : {}),
        }),
      });
    }
    const stops: Array<() => void> = [];
    for (let i = 1; i <= 20; i++) {
      stops.push(client.watchThread(`t-${i}`));
      const tSub = transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread").at(-1)!;
      transport.emit({ type: "thread_event", subId: tSub.subId, threadId: `t-${i}`, line: line(1, "2026-12-01T00:00:00Z", { type: "run.finished", runId: "r1", outcome: "completed" }) });
      transport.emit({ type: "thread_caught_up", subId: tSub.subId, threadId: `t-${i}`, cursor: { epoch: "e", seq: 1 } });
    }
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 400 } });

    expect(saved).not.toBeNull();
    expect(Object.keys(saved!.cards).length).toBeLessThanOrEqual(200);
    expect(saved!.cards["t-1"]).toBeDefined();
    expect(Object.keys(saved!.lines ?? {}).length).toBeLessThanOrEqual(CLOSED_THREADS_KEPT + 3);

    for (const stop of stops) stop();
    client.close();
  });

  // Fleet of 100 (docs/lanes/goat2_fleet_scale_100.md W5): with 400 cards, the 60 running ones (old by updatedAt) are
  // kept in the startup cache with waiting ones, so the first paint after a restart already shows the work in flight.
  it("keeps running cards in the 200-card startup cache even when 300 newer idle cards exist", () => {
    const transport = new ScriptedTransport();
    let saved: Parameters<CacheStorage["save"]>[0] | null = null;
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: { load: () => null, save: (s) => { saved = s; } },
      demo: null,
    });
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    for (let i = 1; i <= 400; i++) {
      transport.emit({
        type: "card_changed",
        subId: sub.subId,
        card: card("t-" + i, i, {
          updatedAt: new Date(1_700_000_000_000 + i * 1000).toISOString(),
          ...(i <= 60 ? { status: "running" } : {}),
        }),
      });
    }
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 400 } });
    expect(saved).not.toBeNull();
    for (let i = 1; i <= 60; i++) expect(saved!.cards["t-" + i], "running t-" + i).toBeDefined();
    client.close();
  });

  // Light check P2: waiting cards keep their place ahead of running ones when both overflow the cache.
  it("keeps all waiting cards ahead of 250 newer running cards in the startup cache", () => {
    const transport = new ScriptedTransport();
    let saved: Parameters<CacheStorage["save"]>[0] | null = null;
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: { load: () => null, save: (s) => { saved = s; } },
      demo: null,
    });
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    for (let i = 1; i <= 300; i++) {
      transport.emit({
        type: "card_changed",
        subId: sub.subId,
        card: card("t-" + i, i, {
          updatedAt: new Date(1_700_000_000_000 + i * 1000).toISOString(),
          ...(i <= 50 ? { status: "needs_you", openAsks: 1 } : { status: "running" }),
        }),
      });
    }
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 300 } });
    for (let i = 1; i <= 50; i++) expect(saved!.cards["t-" + i], "waiting t-" + i).toBeDefined();
    expect(Object.keys(saved!.cards)).toHaveLength(200);
    client.close();
  });

  it("debounces localStorageCache writes across bursty caught_up saves", () => {
    vi.useFakeTimers();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    setItem.mockClear();
    const cache = localStorageCache("goat2.scale100.test");
    for (let i = 0; i < 15; i++) {
      cache.save({ cards: { [`t-${i}`]: card(`t-${i}`, i) }, bots: {} });
    }
    expect(setItem).toHaveBeenCalledTimes(0);
    vi.advanceTimersByTime(2500);
    expect(setItem).toHaveBeenCalledTimes(1);
    setItem.mockRestore();
    vi.useRealTimers();
  });
});
