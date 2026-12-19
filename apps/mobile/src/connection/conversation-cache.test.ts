import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { HotShellKvStore } from "../persistence/hot-shell-store";
import {
  CONVERSATION_CACHE_INDEX_KEY,
  clearConversationCache,
  conversationCacheScope,
  createConversationCacheThreadPersistence,
  selectThreadPersistence,
  setLaunchConversationCache,
  type ConversationCacheNative,
  type ConversationCacheSave,
} from "./conversation-cache";

interface Baseline {
  readonly cursor: { readonly epoch: string; readonly seq: number };
  readonly state: { readonly threadId: string; readonly text: string };
}

const baseline = (threadId: string, seq: number, text = "hello"): Baseline => ({
  cursor: { epoch: "e1", seq },
  state: { threadId, text },
});

const codec = {
  encode: (value: Baseline) =>
    value.state.text === "huge" ? null : { text: JSON.stringify(value), bytes: JSON.stringify(value).length },
  decode: (text: string, threadId: string): Baseline | null => {
    try {
      const parsed = JSON.parse(text) as Baseline;
      return parsed.state?.threadId === threadId ? parsed : null;
    } catch {
      return null;
    }
  },
};

/** The native module over a map, with refusals and held writes on demand. */
function fakeNative() {
  const stored = new Map<string, { seq: number; payload: string }>();
  const saves: Array<string> = [];
  const refusals: Array<string> = [];
  const held: Array<() => void> = [];
  let hold = false;
  const native: ConversationCacheNative = {
    start: vi.fn(async () => ({})),
    loadBaseline: vi.fn(async (scope: string) => stored.get(scope) ?? null),
    saveBaseline: vi.fn(async (scope: string, seq: number, payload: string, essential: boolean) => {
      saves.push(scope + " " + seq + " " + (essential ? "essential" : "optional"));
      if (hold) await new Promise<void>((resolve) => held.push(resolve));
      const reason = refusals.shift();
      if (reason !== undefined) return { status: "deferred", reason } satisfies ConversationCacheSave;
      stored.set(scope, { seq, payload });
      return { status: "saved" } satisfies ConversationCacheSave;
    }),
    removeScopes: vi.fn(async (scopes: ReadonlyArray<string>) => {
      for (const scope of scopes) stored.delete(scope);
    }),
    listScopes: vi.fn(async () => [...stored.keys()]),
    clear: vi.fn(async () => {
      stored.clear();
    }),
  };
  return {
    native,
    stored,
    saves,
    refuseNext: (...reasons: Array<string>) => refusals.push(...reasons),
    holdSaves: (on: boolean) => {
      hold = on;
    },
    releaseOne: () => held.shift()?.(),
  };
}

function memoryKv(): HotShellKvStore {
  const values = new Map<string, string>();
  return {
    getStringSync: (key: string) => values.get(key) ?? null,
    setStringSync: (key: string, value: string) => void values.set(key, value),
    deleteKeySync: (key: string) => void values.delete(key),
    clearAllSync: () => values.clear(),
  } as unknown as HotShellKvStore;
}

function setup(options?: { readonly maxOrdinary?: number }) {
  const fake = fakeNative();
  let appState = "active";
  const errors: Array<string> = [];
  const kv = memoryKv();
  const cache = createConversationCacheThreadPersistence<Baseline>({
    native: fake.native,
    codec,
    kv,
    appState: () => appState,
    isBot: () => false,
    unknownBytes: 1024,
    ...(options?.maxOrdinary !== undefined
      ? { limits: { maxOrdinary: options.maxOrdinary, maxTotalBytes: 1 << 30 } }
      : {}),
    onError: (operation) => errors.push(operation),
  });
  return {
    ...fake,
    cache,
    kv,
    errors,
    setAppState: (state: string) => {
      appState = state;
    },
  };
}

const scope = conversationCacheScope;

