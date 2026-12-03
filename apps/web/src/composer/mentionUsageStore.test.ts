// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetMentionUsageStoreForTests,
  getAllMentionUsage,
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
  vi.restoreAllMocks();
});

describe("mentionUsageStore multi-tab localStorage merge", () => {
  it("preserves picks and query latches written by a competing tab instead of overwriting from stale memoryCache", () => {
    const t0 = 1_760_000_000_000;
    // Tab A writes file:a.ts and caches in memoryCache.
    recordMentionPick("file:a.ts", "alpha", t0);
    expect(getMentionUsage("file:a.ts")?.pickTimestamps).toEqual([t0]);

    // Simulate competing Tab B writing file:b.ts + a newer pick for file:a.ts directly to localStorage.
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

    const all = getAllMentionUsage();
    expect(all["file:a.ts"]?.pickTimestamps).toEqual([t0, t0 + 2000]);
    expect(all["file:a.ts"]?.latches?.other?.updatedAt).toBe(t0 + 2000);
    expect(all["file:b.ts"]?.pickTimestamps).toEqual([t0 + 1000]);
    expect(all["file:b.ts"]?.latches?.beta?.u).toBe(1);
    expect(all["file:c.ts"]?.pickTimestamps).toEqual([t0 + 3000]);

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
    const persisted = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(Object.keys(persisted).sort()).toEqual(["file:local.ts", "file:remote.ts"]);
  });
});
