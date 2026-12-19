/**
 * Bounded Rust-backed `HotShellKvStore` adapter (`kv_entries`):
 * - Bounded L0 in-memory cache (<= 256 entries, <= 512 KiB total, <= 256 KiB per value, TTL-checked)
 * - `getStringAsync` read-through for evicted or oversized entries
 * - Paginated hydration guarded by `clearEpoch` and per-key `keyVersion`
 * - Serialized native writes + per-chunk staleness checks so multi-chunk batches never overwrite
 *   newer committed values
 * - Propagates permanent failures and throws `RustShellDeferredError` on lifecycle deferral.
 */

import { utf8ByteLength } from "@goat2/client";
import type { HotShellKvStore } from "./hot-shell-store";
import {
  RUST_SHELL_MAX_KV_BATCH_BYTES,
  RUST_SHELL_MAX_KV_OPS_PER_TX,
  RustShellDeferredError,
  isDisposableCacheKvKey,
  isDurableUserKvKey,
  type RustShellKvEntry,
  type RustShellSaveOutcome,
  type RustShellStoreNative,
} from "./rustShellStoreTypes";

const MAX_L0_CACHE_ENTRIES = 256;
/** Matches `HOT_SHELL_MAX_BYTES` (256 KiB UTF-8) so every valid hot-shell snapshot stays in L0. */
const MAX_L0_CACHE_VALUE_BYTES = 256 * 1024;
const MAX_L0_CACHE_TOTAL_BYTES = 768 * 1024;
const MAX_KEY_VERSION_ENTRIES = 2048;

export interface RustShellKvAdapter {
  readonly kv: HotShellKvStore;
  /** Reads from L0 cache first and falls through to Rust `getKv` for evicted or oversized entries. */
  readonly getStringAsync: (key: string) => Promise<string | null>;
  /** Durably writes one KV entry through Rust `kv_entries` and awaits commit (throws `RustShellDeferredError` on deferral). */
  readonly setStringAsync: (key: string, value: string, essential?: boolean) => Promise<void>;
  /** Durably deletes one KV entry through Rust `kv_entries` and awaits commit (throws `RustShellDeferredError` on deferral). */
  readonly deleteKeyAsync: (key: string, essential?: boolean) => Promise<void>;
  /** Paginated hydration of all live KV entries matching `prefix` into the bounded L0 cache. */
  readonly hydratePrefix: (prefix?: string, pageLimit?: number) => Promise<number>;
  /** Hydrates specific priority keys via `getKvBatch` into L0 / pinned cache without clobbering newer writes. */
  readonly hydrateKeys: (keys: ReadonlyArray<string>) => Promise<number>;
  /** Populates L0 / pinned memory directly from already-committed Rust entries (used after atomic migration). */
  readonly seedCommittedEntries: (entries: ReadonlyArray<readonly [key: string, value: string | null]>) => void;
  /** Clears disposable/non-durable KV entries durably without ever deleting durable user metadata or latches. */
  readonly clearAllAsync: () => Promise<RustShellSaveOutcome>;
  /** Flushes any pending KV writes that were deferred during background transitions. */
  readonly flushPending: () => Promise<void>;
  /** Drops the JS L0 memory cache on memory pressure without losing committed SQLite rows. */
  readonly evictMemoryCache: () => void;
  readonly drainInFlight: () => Promise<void>;
  readonly invalidateForGlobalClear: () => void;
  /** Evicts only disposable cache keys matching `prefixes` or `exactKeys`, keeping durable metadata/latches intact. */
  readonly invalidateCacheKeys: (
    prefixes: ReadonlyArray<string>,
    exactKeys: ReadonlyArray<string>,
  ) => void;
  readonly pendingCount: () => number;
}

interface CachedKvSlot {
  readonly value: string;
  readonly expiresAtMs: number | null;
  readonly bytes: number;
}

