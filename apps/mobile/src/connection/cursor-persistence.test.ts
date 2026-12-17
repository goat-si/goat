import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  createMemoryKvBackend,
  createSqliteSyncKvBackend,
  type HotShellKvStore,
  type SyncSqliteDatabaseLike,
} from "../persistence/hot-shell-store";
import { createCoalescedCursorKvStore } from "./cursor-persistence";

describe("createCoalescedCursorKvStore", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("coalesces rapid cursor updates into a single batched async flush and serves fresh reads before flush", async () => {
    vi.useFakeTimers();
    const memory = createMemoryKvBackend();
    const flushBatchAsync = vi.fn(
      async (entries: ReadonlyArray<readonly [string, string | null]>) => {
        for (const [k, v] of entries) {
          if (v === null) memory.deleteKeySync(k);
          else memory.setStringSync(k, v);
        }
      },
    );
    const setStringSpy = vi.spyOn(memory, "setStringSync");
    const store: HotShellKvStore = {
      getStringSync: memory.getStringSync,
      setStringSync: memory.setStringSync,
      deleteKeySync: memory.deleteKeySync,
      clearAllSync: memory.clearAllSync,
      flushBatchAsync,
    };

    const cursors = createCoalescedCursorKvStore(store, { debounceMs: 500 });
    for (let seq = 1; seq <= 50; seq++) {
      cursors.setString("goat2:thread-cursor:env-1:thr-1", JSON.stringify({ epoch: "e1", seq }));
    }

    // Zero synchronous writes during the streaming burst, while reads still see seq 50 immediately.
    expect(setStringSpy).not.toHaveBeenCalled();
    expect(flushBatchAsync).not.toHaveBeenCalled();
    expect(cursors.pendingCount()).toBe(1);
    expect(cursors.getStringSync("goat2:thread-cursor:env-1:thr-1")).toBe(
      JSON.stringify({ epoch: "e1", seq: 50 }),
    );

    await vi.advanceTimersByTimeAsync(500);
    expect(flushBatchAsync).toHaveBeenCalledTimes(1);
    expect(flushBatchAsync).toHaveBeenCalledWith([
      ["goat2:thread-cursor:env-1:thr-1", JSON.stringify({ epoch: "e1", seq: 50 })],
    ]);
    expect(cursors.pendingCount()).toBe(0);
    expect(memory.getStringSync("goat2:thread-cursor:env-1:thr-1")).toBe(
      JSON.stringify({ epoch: "e1", seq: 50 }),
    );
  });

  it("flushes dirty cursors immediately on flushSync (background/close) and handles deletes", () => {
    vi.useFakeTimers();
    const memory = createMemoryKvBackend();
    const cursors = createCoalescedCursorKvStore(memory, { debounceMs: 500 });

    cursors.setString("k1", "v1");
    cursors.setString("k2", "v2");
    cursors.deleteKey("k1");
    expect(cursors.getStringSync("k1")).toBeNull();
    expect(cursors.getStringSync("k2")).toBe("v2");

    cursors.flushSync();
    expect(cursors.pendingCount()).toBe(0);
    expect(memory.getStringSync("k1")).toBeNull();
    expect(memory.getStringSync("k2")).toBe("v2");
  });

  it("configures SQLite hot-shell store with NORMAL sync, busy_timeout, temp_store=MEMORY, and same-connection multi-row async batch writes", async () => {
    const execCalls: string[] = [];
    const runAsyncCalls: Array<{ readonly sql: string; readonly params: ReadonlyArray<string | number> }> = [];
    let exclusiveTxCalled = 0;
    let txCalled = 0;
    const db: SyncSqliteDatabaseLike = {
      execSync: (sql) => {
        execCalls.push(sql);
      },
      getFirstSync: () => null,
      runSync: () => undefined,
      runAsync: async (sql, ...params) => {
        runAsyncCalls.push({ sql, params });
      },
      withExclusiveTransactionAsync: async () => {
        exclusiveTxCalled += 1;
      },
      withTransactionAsync: async () => {
        txCalled += 1;
      },
    };

    const kv = createSqliteSyncKvBackend(db);
    expect(execCalls[0]).toContain("PRAGMA journal_mode = WAL");
    expect(execCalls[0]).toContain("PRAGMA synchronous = NORMAL");
    expect(execCalls[0]).toContain("PRAGMA busy_timeout = 5000");
    expect(execCalls[0]).toContain("PRAGMA temp_store = MEMORY");
    expect(kv.flushBatchAsync).toBeTypeOf("function");

    await kv.flushBatchAsync!([
      ["k1", "v1"],
      ["k3", "v3"],
      ["k2", null],
      ["k4", null],
    ]);
    // Must stay on the configured connection without opening a fresh connection via withExclusiveTransactionAsync.
    expect(exclusiveTxCalled).toBe(0);
    expect(txCalled).toBe(0);
    // One multi-row upsert + one batch DELETE IN (...).
    expect(runAsyncCalls).toHaveLength(2);
    expect(runAsyncCalls[0]?.sql).toContain("VALUES (?, ?, ?), (?, ?, ?)");
    expect(runAsyncCalls[0]?.params[0]).toBe("k1");
    expect(runAsyncCalls[0]?.params[1]).toBe("v1");
    expect(runAsyncCalls[0]?.params[3]).toBe("k3");
    expect(runAsyncCalls[0]?.params[4]).toBe("v3");
    expect(runAsyncCalls[1]?.sql).toContain("DELETE FROM hot_shell_kv WHERE key IN (?, ?)");
    expect(runAsyncCalls[1]?.params).toEqual(["k2", "k4"]);
  });

  it("serializes overlapping flushAsync callers without clobbering inFlight reads", async () => {
    const memory = createMemoryKvBackend();
    const releases: Array<() => void> = [];
    const store: HotShellKvStore = {
      getStringSync: memory.getStringSync,
      setStringSync: memory.setStringSync,
      deleteKeySync: memory.deleteKeySync,
      clearAllSync: memory.clearAllSync,
      flushBatchAsync: async (entries) => {
        await new Promise<void>((resolve) => {
          releases.push(resolve);
        });
        for (const [k, v] of entries) {
          if (v === null) memory.deleteKeySync(k);
          else memory.setStringSync(k, v);
        }
      },
    };

    const cursors = createCoalescedCursorKvStore(store, { debounceMs: 500 });
    cursors.setString("k1", "v1");
    const first = cursors.flushAsync();
    cursors.setString("k2", "v2");
    const waiterA = cursors.flushAsync();
    const waiterB = cursors.flushAsync();

    // Release batch 1 -> only one follow-up batch should start for k2.
    releases.shift()!();
    await first;
    // While batch 2 is still in flight, getStringSync("k2") must still see "v2".
    expect(releases).toHaveLength(1);
    expect(cursors.getStringSync("k2")).toBe("v2");
    releases.shift()!();
    await Promise.all([waiterA, waiterB]);
    expect(memory.getStringSync("k1")).toBe("v1");
    expect(memory.getStringSync("k2")).toBe("v2");
  });

  it("never returns stale values mid-flush and prevents an older async flush from clobbering flushSync", async () => {
    const memory = createMemoryKvBackend();
    memory.setStringSync("k1", "v0");
    let releaseAsync!: () => void;
    const store: HotShellKvStore = {
      getStringSync: memory.getStringSync,
      setStringSync: memory.setStringSync,
      deleteKeySync: memory.deleteKeySync,
      clearAllSync: memory.clearAllSync,
      flushBatchAsync: async (entries) => {
        await new Promise<void>((resolve) => {
          releaseAsync = resolve;
        });
        for (const [k, v] of entries) {
          if (v === null) memory.deleteKeySync(k);
          else memory.setStringSync(k, v);
        }
      },
    };

    const cursors = createCoalescedCursorKvStore(store, { debounceMs: 500 });
    cursors.setString("k1", "v1");
    const pendingAsync = cursors.flushAsync();
    // While v1 is still committing asynchronously, getStringSync MUST see v1 (not stale v0).
    expect(cursors.getStringSync("k1")).toBe("v1");

    // Meanwhile a newer value v2 is written and flushed synchronously (e.g. app backgrounding).
    cursors.setString("k1", "v2");
    cursors.flushSync();
    expect(memory.getStringSync("k1")).toBe("v2");
    expect(cursors.getStringSync("k1")).toBe("v2");

    // Now the older async batch finishes and writes v1; the store immediately re-applies v2.
    releaseAsync();
    await pendingAsync;
    expect(memory.getStringSync("k1")).toBe("v2");
    expect(cursors.getStringSync("k1")).toBe("v2");
  });

  it("routes createCoalescedHotShellKvStore.flushBatchSync through the coalesced dirty map so reads stay consistent", async () => {
    const { createCoalescedHotShellKvStore } = await import("./cursor-persistence");
    const memory = createMemoryKvBackend();
    const cursors = createCoalescedCursorKvStore(memory, { debounceMs: 500 });
    const wrapped = createCoalescedHotShellKvStore(cursors, memory);

    wrapped.setStringSync("k1", "stale-dirty");
    wrapped.flushBatchSync?.([["k1", "fresh-batch"], ["k2", "v2"]]);
    expect(wrapped.getStringSync("k1")).toBe("fresh-batch");
    expect(wrapped.getStringSync("k2")).toBe("v2");
    expect(memory.getStringSync("k1")).toBe("fresh-batch");
    expect(cursors.pendingCount()).toBe(0);
  });

  it("clears inFlight visibility on clearPending so clearAllSync never serves stale in-flight values", async () => {
    const memory = createMemoryKvBackend();
    let releaseAsync: (() => void) | null = null;
    const store: HotShellKvStore = {
      getStringSync: memory.getStringSync,
      setStringSync: memory.setStringSync,
      deleteKeySync: memory.deleteKeySync,
      clearAllSync: memory.clearAllSync,
      flushBatchAsync: async () => {
        await new Promise<void>((resolve) => {
          releaseAsync = resolve;
        });
        throw new Error("aborted after clear");
      },
    };
    const cursors = createCoalescedCursorKvStore(store, { debounceMs: 500 });
    cursors.setString("k1", "v1");
    const pending = cursors.flushAsync();
    expect(cursors.getStringSync("k1")).toBe("v1");
    cursors.clearPending();
    memory.clearAllSync();
    expect(cursors.getStringSync("k1")).toBeNull();
    if (releaseAsync !== null) (releaseAsync as () => void)();
    await pending;
    expect(memory.getStringSync("k1")).toBeNull();
  });
});

it("flushes writes made by background hooks synchronously", async () => {
  const { defaultCoalescedCursorKvStore, registerAppBackgroundFlushHook, flushGoat2CursorPersistenceSync } = await import('./cursor-persistence');
  const { defaultHotShellKvStore } = await import('../persistence/hot-shell-store');
  const key = 'test:background-hook-flush';
  const unregister = registerAppBackgroundFlushHook(() => defaultCoalescedCursorKvStore.setStringSync(key, 'saved'));
  try {
    flushGoat2CursorPersistenceSync();
    expect(defaultHotShellKvStore.getStringSync(key)).toBe('saved');
  } finally {
    unregister(); defaultCoalescedCursorKvStore.deleteKeySync(key); flushGoat2CursorPersistenceSync();
  }
});
