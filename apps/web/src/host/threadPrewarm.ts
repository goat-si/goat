// Hook 3 (sidebar-thread): bounded speculative thread transcript prewarm using HostClient's
// existing CLOSED_THREADS_KEPT LRU cache. At most one speculative watchThread() is active at a
// time, stops as soon as the thread catches up or hits a 2.5s cap, and releases on idle reclaim.
import type { HostClient } from "./client.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { runRegistryPrewarm } from "../lib/perceivedPerfPrewarmRegistry.ts";

const THREAD_PREWARM_TIMEOUT_MS = 2_500;

interface ActiveSpeculativeWatch {
  readonly key: string;
  readonly cancel: () => void;
}

let nextClientId = 0;
const clientIds = new WeakMap<HostClient, number>();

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
  let id = clientIds.get(client);
  if (id === undefined) clientIds.set(client, id = ++nextClientId);
  const key = `${id}:${threadKey}`;
  void runRegistryPrewarm("sidebar-thread", key, () => {
    const latest = client.getSnapshot();
    if (latest.connection !== "open" || latest.state.threads[threadKey]?.caughtUp === true) return;
    if (activeWatch?.key === key) return;
    cancelActiveSpeculativeWatch();
    return new Promise<void>((resolve, reject) => {
      let settled = false;
      let timer: ReturnType<typeof setTimeout> | null = null;
      let unsubClient: (() => void) | null = null;
      let stopWatch: (() => void) | null = null;

      const finish = (completed: boolean): void => {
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
        if (activeWatch?.key === key) activeWatch = null;
        if (completed) resolve();
        else reject(new Error("thread_prewarm_cancelled"));
      };

      activeWatch = { key, cancel: () => finish(false) };
      stopWatch = client.watchThread(threadKey);
      unsubClient = client.subscribe(() => {
        if (client.getSnapshot().state.threads[threadKey]?.caughtUp === true) {
          finish(true);
        }
      });
      if (client.getSnapshot().state.threads[threadKey]?.caughtUp === true) {
        finish(true);
        return;
      }
      timer = setTimeout(() => finish(false), THREAD_PREWARM_TIMEOUT_MS);
    });
  }).catch(() => undefined);
}
