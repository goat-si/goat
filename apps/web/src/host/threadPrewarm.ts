// Hook 3 (sidebar-thread): bounded speculative thread transcript prewarm using HostClient's
// existing CLOSED_THREADS_KEPT LRU cache. At most one speculative watchThread() is active at a
// time, stops as soon as the thread catches up or hits a 2.5s cap, and releases on idle reclaim.
import type { HostClient } from "./client.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm.ts";

const THREAD_PREWARM_TIMEOUT_MS = 2_500;

interface ActiveSpeculativeWatch {
  readonly key: string;
  readonly cancel: () => void;
}

let activeWatch: ActiveSpeculativeWatch | null = null;
let reclaimerRegistered = false;

function cancelActiveSpeculativeWatch(): void {
  if (activeWatch === null) return;
  const current = activeWatch;
  activeWatch = null;
  current.cancel();
}

function ensureReclaimer(): void {
  if (reclaimerRegistered) return;
  reclaimerRegistered = true;
  registerIdleReclaimer((pass) => {
    if (pass.reason === "window-hidden" || pass.reason === "window-blur" || pass.reason === "memory-watchdog") {
      cancelActiveSpeculativeWatch();
    }
  });
}

/**
 * Speculatively warm a thread's transcript in HostClient's closed-thread LRU cache so clicking it
 * renders without waiting for an initial subscribe_thread round-trip.
 */
export function prewarmSidebarThread(client: HostClient | null | undefined, threadKey: string): void {
  if (!client || threadKey.length === 0) return;
  const snap = client.getSnapshot();
  if (snap.connection !== "open") return;
  if (snap.state.threads[threadKey]?.caughtUp === true) return;
  ensureReclaimer();
  void runPerceivedPerfPrewarm("sidebar-thread", threadKey, () => {
    const latest = client.getSnapshot();
    if (latest.connection !== "open" || latest.state.threads[threadKey]?.caughtUp === true) return;
    if (activeWatch?.key === threadKey) return;
    cancelActiveSpeculativeWatch();
    return new Promise<void>((resolve) => {
      let settled = false;
      let timer: ReturnType<typeof setTimeout> | null = null;
      let unsubClient: (() => void) | null = null;
      let stopWatch: (() => void) | null = null;

      const finish = (): void => {
        if (settled) return;
        settled = true;
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }
        unsubClient?.();
        unsubClient = null;
        stopWatch?.();
        stopWatch = null;
        if (activeWatch?.key === threadKey) activeWatch = null;
        resolve();
      };

      activeWatch = { key: threadKey, cancel: finish };
      stopWatch = client.watchThread(threadKey);
      unsubClient = client.subscribe(() => {
        if (client.getSnapshot().state.threads[threadKey]?.caughtUp === true) {
          finish();
        }
      });
      if (client.getSnapshot().state.threads[threadKey]?.caughtUp === true) {
        finish();
        return;
      }
      timer = setTimeout(finish, THREAD_PREWARM_TIMEOUT_MS);
    });
  }).catch(() => undefined);
}

/** Test-only cleanup for any active speculative thread watch. */
export function resetThreadPrewarmForTests(): void {
  cancelActiveSpeculativeWatch();
}
