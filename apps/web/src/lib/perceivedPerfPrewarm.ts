// Unified 6-hook perceived-performance prewarm registry (PRD Part 5):
//   1. folded-turn      — folded turn summary expand prefetch
//   2. rail-destination — workspace rail destination chunk prewarm
//   3. sidebar-thread   — thread/bot row speculative route & transcript prewarm
//   4. right-panel-tab  — inactive right-panel tab (browser/device) chunk prewarm
//   5. settings-section — settings nav section chunk prewarm
//   6. composer-palette — command palette / new-bot dialog chunk prewarm
//
// Strictly L2-kit: zero L3/L4 imports, zero background polling timers, network-aware via
// allowsSpeculativeLoad(), LRU-bounded completed cache, and idle-memory-reclaim integrated.
import {
  allowsSpeculativeLoad,
  HOVER_PREFETCH_DELAY_MS,
  navigatorConnection,
  type ConnectionHints,
} from "./hoverPrefetch.ts";
import { registerIdleReclaimer } from "./idleMemoryReclaim.ts";

export const PERCEIVED_PERF_HOOK_IDS = [
  "folded-turn",
  "rail-destination",
  "sidebar-thread",
  "right-panel-tab",
  "settings-section",
  "composer-palette",
] as const;

export type PerceivedPerfHookId = (typeof PERCEIVED_PERF_HOOK_IDS)[number];

/** Hover/focus dwell before each speculative hook fires. */
export const PERCEIVED_PERF_HOOK_DELAY_MS: Readonly<Record<PerceivedPerfHookId, number>> = {
  "folded-turn": HOVER_PREFETCH_DELAY_MS,
  "rail-destination": 90,
  "sidebar-thread": HOVER_PREFETCH_DELAY_MS,
  "right-panel-tab": 80,
  "settings-section": 90,
  "composer-palette": 60,
};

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

function createEmptyCounters(): Record<PerceivedPerfHookId, MutableCounters> {
  return {
    "folded-turn": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
    "rail-destination": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
    "sidebar-thread": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
    "right-panel-tab": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
    "settings-section": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
    "composer-palette": { triggered: 0, deduped: 0, skippedByNetwork: 0, reclaimed: 0 },
  };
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
  const maxCompleted = Math.max(1, options?.maxCompletedEntries ?? DEFAULT_MAX_COMPLETED_ENTRIES);
  const connection = options?.connection ?? navigatorConnection;
  const inFlight = new Map<string, Promise<void>>();
  const completed = new Map<string, PerceivedPerfHookId>();
  let counters = createEmptyCounters();

  const touchCompleted = (entryKey: string, hook: PerceivedPerfHookId): void => {
    completed.delete(entryKey);
    completed.set(entryKey, hook);
    while (completed.size > maxCompleted) {
      const oldest = completed.keys().next().value;
      if (oldest === undefined) break;
      completed.delete(oldest);
    }
  };

  return {
    prewarm(hook, key, task) {
      const entryKey = `${hook}:${key}`;
      const existing = inFlight.get(entryKey);
      if (existing) {
        counters[hook].deduped += 1;
        return existing;
      }
      if (completed.has(entryKey)) {
        touchCompleted(entryKey, hook);
        counters[hook].deduped += 1;
        return Promise.resolve();
      }
      if (!allowsSpeculativeLoad(connection())) {
        counters[hook].skippedByNetwork += 1;
        return Promise.resolve();
      }
      counters[hook].triggered += 1;
      let run: Promise<void>;
      try {
        run = Promise.resolve(task()).then(
          () => {
            inFlight.delete(entryKey);
            touchCompleted(entryKey, hook);
          },
          (error: unknown) => {
            inFlight.delete(entryKey);
            throw error;
          },
        );
      } catch (error) {
        return Promise.reject(error);
      }
      inFlight.set(entryKey, run);
      return run;
    },

    reclaim() {
      let count = 0;
      for (const hook of completed.values()) {
        counters[hook].reclaimed += 1;
        count += 1;
      }
      completed.clear();
      return count;
    },

    stats() {
      const snapshot = createEmptyCounters();
      for (const id of PERCEIVED_PERF_HOOK_IDS) {
        snapshot[id] = { ...counters[id] };
      }
      return snapshot;
    },

    reset() {
      inFlight.clear();
      completed.clear();
      counters = createEmptyCounters();
    },
  };
}

const defaultRegistry = createPrewarmRegistry();
let idleReclaimerRegistered = false;

function ensureDefaultIdleReclaimer(): void {
  if (idleReclaimerRegistered) return;
  idleReclaimerRegistered = true;
  registerIdleReclaimer((pass) => {
    if (pass.reason === "window-hidden" || pass.reason === "window-blur" || pass.reason === "memory-watchdog") {
      defaultRegistry.reclaim();
    }
  });
}