describe("selecting the thread persistence", () => {
  it("keeps the KV path when the build has no native cache or it fails to load, and uses the cache when present", async () => {
    const create = vi.fn(() => "cache");
    await expect(
      selectThreadPersistence({ resolveNative: async () => null, kv: "kv", create }),
    ).resolves.toBe("kv");
    const partial = fakeNative().native;
    Reflect.deleteProperty(partial, "loadBaseline");
    await expect(
      selectThreadPersistence({ resolveNative: async () => partial, kv: "kv", create }),
    ).resolves.toBe("kv");
    const onError = vi.fn();
    await expect(
      selectThreadPersistence({
        resolveNative: async () => {
          throw new Error("no expo");
        },
        kv: "kv",
        create,
        onError,
      }),
    ).resolves.toBe("kv");
    expect(onError).toHaveBeenCalledTimes(1);
    expect(create).not.toHaveBeenCalled();
    const native = fakeNative().native;
    await expect(
      selectThreadPersistence({ resolveNative: async () => native, kv: "kv", create }),
    ).resolves.toBe("cache");
    expect(create).toHaveBeenCalledWith(native);
  });

  it("keeps the KV path when building the cache persistence throws", async () => {
    const onError = vi.fn();
    const native = fakeNative().native;
    await expect(
      selectThreadPersistence({
        resolveNative: async () => native,
        kv: "kv",
        create: () => {
          throw new Error("no index");
        },
        onError,
      }),
    ).resolves.toBe("kv");
    expect(onError).toHaveBeenCalledTimes(1);
  });
});

