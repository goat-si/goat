// HostClient card cache in localStorage (split out of client.ts; re-exported there).
import type { CacheStorage } from "./shared.ts";

/** Trailing debounce window for synchronous localStorage cache writes (avoids main-thread stalls on reconnect bursts). */
export const LOCAL_STORAGE_CACHE_DEBOUNCE_MS = 2_000;
/** Maximum cards persisted to localStorage cache (keeps waiting, running, pinned, bot, and most recently updated cards). */
export const CACHE_CARDS_MAX = 200;
/** Maximum thread transcripts persisted to localStorage cache (never serializes up-to-200 InboxBridge watches). */
export const CACHE_THREADS_MAX = 8;

export const localStorageCache = (key = "goat2.cards.v1", debounceMs = LOCAL_STORAGE_CACHE_DEBOUNCE_MS): CacheStorage => {
  let pending: Parameters<CacheStorage["save"]>[0] | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let idleId: number | null = null;
  let flushBound = false;

  const writeNow = () => {
    if (timer !== null) { clearTimeout(timer); timer = null; }
    if (idleId !== null && typeof cancelIdleCallback === "function") { cancelIdleCallback(idleId); idleId = null; }
    if (pending === null) return;
    const payload = pending;
    pending = null;
    try { localStorage.setItem(key, JSON.stringify(payload)); } catch { /* ignore */ }
  };

  const bindFlush = () => {
    if (flushBound || typeof window === "undefined") return;
    flushBound = true;
    window.addEventListener("pagehide", writeNow);
  };

  return {
    load() { try { const v = localStorage.getItem(key); return v ? JSON.parse(v) : null; } catch { return null; } },
    clear() {
      pending = null;
      writeNow();
      try { localStorage.removeItem(key); } catch { /* ignore */ }
    },
    refusal() {
      try { const v = localStorage.getItem(key + ".refused"); return v === "authentication" || v === "permission" ? v : null; } catch { return null; }
    },
    setRefusal(reason) {
      try { if (reason) localStorage.setItem(key + ".refused", reason); else localStorage.removeItem(key + ".refused"); } catch { /* ignore */ }
    },
    save(s) {
      pending = s;
      if (debounceMs <= 0) {
        writeNow();
        return;
      }
      bindFlush();
      if (timer !== null) clearTimeout(timer);
      if (idleId !== null && typeof cancelIdleCallback === "function") { cancelIdleCallback(idleId); idleId = null; }
      timer = setTimeout(() => {
        timer = null;
        if (typeof requestIdleCallback === "function") {
          idleId = requestIdleCallback(() => {
            idleId = null;
            writeNow();
          }, { timeout: 1_000 });
        } else {
          writeNow();
        }
      }, debounceMs);
    },
  };
};