interface PendingKvSlot {
  readonly value: string | null;
  readonly version: number;
  readonly updatedAtMs: number;
}

export function createRustShellKvAdapter(
  native: RustShellStoreNative,
  options?: {
    readonly nowMs?: () => number;
    readonly isEssential?: () => boolean;
    /** When true (active unified shell store), `clearAllAsync()` never deletes durable user metadata, crash-latches, retirement markers, or the migration sentinel. */
    readonly preserveDurableKeys?: boolean;
    readonly onClear?: () => void;
    readonly onError?: (op: string, cause: unknown) => void;
  },
): RustShellKvAdapter {
  const nowMs = options?.nowMs ?? (() => Date.now());
  const isEssential = options?.isEssential ?? (() => false);
  const preserveDurableKeys = options?.preserveDurableKeys ?? true;
  const cache = new Map<string, CachedKvSlot>();
  /** Non-evictable authoritative guard/metadata map (retirement markers, catalog, crash-latches, sentinel). */
  const pinnedEntries = new Map<string, CachedKvSlot>();
  let cacheTotalBytes = 0;
  let clearEpoch = 0;
  let cacheClearEpoch = 0;
  // Steady-state writes start at version >= 2 so version === 1 uniquely marks legacy migration staging.
  let nextKeyVersion = 1;
  let evictedVersionFloor = 0;
  const keyVersion = new Map<string, number>();
  const pending = new Map<string, PendingKvSlot>();
  let kvWriteTail: Promise<void> = Promise.resolve();

  const serializeKvWrite = <T>(task: () => Promise<T>): Promise<T> => {
    const next = kvWriteTail.then(task);
    kvWriteTail = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  };

  const bumpKey = (key: string): number => {
    const version = (nextKeyVersion += 1);
    if (keyVersion.has(key)) {
      keyVersion.delete(key);
    } else if (keyVersion.size >= MAX_KEY_VERSION_ENTRIES) {
      // Only evict non-pending keys; record their version in `evictedVersionFloor` so concurrent
      // hydration/read-through conservatively avoids overwriting any newer evicted write.
      for (const [oldKey, oldVersion] of keyVersion) {
        if (pending.has(oldKey)) continue;
        keyVersion.delete(oldKey);
        if (oldVersion > evictedVersionFloor) evictedVersionFloor = oldVersion;
        break;
      }
    }
    keyVersion.set(key, version);
    return version;
  };

  const cacheEvict = (key: string): void => {
    pinnedEntries.delete(key);
    const existing = cache.get(key);
    if (existing !== undefined) {
      cache.delete(key);
      cacheTotalBytes -= existing.bytes;
    }
  };

  const cacheSet = (key: string, value: string, expiresAtMs: number | null): void => {
    if (isDurableUserKvKey(key)) {
      // Authoritative durable guard/metadata keys stay non-evictable so bulk KV churn or
      // `evictMemoryCache()` can never cause a false miss on `resume-retired:*` or latches.
      const existing = cache.get(key);
      if (existing !== undefined) {
        cache.delete(key);
        cacheTotalBytes -= existing.bytes;
      }
      pinnedEntries.set(key, { value, expiresAtMs, bytes: utf8ByteLength(value) });
      return;
    }
    cacheEvict(key);
    const bytes = utf8ByteLength(value);
    if (bytes > MAX_L0_CACHE_VALUE_BYTES) return;
    while (
      cache.size >= MAX_L0_CACHE_ENTRIES ||
      (cache.size > 0 && cacheTotalBytes + bytes > MAX_L0_CACHE_TOTAL_BYTES)
    ) {
      const oldest = cache.keys().next();
      if (oldest.done) break;
      cacheEvict(oldest.value);
    }
    cache.set(key, { value, expiresAtMs, bytes });
    cacheTotalBytes += bytes;
  };

  const commitKey = (key: string, expectedEpoch: number, expectedSlot: PendingKvSlot): Promise<void> =>
    serializeKvWrite(async () => {
      if (clearEpoch !== expectedEpoch) return;
      const entry = pending.get(key);
      if (entry !== expectedSlot) return;
      try {
        const outcome =
          entry.value === null
            ? await native.deleteKv(key, isEssential())
            : await native.putKv(
                key,
                entry.value,
                entry.version,
                entry.updatedAtMs,
                null,
                isEssential(),
              );
        if (outcome.status === "saved" && clearEpoch === expectedEpoch && pending.get(key) === entry) {
          pending.delete(key);
        }
      } catch (cause) {
        options?.onError?.("kv", cause);
      }
    });

  const enqueue = (key: string, value: string | null): PendingKvSlot => {
    const version = bumpKey(key);
    if (value === null) cacheEvict(key);
    else cacheSet(key, value, null);
    const slot: PendingKvSlot = { value, version, updatedAtMs: nowMs() };
    pending.set(key, slot);
    return slot;
  };

  const flushBatchChunks = (
    items: ReadonlyArray<readonly [key: string, slot: PendingKvSlot]>,
    startEpoch: number,
    essential: boolean,
  ): Promise<void> =>
    serializeKvWrite(async () => {
      let chunkTracked: Array<readonly [string, PendingKvSlot]> = [];
      let chunkBytes = 0;

      const sendChunk = async (): Promise<void> => {
        if (chunkTracked.length === 0) return;
        if (clearEpoch !== startEpoch) return;
        // Re-check every key immediately before submitting so superseded entries are never written.
        const livePuts: Array<RustShellKvEntry> = [];
        const liveDeletes: Array<string> = [];
        const liveTracked: Array<readonly [string, PendingKvSlot]> = [];
        for (const [key, slot] of chunkTracked) {
          if (pending.get(key) !== slot) continue;
          liveTracked.push([key, slot]);
          if (slot.value === null) liveDeletes.push(key);
          else {
            livePuts.push({
              key,
              value: slot.value,
              version: slot.version,
              updatedAtMs: slot.updatedAtMs,
              expiresAtMs: null,
            });
          }
        }
        chunkTracked = [];
        chunkBytes = 0;
        if (liveTracked.length === 0) return;
        const outcome = await native.syncShellDelta([], [], livePuts, liveDeletes, essential);
        if (outcome.status !== "saved") {
          throw new RustShellDeferredError(outcome.reason);
        }
        if (clearEpoch === startEpoch) {
          for (const [key, slot] of liveTracked) {
            if (pending.get(key) === slot) pending.delete(key);
          }
        }
      };

      for (const [key, slot] of items) {
        if (clearEpoch !== startEpoch) return;
        if (pending.get(key) !== slot) continue;
        const entryBytes = key.length + (slot.value === null ? 0 : slot.value.length * 3);
        if (
          chunkTracked.length >= RUST_SHELL_MAX_KV_OPS_PER_TX ||
          (chunkTracked.length > 0 && chunkBytes + entryBytes > RUST_SHELL_MAX_KV_BATCH_BYTES)
        ) {
          await sendChunk();
        }
        chunkTracked.push([key, slot]);
        chunkBytes += entryBytes;
      }
      await sendChunk();
    });

  const flushEntriesAsync = async (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
    essentialOverride?: boolean,
  ): Promise<void> => {
    if (entries.length === 0) return;
    const startEpoch = clearEpoch;
    const deduped = new Map<string, PendingKvSlot>();
    for (const [key, value] of entries) {
      deduped.set(key, enqueue(key, value));
    }
    await flushBatchChunks([...deduped.entries()], startEpoch, essentialOverride ?? isEssential());
  };

  const setStringAsync = (key: string, value: string, essential = true): Promise<void> =>
    flushEntriesAsync([[key, value]], essential);

  const deleteKeyAsync = (key: string, essential = true): Promise<void> =>
    flushEntriesAsync([[key, null]], essential);

  const clearAllAsync = (): Promise<RustShellSaveOutcome> => {
    if (preserveDurableKeys) {
      cacheClearEpoch += 1;
      // Preserve durable user metadata, crash-latches, retirement markers, and migration sentinel
      // in place (never deleting & re-inserting across two transactions, and keeping pending durable writes!).
      for (const key of [...cache.keys()]) {
        if (!isDurableUserKvKey(key)) {
          bumpKey(key);
          cacheEvict(key);
        }
      }
      for (const key of [...pending.keys()]) {
        if (!isDurableUserKvKey(key)) {
          bumpKey(key);
          pending.delete(key);
        }
      }
      options?.onClear?.();
      return serializeKvWrite(async () => {
        // Delete every non-durable key in bounded atomic transactions; durable rows are never touched.
        let afterKey: string | null = null;
        while (true) {
          const rows = await native.listKvPrefix("", afterKey, null, 1024);
          if (rows.length === 0) break;
          const deletable = rows
            .map((r) => r.key)
            .filter((key) => !isDurableUserKvKey(key) && !pending.has(key));
          for (let i = 0; i < deletable.length; i += RUST_SHELL_MAX_KV_OPS_PER_TX) {
            const chunk = deletable.slice(i, i + RUST_SHELL_MAX_KV_OPS_PER_TX);
            const outcome = await native.syncShellDelta([], [], [], chunk, true);
            if (outcome.status !== "saved") return outcome;
          }
          if (rows.length < 1024) break;
          afterKey = rows[rows.length - 1]!.key;
        }
        return { status: "saved" };
      });
    }
    clearEpoch += 1;
    cacheClearEpoch += 1;
    keyVersion.clear();
    evictedVersionFloor = 0;
    cache.clear();
    pinnedEntries.clear();
    cacheTotalBytes = 0;
    pending.clear();
    options?.onClear?.();
    return serializeKvWrite(() => native.clearAllKv(true));
  };

  const getStringAsync = async (key: string): Promise<string | null> => {
    const pendingSlot = pending.get(key);
    if (pendingSlot !== undefined) return pendingSlot.value;
    const cached = kv.getStringSync(key);
    if (cached !== null) return cached;
    const startEpoch = clearEpoch;
    const startCacheClearEpoch = cacheClearEpoch;
    const startWriteVersion = nextKeyVersion;
    const entry = await native.getKv(key, nowMs());
    if (entry === null) return null;
    if (clearEpoch !== startEpoch) return null;
    if (cacheClearEpoch !== startCacheClearEpoch && isDisposableCacheKvKey(key)) {
      return null;
    }
    const latestVersion = keyVersion.get(key) ?? evictedVersionFloor;
    if (
      clearEpoch === startEpoch &&
      cacheClearEpoch === startCacheClearEpoch &&
      !pending.has(key) &&
      latestVersion <= startWriteVersion
    ) {
      cacheSet(entry.key, entry.value, entry.expiresAtMs ?? null);
    }
    return entry.value;
  };

  const kv: HotShellKvStore = {
    getStringSync: (key) => {
      const slot = pinnedEntries.get(key) ?? cache.get(key);
      if (slot === undefined) return null;
      if (slot.expiresAtMs !== null && slot.expiresAtMs <= nowMs()) {
        cacheEvict(key);
        return null;
      }
      return slot.value;
    },
    setStringSync: (key, value) => {
      const epoch = clearEpoch;
      const slot = enqueue(key, value);
      void commitKey(key, epoch, slot);
    },
    deleteKeySync: (key) => {
      const epoch = clearEpoch;
      const slot = enqueue(key, null);
      void commitKey(key, epoch, slot);
    },
    clearAllSync: () => {
      void clearAllAsync().catch((cause: unknown) => options?.onError?.("clearAllKv", cause));
    },
    flushBatchSync: (entries) => {
      void flushEntriesAsync(entries).catch((cause: unknown) => options?.onError?.("kvBatch", cause));
    },
    flushBatchAsync: (entries) => flushEntriesAsync(entries),
    getStringAsync,
    setStringAsync: (key, value) => setStringAsync(key, value, true),
    deleteKeyAsync: (key) => deleteKeyAsync(key, true),
  };

  return {
    kv,
    getStringAsync,
    setStringAsync,
    deleteKeyAsync,
    hydratePrefix: async (prefix = "", pageLimit = 512) => {
      const startEpoch = clearEpoch;
      const limit = Math.max(1, Math.min(1024, Math.floor(pageLimit)));
      let afterKey: string | null = null;
      let loaded = 0;
      while (true) {
        const snapshotWriteVersion = nextKeyVersion;
        const rows = await native.listKvPrefix(prefix, afterKey, nowMs(), limit);
        if (clearEpoch !== startEpoch) return loaded;
        for (const row of rows) {
          if (pending.has(row.key)) continue;
          const latestVersion = keyVersion.get(row.key) ?? evictedVersionFloor;
          if (latestVersion > snapshotWriteVersion) continue;
          cacheSet(row.key, row.value, row.expiresAtMs ?? null);
          loaded += 1;
        }
        if (rows.length < limit) break;
        const last = rows[rows.length - 1];
        if (last === undefined) break;
        afterKey = last.key;
      }
      return loaded;
    },
    hydrateKeys: async (keys) => {
      if (keys.length === 0) return 0;
      const startEpoch = clearEpoch;
      const snapshotWriteVersion = nextKeyVersion;
      const rows = await native.getKvBatch(keys, nowMs());
      if (clearEpoch !== startEpoch) return 0;
      let loaded = 0;
      for (const row of rows) {
        if (pending.has(row.key)) continue;
        const latestVersion = keyVersion.get(row.key) ?? evictedVersionFloor;
        if (latestVersion > snapshotWriteVersion) continue;
        cacheSet(row.key, row.value, row.expiresAtMs ?? null);
        loaded += 1;
      }
      return loaded;
    },
    seedCommittedEntries: (entries) => {
      for (const [key, value] of entries) {
        if (pending.has(key)) continue;
        if (value === null) cacheEvict(key);
        else cacheSet(key, value, null);
      }
    },
    clearAllAsync,
    flushPending: async () => {
      if (pending.size === 0) return;
      const startEpoch = clearEpoch;
      const items = [...pending.entries()];
      await flushBatchChunks(items, startEpoch, true);
    },
    evictMemoryCache: () => {
      // Evict only the bounded L0 cache; keep non-evictable authoritative guard keys (`pinnedEntries`)
      // so retirement markers and latches never suffer a false miss after memory trim.
      cache.clear();
      cacheTotalBytes = 0;
    },
    drainInFlight: async () => {
      await kvWriteTail;
    },
    invalidateForGlobalClear: () => {
      clearEpoch += 1;
      cacheClearEpoch += 1;
      keyVersion.clear();
      evictedVersionFloor = 0;
      cache.clear();
      pinnedEntries.clear();
      cacheTotalBytes = 0;
      pending.clear();
    },
    invalidateCacheKeys: (prefixes, exactKeys) => {
      cacheClearEpoch += 1;
      const exactSet = new Set(exactKeys);
      const matches = (key: string) =>
        !isDurableUserKvKey(key) &&
        (exactSet.has(key) || prefixes.some((prefix) => key.startsWith(prefix)));
      for (const key of [...cache.keys()]) {
        if (matches(key)) {
          bumpKey(key);
          cacheEvict(key);
        }
      }
      for (const key of [...pending.keys()]) {
        if (matches(key)) {
          bumpKey(key);
          pending.delete(key);
        }
      }
    },
    pendingCount: () => pending.size,
  };
}
