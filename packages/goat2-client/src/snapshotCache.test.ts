import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { hydrateCachedState } from "./cacheHydration.ts";
import { apply } from "./hostStore.ts";
import type { StoragePort } from "./ports.ts";
import {
  CACHE_THREADS_MAX,
  SNAPSHOT_CACHE_LAZY_MS,
  buildSnapshotCachePayload,
  buildSnapshotResumeQuery,
  createSnapshotCacheStore,
  utf8ByteLength,
  type CardWatchPorts,
} from "./snapshotCache.ts";

/** Hand-driven timers, microtasks and clock. */
function fakePorts(start = 1_000) {
  let now = start;
  let seq = 0;
  const timers = new Map<number, { at: number; run: () => void }>();
  const micro: Array<() => void> = [];
  const ports: CardWatchPorts<number> = {
    now: () => now,
    setTimeout: (run, ms) => { timers.set(++seq, { at: now + ms, run }); return seq; },
    clearTimeout: (id) => { timers.delete(id); },
    queueMicrotask: (run) => { micro.push(run); },
  };
  const drain = () => { while (micro.length) micro.shift()!(); };
  const advance = (ms: number) => {
    now += ms;
    for (;;) {
      const due = [...timers].filter(([, t]) => t.at <= now).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      timers.delete(due[0]);
      due[1].run();
      drain();
    }
  };
  return { ports, drain, advance, timers, setNow: (t: number) => { now = t; } };
}

function memoryStorage(faulty = false) {
  const data = new Map<string, string>();
  const writes: string[] = [];
  const port: StoragePort = {
    getItem: (k) => { if (faulty) throw new Error("blocked"); return data.get(k) ?? null; },
    setItem: (k, v) => { if (faulty) throw new Error("quota"); writes.push(k); data.set(k, v); },
    removeItem: (k) => { if (faulty) throw new Error("blocked"); data.delete(k); },
  };
  return { data, writes, port };
}

describe("createSnapshotCacheStore", () => {
  it("writes one debounced snapshot for a burst of saves, in an idle callback when there is one", () => {
    const { ports, advance, timers } = fakePorts();
    const mem = memoryStorage();
    const idle: Array<{ run: () => void; timeout: number }> = [];
    let binds = 0;
    const store = createSnapshotCacheStore<{ n: number }, number, number>({
      key: "k",
      debounceMs: 2_000,
      storage: () => mem.port,
      timers: ports,
      idle: { request: (run, timeout) => idle.push({ run, timeout }) - 1, cancel: () => {} },
      bindFlush: () => { binds++; return true; },
    });
    for (let n = 0; n < 5; n++) store.save({ n });
    expect(mem.writes).toEqual([]);
    expect(timers.size).toBe(1);
    advance(2_000);
    expect(idle).toHaveLength(1);
    expect(idle[0]!.timeout).toBe(1_000);
    idle[0]!.run();
    expect(mem.writes).toEqual(["k"]);
    expect(store.load()).toEqual({ n: 4 });
    expect(binds).toBe(1);
  });

  it("keeps the stored copy when a lazy build throws, and takes the next lazy save", () => {
    const { ports, advance, timers } = fakePorts();
    const mem = memoryStorage();
    mem.data.set("k", "1");
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => mem.port, timers: ports });
    store.saveLazily(() => { throw new Error("build"); });
    advance(SNAPSHOT_CACHE_LAZY_MS);
    expect(store.load()).toBe(1);
    expect(timers.size).toBe(0);
    store.saveLazily(() => 2);
    advance(SNAPSHOT_CACHE_LAZY_MS);
    expect(store.load()).toBe(2);
  });

  it("drops a pending write and the stored snapshot on clear", () => {
    const { ports, advance } = fakePorts();
    const mem = memoryStorage();
    mem.data.set("k", "1");
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => mem.port, timers: ports });
    store.save(2);
    store.clear();
    advance(100);
    expect(store.load()).toBeNull();
    expect(mem.writes).toEqual([]);
  });

  it("remembers a refusal beside the snapshot and reads back only known reasons", () => {
    const { ports } = fakePorts();
    const mem = memoryStorage();
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 0, storage: () => mem.port, timers: ports });
    store.setRefusal("permission");
    expect(mem.data.get("k.refused")).toBe("permission");
    expect(store.refusal()).toBe("permission");
    mem.data.set("k.refused", "nope");
    expect(store.refusal()).toBeNull();
    store.setRefusal(null);
    expect(mem.data.has("k.refused")).toBe(false);
  });

  it("never throws when the store is missing, blocked or holds no JSON", () => {
    const { ports } = fakePorts();
    const broken = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 0, storage: () => memoryStorage(true).port, timers: ports });
    expect(() => { broken.save(1); broken.setRefusal("authentication"); broken.clear(); }).not.toThrow();
    expect(broken.load()).toBeNull();
    expect(broken.refusal()).toBeNull();
    const missing = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 0, storage: () => { throw new Error("no store"); }, timers: ports });
    expect(missing.load()).toBeNull();
    const mem = memoryStorage();
    mem.data.set("k", "{nope");
    expect(createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 0, storage: () => mem.port, timers: ports }).load()).toBeNull();
  });
});

