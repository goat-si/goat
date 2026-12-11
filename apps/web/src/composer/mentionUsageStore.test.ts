// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetMentionUsageStoreForTests,
  getAllMentionUsage,
  flushMentionUsageWrites,
  getMentionUsage,
  recordMentionPick,
  subscribeMentionUsageStore,
} from "./mentionUsageStore.ts";

const STORAGE_KEY = "goat2.composer.mentionUsage.v1";

beforeEach(() => {
  __resetMentionUsageStoreForTests();
});

afterEach(() => {
  __resetMentionUsageStoreForTests();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("mentionUsageStore multi-tab localStorage merge", () => {
  it("preserves picks and query latches written by a competing tab instead of overwriting from stale memoryCache", () => {
    const t0 = 1_760_000_000_000;
    // Tab A writes file:a.ts and caches in memoryCache.
    recordMentionPick("file:a.ts", "alpha", t0);
    expect(getMentionUsage("file:a.ts")?.pickTimestamps).toEqual([t0]);

    // Simulate competing Tab B writing file:b.ts + a newer pick for file:a.ts directly to localStorage.
    // Writes are deferred, so flush before inspecting storage.
    flushMentionUsageWrites();
    const fromStorage = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    fromStorage["file:b.ts"] = {
      pickTimestamps: [t0 + 1000],
      lastUsedAt: t0 + 1000,
      latches: { beta: { u: 1, updatedAt: t0 + 1000 } },
    };
    fromStorage["file:a.ts"] = {
      pickTimestamps: [t0, t0 + 2000],
      lastUsedAt: t0 + 2000,
      latches: {
        alpha: { u: 1.9, updatedAt: t0 + 2000 },
        other: { u: 1, updatedAt: t0 + 2000 },
      },
    };
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(fromStorage));

    // Tab A now records a new pick for file:c.ts without having received a storage event first.
    recordMentionPick("file:c.ts", "gamma", t0 + 3000);

    // Reconcile deferred writes with the competing snapshot before inspecting it.
    flushMentionUsageWrites();
    const all = getAllMentionUsage();
    expect(all["file:a.ts"]?.pickTimestamps).toEqual([t0, t0 + 2000]);
    expect(all["file:a.ts"]?.latches?.other?.updatedAt).toBe(t0 + 2000);
    expect(all["file:b.ts"]?.pickTimestamps).toEqual([t0 + 1000]);
    expect(all["file:b.ts"]?.latches?.beta?.u).toBe(1);
    expect(all["file:c.ts"]?.pickTimestamps).toEqual([t0 + 3000]);

    // Writes are deferred by design.
    flushMentionUsageWrites();
    const persisted = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(Object.keys(persisted).sort()).toEqual(["file:a.ts", "file:b.ts", "file:c.ts"]);
  });

  it("refreshes subscribers when a storage event arrives from another tab", () => {
    const t0 = 1_760_000_000_000;
    const listener = vi.fn();
    const unsub = subscribeMentionUsageStore(listener);

    const payload = JSON.stringify({
      "skill:deploy": {
        pickTimestamps: [t0],
        lastUsedAt: t0,
        latches: { dep: { u: 1, updatedAt: t0 } },
      },
    });
    window.localStorage.setItem(STORAGE_KEY, payload);
    window.dispatchEvent(new StorageEvent("storage", { key: STORAGE_KEY, newValue: payload }));

    expect(listener).toHaveBeenCalledTimes(1);
    expect(getMentionUsage("skill:deploy")?.pickTimestamps).toEqual([t0]);
    unsub();
  });

  it("merges local in-memory picks when an external storage event arrives without erasing them", () => {
    const t0 = 1_760_000_000_000;
    recordMentionPick("file:local.ts", "loc", t0);
    // Simulate a competing tab writing only its own snapshot (which missed file:local.ts due to a race).
    const externalSnapshot = JSON.stringify({
      "file:remote.ts": {
        pickTimestamps: [t0 + 500],
        lastUsedAt: t0 + 500,
        latches: { rem: { u: 1, updatedAt: t0 + 500 } },
      },
    });
    window.localStorage.setItem(STORAGE_KEY, externalSnapshot);
    window.dispatchEvent(new StorageEvent("storage", { key: STORAGE_KEY, newValue: externalSnapshot }));

    expect(getMentionUsage("file:local.ts")?.pickTimestamps).toEqual([t0]);
    expect(getMentionUsage("file:remote.ts")?.pickTimestamps).toEqual([t0 + 500]);
    // Writes are deferred by design.
    flushMentionUsageWrites();
    const persisted = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(Object.keys(persisted).sort()).toEqual(["file:local.ts", "file:remote.ts"]);
  });

  it("a tab that only read the store never writes back when another tab prunes an entry", () => {
    const t0 = 1_760_000_000_000;
    const entry = (ts: number) => ({ pickTimestamps: [ts], lastUsedAt: ts, latches: {} });
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify({ "file:old.ts": entry(t0), "file:kept.ts": entry(t0 + 1) }));
    // This tab loads the store (memory cache now holds file:old.ts) but records nothing itself.
    __resetMentionUsageStoreForTests({ keepStorage: true });
    expect(Object.keys(getAllMentionUsage()).sort()).toEqual(["file:kept.ts", "file:old.ts"]);

    // Another tab prunes file:old.ts (LRU cap) and writes its merged snapshot.
    const pruned = JSON.stringify({ "file:kept.ts": entry(t0 + 1), "file:new.ts": entry(t0 + 2) });
    window.localStorage.setItem(STORAGE_KEY, pruned);
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    window.dispatchEvent(new StorageEvent("storage", { key: STORAGE_KEY, newValue: pruned }));

    expect(setItem).not.toHaveBeenCalled();
    expect(window.localStorage.getItem(STORAGE_KEY)).toBe(pruned);
    expect(Object.keys(getAllMentionUsage()).sort()).toEqual(["file:kept.ts", "file:new.ts"]);
  });

  it("a pick merges only this tab's own unconfirmed picks into fresh storage, never stale cached entries", () => {
    const t0 = 1_760_000_000_000;
    const entry = (ts: number) => ({ pickTimestamps: [ts], lastUsedAt: ts, latches: {} });
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify({ "file:old.ts": entry(t0) }));
    __resetMentionUsageStoreForTests({ keepStorage: true });
    expect(getMentionUsage("file:old.ts")).toBeDefined();

    // Another tab dropped file:old.ts; its storage event has not reached this tab yet.
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify({ "file:other.ts": entry(t0 + 1) }));
    recordMentionPick("file:mine.ts", "mine", t0 + 2);

    // Writes are deferred by design.
    flushMentionUsageWrites();
    const persisted = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(Object.keys(persisted).sort()).toEqual(["file:mine.ts", "file:other.ts"]);
  });

  it("a tab that picked an entry does not bring it back after another tab later prunes it", () => {
    vi.useFakeTimers();
    try {
      const t0 = 1_760_000_000_000;
      vi.setSystemTime(t0);
      const entry = (ts: number) => ({ pickTimestamps: [ts], lastUsedAt: ts, latches: {} });
      // This tab picks file:mine.ts; the other tab reads that write without writing anything back.
      recordMentionPick("file:mine.ts", "mine", t0);
      expect(getMentionUsage("file:mine.ts")).toBeDefined();

      // Writes are deferred; emulate the other tab reading the persisted pick.
      flushMentionUsageWrites();
      // Minutes later the other tab prunes file:mine.ts (LRU cap) and writes its snapshot.
      vi.setSystemTime(t0 + 5 * 60_000);
      const pruned = JSON.stringify({ "file:new.ts": entry(t0 + 5 * 60_000) });
      window.localStorage.setItem(STORAGE_KEY, pruned);
      const setItem = vi.spyOn(Storage.prototype, "setItem");
      window.dispatchEvent(new StorageEvent("storage", { key: STORAGE_KEY, newValue: pruned }));

      expect(setItem).not.toHaveBeenCalled();
      expect(window.localStorage.getItem(STORAGE_KEY)).toBe(pruned);
      expect(getMentionUsage("file:mine.ts")).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("deferred mention writes", () => {
  it("coalesces five picks while updating memory immediately", () => {
    vi.useFakeTimers();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const now = Date.now();
    for (let i = 0; i < 5; i++) recordMentionPick("item", "q", now + i);
    expect(getMentionUsage("item")?.pickTimestamps).toEqual([now, now + 1, now + 2, now + 3, now + 4]);
    expect(setItem).toHaveBeenCalledTimes(0);
    vi.advanceTimersByTime(1000);
    expect(setItem).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });
  it("flushes when the page becomes hidden", () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    recordMentionPick("mine", "q");
    expect(setItem).toHaveBeenCalledTimes(0);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(setItem).toHaveBeenCalledTimes(1);
  });
  it("flushes on pagehide", () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    recordMentionPick("mine", "q");
    expect(setItem).toHaveBeenCalledTimes(0);
    window.dispatchEvent(new Event("pagehide"));
    expect(setItem).toHaveBeenCalledTimes(1);
  });
});

describe("pending writes across tabs", () => {
  it("merges a storage event without losing or duplicating the pending pick", () => {
    const now = Date.now();
    recordMentionPick("local", "q", now);
    const external = JSON.stringify({ remote: { pickTimestamps: [now + 1], lastUsedAt: now + 1, latches: {} } });
    localStorage.setItem(STORAGE_KEY, external);
    window.dispatchEvent(new StorageEvent("storage", { key: STORAGE_KEY, newValue: external }));
    expect(getMentionUsage("local")?.pickTimestamps).toEqual([now]);
    flushMentionUsageWrites();
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(stored.local.pickTimestamps).toEqual([now]);
    expect(stored.remote.pickTimestamps).toEqual([now + 1]);
  });
});
