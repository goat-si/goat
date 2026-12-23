// The throttle of a live shell's or thread's persisted baseline.
import { createPersistThrottle } from "./cardSync.ts";

type TimerHandle = { readonly __timer: never };
declare function setTimeout(callback: () => void, delay: number): TimerHandle;
declare function clearTimeout(timer: TimerHandle): void;

/** How often the live shell writes its baseline (cursor + every card) for a cold start, at most. */
export const SHELL_BASELINE_PERSIST_EVERY_MS = 15_000;

// Flushes of every open persist throttle (live shells and threads), so a backgrounding app writes what is pending.
const livePersistenceThrottles = new Set<() => void>();

/** Writes every pending throttled shell/thread baseline now (mobile calls it when the app leaves the foreground). */
export function flushGoat2PendingPersistence(): void {
  for (const flush of livePersistenceThrottles) flush();
}

/**
 * Runs "write" at once when idle, then at most once per "everyMs" while requests keep coming (the last request
 * of a window runs when it ends). Encoding the baseline is O(cards); a fleet advances the cursor several times a
 * second. Timers only, so it follows the clock the shell's own batching uses.
 */
export function makePersistThrottle(write: () => void, everyMs: number) {
  const throttle = createPersistThrottle<TimerHandle>(write, everyMs, {
    setTimeout: (callback, ms) => setTimeout(callback, ms),
    clearTimeout: (handle) => clearTimeout(handle),
  });
  // close() writes a pending request and resets the window; a later request (threads close on a cursor reset and
  // keep going) writes at once and registers again.
  const flush = () => throttle.close();
  livePersistenceThrottles.add(flush);
  return {
    request: () => {
      livePersistenceThrottles.add(flush);
      throttle.request();
    },
    flush,
    close: () => {
      livePersistenceThrottles.delete(flush);
      throttle.close();
    },
  };
}