describe("the conversation cache as thread persistence", () => {
  it("joins the native lifecycle at once and keeps the cursor inside the baseline", () => {
    const { native, cache } = setup();
    expect(native.start).toHaveBeenCalledTimes(1);
    expect(cache.loadCursor("env", "t1")).toBeNull();
    cache.saveCursor("env", "t1", { epoch: "e1", seq: 3 });
    expect(native.saveBaseline).not.toHaveBeenCalled();
  });

  it("saves optional work while active, essential work otherwise, and loads what it saved", async () => {
    const { cache, saves, setAppState } = setup();
    await cache.saveBaseline("env", "t1", baseline("t1", 4));
    setAppState("inactive");
    await cache.saveBaseline("env", "t1", baseline("t1", 5, "flushed"));
    expect(saves).toEqual([scope("env", "t1") + " 4 optional", scope("env", "t1") + " 5 essential"]);
    setAppState("active");
    expect(await cache.loadBaseline("env", "t1")).toEqual(baseline("t1", 5, "flushed"));
    expect(cache.pendingCount()).toBe(0);
  });

  it("keeps a baseline refused in the background, serves it to a load, and writes it on the next flush", async () => {
    const { cache, native, stored, refuseNext, setAppState } = setup();
    setAppState("background");
    refuseNext("suspended");
    await cache.saveBaseline("env", "t1", baseline("t1", 7));
    expect(cache.pendingCount()).toBe(1);
    expect(stored.size).toBe(0);
    expect(await cache.loadBaseline("env", "t1")).toEqual(baseline("t1", 7));
    expect(native.loadBaseline).not.toHaveBeenCalled();
    setAppState("active");
    await cache.flushPending();
    expect(cache.pendingCount()).toBe(0);
    expect(stored.get(scope("env", "t1"))?.seq).toBe(7);
  });

  it("writes again at once when the refusal lands after the return, but waits out a resign", async () => {
    const { cache, saves, refuseNext } = setup();
    refuseNext("stale-generation");
    await cache.saveBaseline("env", "t1", baseline("t1", 2));
    expect(saves).toHaveLength(2);
    expect(cache.pendingCount()).toBe(0);
    refuseNext("paused");
    await cache.saveBaseline("env", "t1", baseline("t1", 3));
    expect(saves).toHaveLength(3);
    expect(cache.pendingCount()).toBe(1);
    await cache.flushPending();
    expect(cache.pendingCount()).toBe(0);
  });

  it("lets a newer save decide over an older one that was refused later", async () => {
    const { cache, stored, holdSaves, releaseOne, refuseNext } = setup();
    holdSaves(true);
    const older = cache.saveBaseline("env", "t1", baseline("t1", 1, "older"));
    const newer = cache.saveBaseline("env", "t1", baseline("t1", 2, "newer"));
    holdSaves(false);
    refuseNext("interrupted");
    releaseOne();
    await older;
    releaseOne();
    await newer;
    expect(cache.pendingCount()).toBe(0);
    expect(stored.get(scope("env", "t1"))?.seq).toBe(2);
  });

  it("removes the scope for no baseline, an oversized one, and an evicted thread", async () => {
    const { cache, native, stored } = setup({ maxOrdinary: 1 });
    await cache.saveBaseline("env", "t1", baseline("t1", 1));
    await cache.saveBaseline("env", "t1", null);
    expect(native.removeScopes).toHaveBeenLastCalledWith([scope("env", "t1")]);
    expect(stored.has(scope("env", "t1"))).toBe(false);

    await cache.saveBaseline("env", "t2", baseline("t2", 1, "huge"));
    expect(native.removeScopes).toHaveBeenLastCalledWith([scope("env", "t2")]);

    await cache.saveBaseline("env", "t3", baseline("t3", 1));
    await cache.saveBaseline("env", "t4", baseline("t4", 1));
    await vi.waitFor(() => expect(stored.has(scope("env", "t3"))).toBe(false));
    expect(stored.has(scope("env", "t4"))).toBe(true);
    expect(cache.pendingCount()).toBe(0);
  });

  it("answers a miss with no baseline: the KV baselines are not read", async () => {
    const { cache, native } = setup();
    expect(await cache.loadBaseline("env", "t1")).toBeNull();
    vi.mocked(native.loadBaseline).mockRejectedValueOnce(new Error("suspended"));
    expect(await cache.loadBaseline("env", "t1")).toBeNull();
  });

  it("drops a stored baseline it cannot read", async () => {
    const { cache, stored, native } = setup();
    stored.set(scope("env", "t1"), { seq: 4, payload: "not json" });
    expect(await cache.loadBaseline("env", "t1")).toBeNull();
    expect(native.removeScopes).toHaveBeenCalledWith([scope("env", "t1")]);
    expect(stored.size).toBe(0);
  });

  it("keeps a removal the cache refused, hides the old baseline meanwhile, and retries it", async () => {
    const { cache, native, stored } = setup();
    await cache.saveBaseline("env", "t1", baseline("t1", 1, "old"));
    vi.mocked(native.removeScopes).mockRejectedValueOnce(new Error("suspended"));
    await cache.saveBaseline("env", "t1", null);
    expect(stored.has(scope("env", "t1"))).toBe(true);
    expect(cache.pendingCount()).toBe(1);
    expect(await cache.loadBaseline("env", "t1")).toBeNull();
    expect(native.loadBaseline).not.toHaveBeenCalled();
    await cache.flushPending();
    expect(stored.has(scope("env", "t1"))).toBe(false);
    expect(cache.pendingCount()).toBe(0);
  });

  it("lets a save after a refused removal decide", async () => {
    const { cache, native, stored } = setup();
    vi.mocked(native.removeScopes).mockRejectedValueOnce(new Error("suspended"));
    await cache.saveBaseline("env", "t1", null);
    await cache.saveBaseline("env", "t1", baseline("t1", 2, "new"));
    await cache.flushPending();
    expect(stored.get(scope("env", "t1"))?.seq).toBe(2);
    expect(await cache.loadBaseline("env", "t1")).toEqual(baseline("t1", 2, "new"));
  });

  it("reports a storage error and drops that pending baseline", async () => {
    const { cache, native, errors } = setup();
    vi.mocked(native.saveBaseline).mockRejectedValueOnce(new Error("disk full"));
    await cache.saveBaseline("env", "t1", baseline("t1", 1));
    expect(errors).toEqual(["save"]);
    expect(cache.pendingCount()).toBe(0);
  });

  it("keeps an LRU index of saved threads under its own key", async () => {
    const { cache, kv } = setup();
    await cache.saveBaseline("env", "t1", baseline("t1", 1));
    expect(JSON.parse(kv.getStringSync(CONVERSATION_CACHE_INDEX_KEY) ?? "[]")).toEqual([
      [scope("env", "t1"), JSON.stringify(baseline("t1", 1)).length, 0],
    ]);
  });

  it("clears everything or one environment's threads", async () => {
    const { cache, stored, native, setAppState, refuseNext } = setup();
    await cache.saveBaseline("env-a", "t1", baseline("t1", 1));
    await cache.saveBaseline("env-b", "t2", baseline("t2", 1));
    setAppState("background");
    refuseNext("suspended");
    await cache.saveBaseline("env-a", "t3", baseline("t3", 1));
    await cache.clearEnvironment("env-a");
    expect([...stored.keys()]).toEqual([scope("env-b", "t2")]);
    expect(cache.pendingCount()).toBe(0);
    await cache.clearAll();
    expect(native.clear).toHaveBeenCalledTimes(1);
    expect(stored.size).toBe(0);
  });
});

