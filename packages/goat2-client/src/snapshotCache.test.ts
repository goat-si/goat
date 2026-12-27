import type { ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { StoragePort } from "./ports.ts";
import {
  CACHE_THREADS_MAX,
  SNAPSHOT_CACHE_LAZY_MS,
  addCardWatcher,
  buildSnapshotCachePayload,
  createSnapshotCacheStore,
  markCardWatchers,
  shouldWakeAllCardWatchers,
  stageCardWrite,
  utf8ByteLength,
  type CardWatchChanges,
  type CardWatchClock,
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

  it("writes at once when the idle port has nothing to offer, and on flush", () => {
    const { ports, advance } = fakePorts();
    const mem = memoryStorage();
    let flush: (() => void) | null = null;
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 50, storage: () => mem.port, timers: ports, idle: { request: () => null, cancel: () => {} }, bindFlush: (f) => { flush = f; return true; } });
    store.save(1);
    advance(50);
    expect(store.load()).toBe(1);
    store.save(2);
    flush!();
    expect(store.load()).toBe(2);
    advance(50);
    expect(mem.writes).toHaveLength(2);
  });

  it("keeps trying to bind the flush until the platform can", () => {
    const { ports } = fakePorts();
    const tries: boolean[] = [];
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => memoryStorage().port, timers: ports, bindFlush: () => { tries.push(tries.length > 0); return tries.length > 1; } });
    store.save(1);
    store.save(2);
    store.save(3);
    expect(tries).toEqual([false, true]);
  });

  it("writes synchronously without a debounce window", () => {
    const { ports } = fakePorts();
    const mem = memoryStorage();
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 0, storage: () => mem.port, timers: ports });
    store.save(7);
    expect(store.load()).toBe(7);
  });

  it("builds a lazy save once per window however often it is asked for", () => {
    const { ports, advance } = fakePorts();
    const mem = memoryStorage();
    let builds = 0;
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => mem.port, timers: ports });
    const steps = (SNAPSHOT_CACHE_LAZY_MS * 2) / 100;
    for (let n = 0; n < steps; n++) {
      store.saveLazily(() => { builds++; return n; });
      advance(100);
    }
    expect(builds).toBe(2);
    expect(mem.writes).toHaveLength(2);
    expect(store.load()).toBe(steps - 1);
  });

  it("keeps the stored copy when a lazy save has nothing whole to write, and holds no timer after it", () => {
    const { ports, advance, timers } = fakePorts();
    const mem = memoryStorage();
    mem.data.set("k", "1");
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => mem.port, timers: ports });
    store.saveLazily(() => null);
    advance(SNAPSHOT_CACHE_LAZY_MS);
    expect(store.load()).toBe(1);
    expect(timers.size).toBe(0);
    store.saveLazily(() => 2);
    advance(SNAPSHOT_CACHE_LAZY_MS);
    expect(store.load()).toBe(2);
    // A direct save still waiting is written when the newer lazy one has nothing.
    store.save(3);
    store.saveLazily(() => null);
    store.flush();
    expect(store.load()).toBe(3);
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

  it("writes a waiting lazy save on flush, drops it on clear and replaces it with a direct save", () => {
    const { ports, advance } = fakePorts();
    const mem = memoryStorage();
    const store = createSnapshotCacheStore<number, number, number>({ key: "k", debounceMs: 10, storage: () => mem.port, timers: ports });
    store.saveLazily(() => 1);
    store.flush();
    expect(store.load()).toBe(1);
    store.saveLazily(() => 2);
    store.clear();
    advance(SNAPSHOT_CACHE_LAZY_MS * 2);
    expect(store.load()).toBeNull();
    store.saveLazily(() => 3);
    store.save(4);
    advance(SNAPSHOT_CACHE_LAZY_MS * 2);
    expect(store.load()).toBe(4);
    expect(mem.writes).toHaveLength(2);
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
  it("keeps the newest thread transcripts, each cut to its last lines, with their replay rules", () => {
    const cards = { a: tc("a", "2026-01-01"), b: tc("b", "2026-01-03"), c: tc("c", "2026-01-02") };
    const threads = {
      a: { threadId: "a", lines: [1, 2, 3], replayRule: 1 },
      b: { threadId: "b", lines: [4, 5, 6, 7] },
      c: { threadId: "c", lines: [8], replayRule: 2 },
      e: { threadId: "e", lines: [] as number[] },
    };
    const bots = { bot: 1 };
    const { payload, sharesCards } = buildSnapshotCachePayload({ cards, bots, threads }, { cards: 10, threads: 2, lines: 2 });
    expect(sharesCards).toBe(true);
    expect(payload.cards).toBe(cards);
    expect(payload.bots).toBe(bots);
    expect(payload.lines).toEqual({ b: [6, 7], c: [8] });
    expect(payload.replayRules).toEqual({ c: 2 });
  });

  it("keeps the folded-turn digests that reach the cached lines (Perf-R6a)", () => {
    const cards = { a: tc("a", "2026-01-01") };
    const digest = (runId: string, fromSeq: number, toSeq: number) => ({ turnIndex: 0, runId, fromSeq, toSeq, omittedItems: 1, omittedBytes: 1 });
    const threads = { a: { threadId: "a", lines: [{ seq: 1 }, { seq: 9 }, { seq: 30 }], foldedTurns: [digest("r0", 2, 8), digest("r1", 10, 29)] } };
    const { payload } = buildSnapshotCachePayload({ cards, bots: {}, threads }, { cards: 10, threads: 2, lines: 2 });
    expect(payload.lines).toEqual({ a: [{ seq: 9 }, { seq: 30 }] });
    expect(payload.foldedTurns).toEqual({ a: [digest("r1", 10, 29)] });
  });

  it("caches a new, smaller card map when there are more cards than the limit", () => {
    const cards = { a: tc("a", "2026-01-01"), b: tc("b", "2026-01-03", "running"), c: tc("c", "2026-01-02") };
    const { payload, sharesCards } = buildSnapshotCachePayload({ cards, bots: {}, threads: {} }, { cards: 2, threads: 1, lines: 1 });
    expect(sharesCards).toBe(false);
    expect(Object.keys(payload.cards).sort()).toEqual(["b", "c"]);
  });
});

