// HostClient card cache in localStorage (split out of client.ts; re-exported there): @goat2/client's snapshot cache
// store with the browser's localStorage, timers, requestIdleCallback and pagehide.
import { SNAPSHOT_CACHE_DEBOUNCE_MS, createSnapshotCacheStore, type CacheSnapshot, type CacheStorage, type StoragePort } from "@goat2/client";

// The trailing debounce batches synchronous localStorage writes (no main-thread stalls on reconnect bursts).
export const localStorageCache = (key = "goat2.cards.v1", debounceMs = SNAPSHOT_CACHE_DEBOUNCE_MS, port?: StoragePort): CacheStorage =>
  createSnapshotCacheStore<CacheSnapshot, ReturnType<typeof setTimeout>, number>({
    key,
    debounceMs,
    storage: () => port ?? localStorage,
    timers: { setTimeout: (run, ms) => setTimeout(run, ms), clearTimeout: (handle) => clearTimeout(handle) },
    idle: {
      request: (run, timeout) => (typeof requestIdleCallback === "function" ? requestIdleCallback(run, { timeout }) : null),
      cancel: (handle) => { if (typeof cancelIdleCallback === "function") cancelIdleCallback(handle); },
    },
    bindFlush: (flush) => {
      if (typeof window === "undefined") return false;
      window.addEventListener("pagehide", flush);
      return true;
    },
  });