/** Run a deduplicated, network-aware speculative prewarm task on the shared registry. */
export function runPerceivedPerfPrewarm(
  hook: PerceivedPerfHookId,
  key: string,
  task: () => void | Promise<unknown>,
): Promise<void> {
  ensureDefaultIdleReclaimer();
  return defaultRegistry.prewarm(hook, key, task);
}

/** Snapshot of per-hook prewarm counters for diagnostics and tests. */
export function getPerceivedPerfPrewarmStats(): PerceivedPerfPrewarmStats {
  return defaultRegistry.stats();
}

/** Reset default registry caches and counters (tests only). */
export function resetPerceivedPerfPrewarmForTests(): void {
  defaultRegistry.reset();
}

/** Keyboard focus only: a click focuses its control too, and that click loads by itself. */
export function isPrewarmFocusVisible(element: Element): boolean {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

export interface PrewarmRequiredHandlers {
  readonly onPointerEnter: (event: { readonly pointerType?: string; readonly currentTarget: Element }) => void;
  readonly onPointerLeave: (event: { readonly currentTarget: Element }) => void;
  readonly onPointerDown: (event?: unknown) => void;
  readonly onFocus: (event: { readonly currentTarget: Element }) => void;
  readonly onBlur: (event?: unknown) => void;
}

export interface PrewarmElementHandlers {
  readonly onPointerEnter?: ((event: { readonly pointerType?: string; readonly currentTarget: Element }) => void) | undefined;
  readonly onPointerLeave?: ((event: { readonly currentTarget: Element }) => void) | undefined;
  readonly onPointerDown?: ((event?: unknown) => void) | undefined;
  readonly onFocus?: ((event: { readonly currentTarget: Element }) => void) | undefined;
  readonly onBlur?: ((event?: unknown) => void) | undefined;
}

export interface PrewarmIntentController {
  readonly containerRef: (node: Element | null) => () => void;
  readonly cancel: () => void;
  readonly propsFor: (key: string, enabled?: boolean) => PrewarmRequiredHandlers;
}

/**
 * Shared hover/focus intent controller for lists (rail destinations, settings sections, bot rows).
 * Keeps at most one active timer across the whole list so sweeping across items never fans out work.
 */
export function createPrewarmIntentController(
  hook: PerceivedPerfHookId,
  onTrigger: (key: string) => void,
  options?: { readonly delayMs?: number | undefined; readonly connection?: (() => ConnectionHints | null | undefined) | undefined },
): PrewarmIntentController {
  const delayMs = options?.delayMs ?? PERCEIVED_PERF_HOOK_DELAY_MS[hook];
  const connection = options?.connection ?? navigatorConnection;
  let pending: { readonly key: string; readonly timer: ReturnType<typeof setTimeout> } | null = null;

  const cancel = (): void => {
    if (pending === null) return;
    clearTimeout(pending.timer);
    pending = null;
  };

  const arm = (key: string): void => {
    if (pending !== null && pending.key === key) return;
    cancel();
    if (!allowsSpeculativeLoad(connection())) return;
    const timer = setTimeout(() => {
      pending = null;
      if (allowsSpeculativeLoad(connection())) onTrigger(key);
    }, delayMs);
    pending = { key, timer };
  };

  const propsFor = (key: string, enabled = true): PrewarmRequiredHandlers => ({
    onPointerEnter: (event) => {
      if (enabled && event.pointerType !== "touch") arm(key);
    },
    onPointerLeave: (event) => {
      if (pending?.key === key && !isPrewarmFocusVisible(event.currentTarget)) cancel();
    },
    onPointerDown: () => {
      cancel();
    },
    onFocus: (event) => {
      if (enabled && isPrewarmFocusVisible(event.currentTarget)) arm(key);
    },
    onBlur: () => {
      if (pending?.key === key) cancel();
    },
  });

  return {
    containerRef: () => cancel,
    cancel,
    propsFor,
  };
}

/** Chain prewarm handlers after existing element handlers without clobbering either side. */
export function composePrewarmProps<T extends Record<string, unknown>>(
  existing: T | undefined,
  prewarm: PrewarmElementHandlers,
): T & PrewarmElementHandlers {
  const base = (existing ?? {}) as T & PrewarmElementHandlers;
  return {
    ...base,
    onPointerEnter: (event) => {
      base.onPointerEnter?.(event);
      prewarm.onPointerEnter?.(event);
    },
    onPointerLeave: (event) => {
      base.onPointerLeave?.(event);
      prewarm.onPointerLeave?.(event);
    },
    onPointerDown: (event) => {
      base.onPointerDown?.(event);
      prewarm.onPointerDown?.(event);
    },
    onFocus: (event) => {
      base.onFocus?.(event);
      prewarm.onFocus?.(event);
    },
    onBlur: (event) => {
      base.onBlur?.(event);
      prewarm.onBlur?.(event);
    },
  };
}