describe("a clear that fails", () => {
  it("hides what it covered until a retry on the next flush succeeds", async () => {
    const { cache, native, stored } = setup();
    await cache.saveBaseline("env-a", "t1", baseline("t1", 1));
    await cache.saveBaseline("env-b", "t2", baseline("t2", 1));
    vi.mocked(native.clear).mockRejectedValueOnce(new Error("suspended"));
    await expect(cache.clearAll()).rejects.toThrow("suspended");
    expect(stored.size).toBe(2);
    expect(await cache.loadBaseline("env-a", "t1")).toBeNull();
    expect(await cache.loadBaseline("env-b", "t2")).toBeNull();
    await cache.flushPending();
    expect(stored.size).toBe(0);

    await cache.saveBaseline("env-a", "t3", baseline("t3", 1));
    await cache.saveBaseline("env-b", "t4", baseline("t4", 1));
    vi.mocked(native.listScopes).mockRejectedValueOnce(new Error("suspended"));
    await expect(cache.clearEnvironment("env-a")).rejects.toThrow("suspended");
    expect(await cache.loadBaseline("env-a", "t3")).toBeNull();
    expect(await cache.loadBaseline("env-b", "t4")).toEqual(baseline("t4", 1));
    await cache.flushPending();
    expect([...stored.keys()]).toEqual([scope("env-b", "t4")]);
  });
});

