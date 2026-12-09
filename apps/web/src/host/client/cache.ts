// HostClient card cache in localStorage (split out of client.ts; re-exported there): @goat2/client's snapshot cache
// store with the browser's localStorage, timers, requestIdleCallback and pagehide.
import { CACHE_CARDS_MAX, CACHE_THREADS_MAX, SNAPSHOT_CACHE_DEBOUNCE_MS, createSnapshotCacheStore } from "@goat2/client";
import type { CacheSnapshot, CacheStorage } from "./shared.ts";

export { CACHE_CARDS_MAX, CACHE_THREADS_MAX };
/** Trailing debounce window for synchronous localStorage cache writes (avoids main-thread stalls on reconnect bursts). */
export const LOCAL_STORAGE_CACHE_DEBOUNCE_MS = SNAPSHOT_CACHE_DEBOUNCE_MS;

export const localStorageCache = (key = "goat2.cards.v1", debounceMs = LOCAL_STORAGE_CACHE_DEBOUNCE_MS): CacheStorage =>
  createSnapshotCacheStore<CacheSnapshot, ReturnType<typeof setTimeout>, number>({
    key,
    debounceMs,
    storage: () => localStorage,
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