const tc = (id: string, updatedAt: string, status: ThreadCard["status"] = "idle") => ({ id, updatedAt, status }) as unknown as ThreadCard;

describe("buildSnapshotCachePayload", () => {
  it("keeps the folded-turn digests that reach the cached lines (Perf-R6a)", () => {
    const cards = { a: tc("a", "2026-01-01") };
    const digest = (runId: string, fromSeq: number, toSeq: number) => ({ turnIndex: 0, runId, fromSeq, toSeq, omittedItems: 1, omittedBytes: 1 });
    const threads = { a: { threadId: "a", lines: [{ seq: 1 }, { seq: 9 }, { seq: 30 }], foldedTurns: [digest("r0", 2, 8), digest("r1", 10, 29)] } };
    const { payload } = buildSnapshotCachePayload({ cards, bots: {}, threads }, { cards: 10, threads: 2, lines: 2 });
    expect(payload.lines).toEqual({ a: [{ seq: 9 }, { seq: 30 }] });
    expect(payload.foldedTurns).toEqual({ a: [digest("r1", 10, 29)] });
  });
});

describe("snapshot cache size cap, dirty-skip, and lazy cadence (P0-1)", () => {
  it("dirty-skips identical writes in createSnapshotCacheStore and re-writes after clear or change", () => {
    const { ports } = fakePorts();
    const mem = memoryStorage();
    const store = createSnapshotCacheStore<{ n: number }, number, number>({
      key: "k",
      debounceMs: 0,
      storage: () => mem.port,
      timers: ports,
    });
    store.save({ n: 1 });
    expect(mem.writes).toEqual(["k"]);
    store.save({ n: 1 });
    expect(mem.writes).toEqual(["k"]);
    store.save({ n: 2 });
    expect(mem.writes).toEqual(["k", "k"]);
    // A fresh store loading the same payload skips writing the identical copy back.
    const reloaded = createSnapshotCacheStore<{ n: number }, number, number>({
      key: "k",
      debounceMs: 0,
      storage: () => mem.port,
      timers: ports,
    });
    expect(reloaded.load()).toEqual({ n: 2 });
    reloaded.save({ n: 2 });
    expect(mem.writes).toEqual(["k", "k"]);
    // clear() resets the digest so writing the same value again succeeds.
    reloaded.clear();
    reloaded.save({ n: 2 });
    expect(mem.writes).toEqual(["k", "k", "k"]);
  });

  it("caps snapshot payload UTF-8 size <= 256 KB without mutating kept lines and keeps foldedTurns/replayRules consistent", () => {
    const cards = {
      a: tc("a", "2026-01-01"),
      b: tc("b", "2026-01-02"),
      c: tc("c", "2026-01-03"),
    };
    const bigBlob = "x".repeat(40_000);
    const keepLine = { seq: 10, type: "assistant_message", text: "clean tail" };
    const heavyLine = { seq: 5, type: "dynamic_tool", output: bigBlob };
    const threads = {
      a: { threadId: "a", lines: Array.from({ length: 10 }, (_, i) => ({ seq: i + 1, text: "y".repeat(20_000) })), replayRule: 1 },
      b: { threadId: "b", lines: [heavyLine, keepLine], replayRule: 2, foldedTurns: [{ turnIndex: 0, runId: "r0", fromSeq: 1, toSeq: 4, omittedItems: 1, omittedBytes: 10 }] },
      c: { threadId: "c", lines: Array.from({ length: 12 }, (_, i) => ({ seq: i + 1, text: "z".repeat(25_000) })), replayRule: 3 },
    };
    const { payload } = buildSnapshotCachePayload({ cards, bots: {}, threads }, { cards: 200, threads: CACHE_THREADS_MAX, lines: 60 });
    const bytes = utf8ByteLength(JSON.stringify(payload));
    expect(bytes).toBeLessThanOrEqual(256 * 1024);
    expect(Object.keys(payload.lines).length).toBeLessThanOrEqual(2);
    // Kept line must NOT be mutated or truncated; oversized heavyLine must be shed cleanly.
    expect(payload.lines.b).toEqual([keepLine]);
    expect(heavyLine.output).toBe(bigBlob);
    // Every key in replayRules/foldedTurns matches a kept thread in payload.lines.
    for (const id of Object.keys(payload.replayRules)) expect(payload.lines[id]).toBeDefined();
    for (const id of Object.keys(payload.foldedTurns)) expect(payload.lines[id]).toBeDefined();
  });

  it("persists (cardCursor, cardEventLogId) and per-thread eventLogId, hydrates them, and drops ghost turns on forced reset", () => {
    const cards = { a: { ...tc("a", "2026-01-01"), epoch: "ep-t" } as unknown as ThreadCard };
    const mkLine = (seq: number, runId: string) => ({ v: 1, seq, at: `2026-01-01T00:00:0${seq}Z`, type: "run.started", runId }) as unknown as LogLine;
    const threads = { a: { threadId: "a", lines: [mkLine(1, "r1"), mkLine(2, "r2"), mkLine(3, "ghost-run")], replayRule: 5, eventLogId: "0123456789abcdef" } };
    const { payload } = buildSnapshotCachePayload(
      { cards, bots: {}, threads, cardCursor: { epoch: "ep-1", cardSeq: 42 }, cardEventLogId: "0123456789abcdef" },
      { cards: 10, threads: 2, lines: 10 },
    );
    expect(payload.cardCursor).toEqual({ epoch: "ep-1", cardSeq: 42 });
    expect(payload.cardEventLogId).toBe("0123456789abcdef");
    expect(payload.threadEventLogIds).toEqual({ a: "0123456789abcdef" });
    expect(buildSnapshotResumeQuery({ sequence: 42, eventLogId: "0123456789abcdef" })).toEqual({ resumeFrom: "42", eventLogId: "0123456789abcdef" });
    expect(buildSnapshotResumeQuery({ sequence: 42, eventLogId: null })).toEqual({ resumeFrom: "42" });

    const { state: hydrated } = hydrateCachedState(payload, 2);
    expect(hydrated.cardEventLogId).toBe("0123456789abcdef");
    expect(hydrated.threads.a?.eventLogId).toBe("0123456789abcdef");
    expect(hydrated.threads.a?.lines).toHaveLength(3);

    const active = { ...hydrated, cardsSubId: "c-1", threads: { ...hydrated.threads, a: { ...hydrated.threads.a!, subId: "t-1" } } };
    const afterThreadReset = apply(active, { type: "thread_reset", subId: "t-1", threadId: "a", reason: "epoch_changed", epoch: "ep-t" }).state;
    expect(afterThreadReset.threads.a?.lines).toEqual([]);
    expect(afterThreadReset.threads.a?.cursor).toBeNull();
    expect(afterThreadReset.threads.a?.eventLogId).toBeUndefined();

    const afterThreadCaughtUp = apply(afterThreadReset, { type: "thread_caught_up", subId: "t-1", threadId: "a", cursor: { epoch: "ep-t", seq: 2 }, eventLogId: "fedcba9876543210" }).state;
    expect(afterThreadCaughtUp.threads.a?.eventLogId).toBe("fedcba9876543210");

    const afterCardsReset = apply(afterThreadCaughtUp, { type: "cards_reset", subId: "c-1", reason: "epoch_changed", epoch: "ep-2" }).state;
    expect(afterCardsReset.cardEventLogId).toBeNull();
    const afterCardsCaughtUp = apply(afterCardsReset, { type: "cards_caught_up", subId: "c-1", cursor: { epoch: "ep-2", cardSeq: 10 }, eventLogId: "fedcba9876543210" }).state;
    expect(afterCardsCaughtUp.cardEventLogId).toBe("fedcba9876543210");
  });
});