describe("clearing the conversation cache from Settings", () => {
  beforeEach(() => setLaunchConversationCache(null));

  it("drains a pending native save before enumerating the cleared scopes", async () => {
    const { cache, stored, holdSaves, releaseOne } = setup();
    holdSaves(true);
    const saving = cache.saveBaseline("a", "t", baseline("t", 1));
    const clearing = cache.clearEnvironment("a");
    await Promise.resolve();
    releaseOne();
    await Promise.all([saving, clearing]);
    expect(stored.size).toBe(0);
  });

  it("hides an in-flight native answer before a deferred pairing cleanup even starts", async () => {
    const { retireResumeCache } = await import("./resumeCacheRetirement");
    const { cache, native } = setup();
    const late = Promise.withResolvers<{ seq: number; payload: string }>();
    const gate = Promise.withResolvers<void>();
    vi.mocked(native.loadBaseline).mockReturnValueOnce(late.promise);
    const loading = cache.loadBaseline("a", "t");
    const retire = retireResumeCache("a", async () => { await gate.promise; await cache.clearEnvironment("a"); });
    late.resolve({ seq: 1, payload: JSON.stringify(baseline("t", 1)) });
    const answer = await loading;
    gate.resolve();
    await retire;
    expect(answer).toBeNull();
  });

  it("never returns a baseline loaded across a completed revocation", async () => {
    const { cache, native } = setup();
    const late = Promise.withResolvers<{ seq: number; payload: string }>();
    vi.mocked(native.loadBaseline).mockReturnValueOnce(late.promise);
    const loading = cache.loadBaseline("a", "t");
    await cache.clearEnvironment("a");
    late.resolve({ seq: 1, payload: JSON.stringify(baseline("t", 1)) });
    expect(await loading).toBeNull();
  });

  it("clears through the cache this launch uses", async () => {
    const launch = { clearAll: vi.fn(async () => {}), clearEnvironment: vi.fn(async () => {}) };
    setLaunchConversationCache(launch);
    const resolveNative = vi.fn(async () => null);
    await clearConversationCache({ type: "environment", environmentId: "env" }, resolveNative);
    await clearConversationCache({ type: "all" }, resolveNative);
    expect(launch.clearEnvironment).toHaveBeenCalledWith("env");
    expect(launch.clearAll).toHaveBeenCalledTimes(1);
    expect(resolveNative).not.toHaveBeenCalled();
  });

  it("clears Rust shell cards through the launch cache native handle without re-resolving", async () => {
    const fake = fakeNative();
    const clearShellMachine = vi.fn(async () => ({ status: "saved" as const }));
    const syncShellDelta = vi.fn(async () => ({ status: "saved" as const }));
    const noopSaved = vi.fn(async () => ({ status: "saved" as const }));
    const rustNative = Object.assign({}, fake.native, {
      getKv: vi.fn(async () => null),
      getKvBatch: vi.fn(async () => []),
      listKvPrefix: vi.fn(async () => []),
      putKv: noopSaved,
      deleteKv: noopSaved,
      pruneExpiredKv: noopSaved,
      clearKvPrefix: noopSaved,
      clearAllKv: noopSaved,
      upsertShellCards: noopSaved,
      deleteShellCards: noopSaved,
      syncShellDelta,
      clearShellMachine,
      clearAllShellCards: noopSaved,
      queryShellCards: vi.fn(async () => ({ cards: [], nextCursor: null, hasMore: false })),
      shellSummary: vi.fn(async () => ({ totalCards: 0, archivedCards: 0, totalRunning: 0, totalNeedsYou: 0, machines: [] })),
      trimMemory: vi.fn(async () => ({ walCheckpointed: false, flushedBytes: 0 })),
    });
    const cache = createConversationCacheThreadPersistence<Baseline>({
      native: rustNative,
      codec,
      kv: memoryKv(),
      appState: () => "active",
      isBot: () => false,
      unknownBytes: 1024,
    });
    fake.stored.set(conversationCacheScope("env", "t"), { seq: 1, payload: "cached" });
    setLaunchConversationCache(cache);
    const resolveNative = vi.fn(async () => null);
    await clearConversationCache({ type: "environment", environmentId: "env" }, resolveNative);
    expect(fake.stored.size).toBe(0);
    expect(syncShellDelta).toHaveBeenCalledWith(
      [],
      [],
      [],
      expect.arrayContaining([expect.stringContaining("env")]),
      true,
    );
    expect(resolveNative).not.toHaveBeenCalled();
  });

  it("keeps another machine's cold baseline during a scoped clear before launch", async () => {
    const { native, stored } = fakeNative();
    for (const id of ["env", "env:other"]) stored.set(conversationCacheScope(id, "t"), { seq: 1, payload: "cached" });
    await clearConversationCache({ type: "environment", environmentId: "env" }, async () => native);
    expect([...stored.keys()]).toEqual([conversationCacheScope("env:other", "t")]);
    expect(native.clear).not.toHaveBeenCalled();
  });

  it("deletes an earlier launch's files before the cache starts this launch", async () => {
    const fake = fakeNative();
    await clearConversationCache({ type: "all" }, async () => fake.native);
    expect(fake.native.clear).toHaveBeenCalledTimes(1);
    expect(fake.native.start).not.toHaveBeenCalled();
    await expect(clearConversationCache({ type: "all" }, async () => null)).resolves.toBeUndefined();
  });
});

it.each([true, false])("scoped clearing removes only the matching roster and threads (started=%s)", async (started) => {
  const { cache, native, stored } = setup();
  const roster = JSON.stringify(["bot-roster", 1, "a", "a".repeat(64)]);
  const other = JSON.stringify(["bot-roster", 1, "aa", "a".repeat(64)]);
  const thread = conversationCacheScope("aa", roster);
  for (const key of [roster, other, thread]) stored.set(key, { seq: 3, payload: "cached" });
  setLaunchConversationCache(started ? cache : null);
  try {
    await clearConversationCache({ type: "environment", environmentId: "a" }, async () => native);
    expect([...stored.keys()]).toEqual([other, thread]);
  } finally {
    setLaunchConversationCache(null);
  }
});