describe("stageCardWrite", () => {
  const live = tc("a", "t1", "running");

  it("ignores a write that changes nothing", () => {
    const published = { a: live };
    expect(stageCardWrite(null, published, true, "a", live)).toBeNull();
    expect(stageCardWrite(null, published, true, "missing", null)).toBeNull();
  });

  it("copies a published map that left the client and writes in place otherwise", () => {
    const published = { a: live };
    const next = tc("a", "t2", "running");
    const copied = stageCardWrite(null, published, true, "a", next)!;
    expect(copied.draft.cards).not.toBe(published);
    expect(published.a).toBe(live);
    const inPlace = stageCardWrite(null, published, false, "a", next)!;
    expect(inPlace.draft.cards).toBe(published);
    expect(inPlace.draft.orderChanged).toBe(false);
    expect([...inPlace.draft.ids]).toEqual(["a"]);
  });

  it("marks the order changed when a card arrives or leaves", () => {
    const added = stageCardWrite(null, {}, true, "a", live)!;
    expect(added.draft.orderChanged).toBe(true);
    const removed = stageCardWrite(null, { a: live }, true, "a", null)!;
    expect(removed.draft.orderChanged).toBe(true);
    expect(removed.draft.cards.a).toBeUndefined();
  });

  it("holds an ended card's cleanup for the publish and hands it back when the thread runs again in the same batch", () => {
    const ended = tc("a", "t2", "idle");
    const first = stageCardWrite(null, { a: live }, true, "a", ended)!;
    expect(first.draft.clearEnded.get("a")).toBe(ended);
    expect(first.reopened).toBeNull();
    const again = stageCardWrite(first.draft, { a: live }, true, "a", tc("a", "t3", "running"))!;
    expect(again.reopened).toBe(ended);
    expect(again.draft.clearEnded.size).toBe(0);
    const stillEnded = stageCardWrite(null, { a: ended }, true, "a", tc("a", "t4", "failed"))!;
    expect(stillEnded.draft.clearEnded.size).toBe(0);
  });
});

