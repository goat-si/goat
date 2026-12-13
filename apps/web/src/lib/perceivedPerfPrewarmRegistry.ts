// Lazy-loaded registry backing runPerceivedPerfPrewarm() so registry state, LRU bookkeeping,
// and counters stay out of the initial entry / first-frame JS bundle until a hover intent fires.
import {
  allowsSpeculativeLoad,
  navigatorConnection,
  type ConnectionHints,
} from "./hoverPrefetch.ts";
import { registerIdleReclaimer } from "./idleMemoryReclaim.ts";
import { PERCEIVED_PERF_HOOK_IDS, type PerceivedPerfHookId } from "./perceivedPerfPrewarm.ts";

export interface PerceivedPerfHookCounters {
  readonly triggered: number;
  readonly deduped: number;
  readonly skippedByNetwork: number;
  readonly reclaimed: number;
}

export type PerceivedPerfPrewarmStats = Readonly<Record<PerceivedPerfHookId, PerceivedPerfHookCounters>>;

interface MutableCounters {
  triggered: number;
  deduped: number;
  skippedByNetwork: number;
  reclaimed: number;
}

export interface PrewarmRegistry {
  prewarm(hook: PerceivedPerfHookId, key: string, task: () => void | Promise<unknown>): Promise<void>;
  reclaim(): number;
  stats(): PerceivedPerfPrewarmStats;
  reset(): void;
}

export interface PrewarmRegistryOptions {
  readonly maxCompletedEntries?: number | undefined;
  readonly connection?: (() => ConnectionHints | null | undefined) | undefined;
}

const DEFAULT_MAX_COMPLETED_ENTRIES = 128;

export function createPrewarmRegistry(options?: PrewarmRegistryOptions): PrewarmRegistry {
  const max = Math.max(1, options?.maxCompletedEntries ?? DEFAULT_MAX_COMPLETED_ENTRIES);
  const conn = options?.connection ?? navigatorConnection;
  const inFlight = new Map<string, Promise<void>>();
  const done = new Map<string, PerceivedPerfHookId>();
  let counts: Partial<Record<PerceivedPerfHookId, MutableCounters>> = {};
  const counterOf = (h: PerceivedPerfHookId): MutableCounters =>
    (counts[h] ??= { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 });
  const touch = (k: string, h: PerceivedPerfHookId): void => {
    done.delete(k);
    done.set(k, h);
    if (done.size > max) {
      const oldest = done.keys().next().value;
      if (oldest !== undefined) done.delete(oldest);
    }
  };
  return {
    prewarm(hook, key, task) {
      const k = `${hook}:${key}`;
      const active = inFlight.get(k);
      if (active) return (counterOf(hook).deduped++, active);
      if (done.has(k)) return (touch(k, hook), counterOf(hook).deduped++, Promise.resolve());
      if (!allowsSpeculativeLoad(conn())) return (counterOf(hook).skippedByNetwork++, Promise.resolve());
      counterOf(hook).triggered++;
      let run: Promise<void>;
      try {
        run = Promise.resolve(task()).then(
          () => (inFlight.delete(k), touch(k, hook)),
          (err: unknown) => {
            inFlight.delete(k);
            throw err;
          },
        );
      } catch (err) {
        return Promise.reject(err);
      }
      inFlight.set(k, run);
      return run;
    },
    reclaim() {
      let n = 0;
      for (const h of done.values()) (counterOf(h).reclaimed++, n++);
      done.clear();
      return n;
    },
    stats() {
      return Object.fromEntries(PERCEIVED_PERF_HOOK_IDS.map((id) => [id, { ...counterOf(id) }])) as PerceivedPerfPrewarmStats;
    },
    reset() {
      inFlight.clear();
      done.clear();
      counts = {};
    },
  };
}

let defaultRegistry: PrewarmRegistry | null = null;

export function runRegistryPrewarm(
  hook: PerceivedPerfHookId,
  key: string,
  task: () => void | Promise<unknown>,
): Promise<void> {
  if (!defaultRegistry) {
    const reg = (defaultRegistry = createPrewarmRegistry());
    registerIdleReclaimer((pass) => {
      if (pass.reason.startsWith("window-") || pass.reason === "memory-watchdog") reg.reclaim();
    });
  }
  return defaultRegistry.prewarm(hook, key, task);
}
