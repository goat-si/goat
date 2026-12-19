import {
  defaultHotShellKvStore,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import { getActiveRustShellStore } from "../persistence/rustShellStore";
import {
  DISPOSABLE_CACHE_KV_KEYS,
  DISPOSABLE_CACHE_KV_PREFIXES,
  RustShellDeferredError,
} from "../persistence/rustShellStoreTypes";

export const CURSOR_PERSIST_DEBOUNCE_MS = 500;

export interface CoalescedCursorKvStore {
  readonly getStringSync: (key: string) => string | null;
  readonly getStringAsync: (key: string) => Promise<string | null>;
  readonly setString: (key: string, value: string) => void;
  readonly deleteKey: (key: string) => void;
  readonly flushAsync: () => Promise<void>;
  readonly flushSync: () => void;
  readonly clearPending: () => void;
  readonly clearMatchingPending: (
    prefixes: ReadonlyArray<string>,
    exactKeys: ReadonlyArray<string>,
  ) => void;
  readonly pendingCount: () => number;
  readonly dispose: () => void;
}

/**
 * Coalesces rapid GOAT 2 stream cursor updates in memory and flushes dirty keys in batches
 * every `debounceMs` (default 500 ms) asynchronously off the JS thread when the backend supports
 * `flushBatchAsync`. Reads always consult `dirty` and `inFlight` maps first so reconnects never
 * observe stale cursors even while an async flush is committing, and `flushSync()` ensures
 * background/close durability without letting an older in-flight async batch clobber newer writes.
 */
export function createCoalescedCursorKvStore(
  store: HotShellKvStore,
  options?: { readonly debounceMs?: number },
): CoalescedCursorKvStore {
  const debounceMs = Math.max(0, Math.floor(options?.debounceMs ?? CURSOR_PERSIST_DEBOUNCE_MS));
  const dirty = new Map<string, string | null>();
  const inFlight = new Map<string, string | null>();
  // Tracks the latest sync-flushed value for keys written while an async flush was in flight,
  // so once that older async flush resolves we immediately re-apply the newer value.
  const supersededDuringAsync = new Map<string, string | null>();
  let flushTimer: ReturnType<typeof setTimeout> | null = null;
  let inFlightFlush: Promise<void> | null = null;
  let clearEpoch = 0;

  const cancelTimer = () => {
    if (flushTimer !== null) {
      clearTimeout(flushTimer);
      flushTimer = null;
    }
  };

  const applySync = (entries: ReadonlyArray<readonly [string, string | null]>) => {
    if (entries.length === 0) return;
    if (store.flushBatchSync !== undefined) {
      try {
        store.flushBatchSync(entries);
        return;
      } catch {
        // Fall back to best-effort per-key writes below.
      }
    }
    for (const [key, value] of entries) {
      try {
        if (value === null) store.deleteKeySync(key);
        else store.setStringSync(key, value);
      } catch {
        // Best-effort cursor persistence; stream recovery handles missing/older cursors safely.
      }
    }
  };

  const scheduleFlush = () => {
    if (flushTimer !== null) return;
    flushTimer = setTimeout(() => {
      flushTimer = null;
      void flushAsync();
    }, debounceMs);
  };

  const flushAsync = async (): Promise<void> => {
    cancelTimer();
    while (inFlightFlush !== null) {
      await inFlightFlush;
    }
    if (dirty.size === 0) return;
    const batch = Array.from(dirty.entries());
    dirty.clear();
    for (const [key, value] of batch) {
      inFlight.set(key, value);
    }
    const startClearEpoch = clearEpoch;
    const run = (async () => {
      try {
        if (store.flushBatchAsync !== undefined) {
          await store.flushBatchAsync(batch);
        } else {
          applySync(batch);
        }
      } catch (cause) {
        if (clearEpoch !== startClearEpoch) return;
        // Lifecycle deferral on the Rust KV adapter keeps entries pending in `kvAdapter` for
        // resume/background flush; do not spam redundant sync writes while suspended/paused.
        if (cause instanceof RustShellDeferredError) return;
        // Fall back to best-effort sync write only if keys have not already been superseded.
        const remaining = batch.filter(
          ([key]) => !dirty.has(key) && !supersededDuringAsync.has(key),
        );
        applySync(remaining);
      }
    })();
    inFlightFlush = run;
    try {
      await run;
    } finally {
      inFlight.clear();
      if (inFlightFlush === run) inFlightFlush = null;
      if (clearEpoch === startClearEpoch && supersededDuringAsync.size > 0) {
        const reapply = Array.from(supersededDuringAsync.entries()).filter(
          ([key]) => !dirty.has(key),
        );
        supersededDuringAsync.clear();
        applySync(reapply);
      }
      if (dirty.size > 0 && flushTimer === null) {
        scheduleFlush();
      }
    }
  };

  const flushSync = () => {
    cancelTimer();
    if (dirty.size === 0) return;
    const batch = Array.from(dirty.entries());
    dirty.clear();
    if (inFlightFlush !== null) {
      for (const [key, value] of batch) {
        supersededDuringAsync.set(key, value);
      }
    }
    applySync(batch);
  };

  return {
    getStringSync: (key) => {
      if (dirty.has(key)) return dirty.get(key) ?? null;
      if (supersededDuringAsync.has(key)) return supersededDuringAsync.get(key) ?? null;
      if (inFlight.has(key)) return inFlight.get(key) ?? null;
      return store.getStringSync(key);
    },
    getStringAsync: async (key) => {
      if (dirty.has(key)) return dirty.get(key) ?? null;
      if (supersededDuringAsync.has(key)) return supersededDuringAsync.get(key) ?? null;
      if (inFlight.has(key)) return inFlight.get(key) ?? null;
      if (store.getStringAsync !== undefined) return store.getStringAsync(key);
      return store.getStringSync(key);
    },
    setString: (key, value) => {
      dirty.set(key, value);
      scheduleFlush();
    },
    deleteKey: (key) => {
      dirty.set(key, null);
      scheduleFlush();
    },
    flushAsync,
    flushSync,
    clearPending: () => {
      clearEpoch += 1;
      cancelTimer();
      dirty.clear();
      inFlight.clear();
      supersededDuringAsync.clear();
    },
    clearMatchingPending: (prefixes, exactKeys) => {
      const exactSet = new Set(exactKeys);
      const matches = (key: string) =>
        exactSet.has(key) || prefixes.some((prefix) => key.startsWith(prefix));
      let removed = false;
      for (const key of [...dirty.keys()]) {
        if (matches(key)) {
          dirty.delete(key);
          removed = true;
        }
      }
      for (const key of [...inFlight.keys()]) {
        if (matches(key)) {
          inFlight.delete(key);
          removed = true;
        }
      }
      for (const key of [...supersededDuringAsync.keys()]) {
        if (matches(key)) {
          supersededDuringAsync.delete(key);
          removed = true;
        }
      }
      if (removed) {
        clearEpoch += 1;
        if (dirty.size === 0) cancelTimer();
      }
    },
    pendingCount: () => dirty.size,
    dispose: () => {
      flushSync();
    },
  };
}

export function createCoalescedHotShellKvStore(
  coalesced: CoalescedCursorKvStore,
  underlying: HotShellKvStore,
): HotShellKvStore {
  return {
    getStringSync: (key) => coalesced.getStringSync(key),
    getStringAsync: (key) => coalesced.getStringAsync(key),
    setStringSync: (key, value) => coalesced.setString(key, value),
    setStringAsync: async (key, value) => {
      coalesced.setString(key, value);
      await coalesced.flushAsync();
    },
    deleteKeySync: (key) => coalesced.deleteKey(key),
    deleteKeyAsync: async (key) => {
      coalesced.deleteKey(key);
      await coalesced.flushAsync();
    },
    clearAllSync: () => {
      coalesced.clearPending();
      underlying.clearAllSync();
    },
    flushBatchSync: (entries) => {
      for (const [key, value] of entries) {
        if (value === null) coalesced.deleteKey(key);
        else coalesced.setString(key, value);
      }
      coalesced.flushSync();
    },
    flushBatchAsync: async (entries) => {
      for (const [key, value] of entries) {
        if (value === null) coalesced.deleteKey(key);
        else coalesced.setString(key, value);
      }
      await coalesced.flushAsync();
    },
  };
}

export const defaultCoalescedCursorStore = createCoalescedCursorKvStore(defaultHotShellKvStore);
export const defaultCoalescedCursorKvStore: HotShellKvStore = createCoalescedHotShellKvStore(
  defaultCoalescedCursorStore,
  defaultHotShellKvStore,
);

registerHotShellStoreResetHook(() => {
  defaultCoalescedCursorStore.clearPending();
});

const backgroundFlushHooks = new Set<() => void>();

export function registerAppBackgroundFlushHook(hook: () => void): () => void {
  backgroundFlushHooks.add(hook);
  return () => {
    backgroundFlushHooks.delete(hook);
  };
}

export function flushGoat2CursorPersistenceSync(): void {
  for (const hook of backgroundFlushHooks) {
    try {
      hook();
    } catch {
      // Best-effort background flush hook.
    }
  }
  defaultCoalescedCursorStore.flushSync();
}

export async function flushGoat2CursorPersistenceAsync(): Promise<void> {
  await defaultCoalescedCursorStore.flushAsync();
  const active = getActiveRustShellStore();
  if (active !== null) {
    await Promise.allSettled([
      active.kvAdapter.flushPending(),
      active.cardSync.flushPending(),
    ]);
  }
}

/** Drops queued/in-flight disposable cache entries so global cache clears never resurrect them. */
export function clearCoalescedDisposableCursors(): void {
  defaultCoalescedCursorStore.clearMatchingPending(
    DISPOSABLE_CACHE_KV_PREFIXES,
    DISPOSABLE_CACHE_KV_KEYS,
  );
}