describe("card watchers", () => {
  const clock = (): CardWatchClock<number> => ({ watchers: new Set(), wakeAt: -Infinity });
  const seen = () => {
    const calls: Array<{ all: boolean; ids: string[] }> = [];
    return { calls, cb: (c: CardWatchChanges) => calls.push({ all: c.all, ids: [...c.ids].sort() }) };
  };

  it("takes a first look at once, then coalesces changes to one wake per interval with the ids that changed", () => {
    const f = fakePorts();
    const c = clock();
    const w = seen();
    addCardWatcher(c, w.cb, 250, f.ports);
    f.drain();
    expect(w.calls).toEqual([{ all: true, ids: [] }]);
    markCardWatchers(c, "x", f.ports);
    markCardWatchers(c, "y", f.ports);
    f.drain();
    expect(w.calls).toHaveLength(1);
    f.advance(250);
    expect(w.calls[1]).toEqual({ all: false, ids: ["x", "y"] });
    f.advance(1_000);
    markCardWatchers(c, null, f.ports);
    f.drain();
    expect(w.calls[2]).toEqual({ all: true, ids: [] });
  });

  it("wakes waiting watchers on the same interval together", () => {
    const f = fakePorts();
    const c = clock();
    const a = seen();
    const b = seen();
    addCardWatcher(c, a.cb, 250, f.ports);
    addCardWatcher(c, b.cb, 250, f.ports);
    f.drain();
    f.advance(100);
    markCardWatchers(c, "x", f.ports);
    f.advance(150);
    expect(a.calls).toHaveLength(2);
    expect(b.calls).toHaveLength(2);
    expect(f.timers.size).toBe(0);
  });

  it("never holds a wake longer than one interval when the wall clock steps back", () => {
    const f = fakePorts(10_000);
    const c = clock();
    const w = seen();
    addCardWatcher(c, w.cb, 250, f.ports);
    f.drain();
    f.setNow(0);
    markCardWatchers(c, "x", f.ports);
    f.advance(250);
    expect(w.calls).toHaveLength(2);
  });

  it("stops a watcher with its pending timer", () => {
    const f = fakePorts();
    const c = clock();
    const w = seen();
    const stop = addCardWatcher(c, w.cb, 250, f.ports);
    f.drain();
    markCardWatchers(c, "x", f.ports);
    stop();
    expect(f.timers.size).toBe(0);
    expect(c.watchers.size).toBe(0);
    f.advance(500);
    expect(w.calls).toHaveLength(1);
  });
});

describe("shouldWakeAllCardWatchers", () => {
  const state = { cards: {}, bots: {}, cardsCaughtUp: true, cardsSubId: "s", cardsResets: 0, machinesReplaying: undefined };
  const snap = { state, connection: "open", fromCache: false };

  it("wakes every watcher when anything besides a published card draft moved", () => {
    expect(shouldWakeAllCardWatchers(snap, snap, false)).toBe(false);
    expect(shouldWakeAllCardWatchers(snap, { ...snap, connection: "closed" }, false)).toBe(true);
    expect(shouldWakeAllCardWatchers(snap, { ...snap, state: { ...state, bots: {} } }, true)).toBe(true);
    expect(shouldWakeAllCardWatchers(snap, { ...snap, state: { ...state, cards: {} } }, false)).toBe(true);
  });

  it("leaves a published card draft to the wakes its cards already made", () => {
    expect(shouldWakeAllCardWatchers(snap, { ...snap, state: { ...state, cards: {} } }, true)).toBe(false);
  });
});

describe("snapshot cache size cap, dirty-skip, and lazy cadence (P0-1)", () => {
  it("uses 120s lazy save cadence and caps cached threads to at most 2", () => {
    expect(SNAPSHOT_CACHE_LAZY_MS).toBe(120_000);
    expect(CACHE_THREADS_MAX).toBe(2);
  });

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
});
