// Main-process V8 idle_heap_reclaim controller (PRD Part 5):
// - Event-driven (0 Hz at rest): arms a single debounced .unref() timer only on idle candidates.
// - Lazily acquires a private single-shot V8 GC handle via v8.setFlagsFromString("--expose_gc") inside a
//   try/finally that immediately clears the flag, so globalThis.gc is NEVER exposed and no CLI flag is set.
// - Adaptive cooldown (60s normal, 300s backoff when < 4 MiB freed) prevents GC thrashing.
import * as v8 from "node:v8";
import * as vm from "node:vm";

export type MainIdleHeapCandidate =
  | "window-hidden"
  | "window-blur"
  | "renderer-reclaimed"
  | "memory-watchdog";

export interface MainIdleHeapClock {
  now(): number;
  setTimer(run: () => void, delayMs: number): unknown;
  clearTimer(handle: unknown): void;
}

export interface MainIdleHeapReclaimResult {
  readonly reclaimed: boolean;
  readonly beforeBytes: number;
  readonly afterBytes: number;
  readonly freedBytes: number;
  readonly durationMs: number;
  readonly skippedReason?: string;
}

export interface MainIdleHeapReclaimStats {
  readonly enabled: boolean;
  readonly reclaimCount: number;
  readonly totalFreedBytes: number;
  readonly lastReclaimAt: number | null;
  readonly cooldownMs: number;
  readonly currentHeapUsedBytes: number;
}

export interface MainIdleHeapReclaimOptions {
  readonly enabled: boolean;
  readonly log: (line: string) => void;
  readonly debounceMs?: number;
  readonly heapThresholdBytes?: number;
  readonly minFreedBytes?: number;
  readonly normalCooldownMs?: number;
  readonly backoffCooldownMs?: number;
  readonly getHeapUsedBytes?: () => number;
  readonly runGc?: () => void;
  readonly clock?: MainIdleHeapClock;
}

export interface MainIdleHeapReclaim {
  noteCandidate(reason: MainIdleHeapCandidate): void;
  noteActivity(): void;
  /** An explicit request (the memory.reclaimNow RPC): runs at once, past the cooldown and the heap threshold. */
  reclaimNow(reason: string): MainIdleHeapReclaimResult;
  /**
   * Memory pressure (the low-memory watchdog). Keeps the cooldown and the heap threshold: pressure is measured in native
   * memory, which a GC of a small V8 heap cannot give back, so it may repeat for as long as the app runs.
   */
  reclaimUnderPressure(reason: string): MainIdleHeapReclaimResult;
  stats(): MainIdleHeapReclaimStats;
  dispose(): void;
}

const DEFAULT_DEBOUNCE_MS = 3_000;
const DEFAULT_HEAP_THRESHOLD_BYTES = 96 * 1024 * 1024;
const DEFAULT_MIN_FREED_BYTES = 4 * 1024 * 1024;
const DEFAULT_NORMAL_COOLDOWN_MS = 60_000;
const DEFAULT_BACKOFF_COOLDOWN_MS = 300_000;

export function mainIdleHeapReclaimEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const raw = env.GOAT2_MAIN_IDLE_HEAP_RECLAIM?.trim().toLowerCase();
  return raw !== "0" && raw !== "false" && raw !== "off";
}

let cachedPrivateGc: (() => void) | null | undefined;

function acquirePrivateV8Gc(): (() => void) | null {
  if (cachedPrivateGc !== undefined) return cachedPrivateGc;
  try {
    v8.setFlagsFromString("--expose_gc");
    try {
      const candidate = vm.runInNewContext("gc");
      cachedPrivateGc = typeof candidate === "function" ? (candidate as () => void) : null;
    } finally {
      v8.setFlagsFromString("--no-expose_gc");
    }
  } catch {
    cachedPrivateGc = null;
  }
  return cachedPrivateGc;
}

const defaultClock: MainIdleHeapClock = {
  now: () => Date.now(),
  setTimer: (run, delayMs) => {
    const handle = setTimeout(run, delayMs);
    if (typeof handle === "object" && handle !== null && "unref" in handle && typeof handle.unref === "function") {
      handle.unref();
    }
    return handle;
  },
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

const mib = (bytes: number): string => (bytes / (1024 * 1024)).toFixed(1);

export function createMainIdleHeapReclaim(options: MainIdleHeapReclaimOptions): MainIdleHeapReclaim {
  const clock = options.clock ?? defaultClock;
  const debounceMs = Math.max(0, options.debounceMs ?? DEFAULT_DEBOUNCE_MS);
  const heapThresholdBytes = Math.max(0, options.heapThresholdBytes ?? DEFAULT_HEAP_THRESHOLD_BYTES);
  const minFreedBytes = Math.max(0, options.minFreedBytes ?? DEFAULT_MIN_FREED_BYTES);
  const normalCooldownMs = Math.max(1_000, options.normalCooldownMs ?? DEFAULT_NORMAL_COOLDOWN_MS);
  const backoffCooldownMs = Math.max(normalCooldownMs, options.backoffCooldownMs ?? DEFAULT_BACKOFF_COOLDOWN_MS);
  const getHeapUsedBytes = options.getHeapUsedBytes ?? (() => v8.getHeapStatistics().used_heap_size);

  let timer: unknown | null = null;
  let disposed = false;
  let reclaimCount = 0;
  let totalFreedBytes = 0;
  let lastReclaimAt: number | null = null;
  let cooldownMs = normalCooldownMs;

  if (!options.enabled) {
    options.log("main idle_heap_reclaim: off (GOAT2_MAIN_IDLE_HEAP_RECLAIM=0)");
  }

  const clearTimer = (): void => {
    if (timer === null) return;
    clock.clearTimer(timer);
    timer = null;
  };

  const inCooldown = (nowMs: number): boolean => {
    if (lastReclaimAt === null) return false;
    const elapsed = nowMs - lastReclaimAt;
    // Backward clock jumps do not wedge the controller.
    if (elapsed < 0) return false;
    return elapsed < cooldownMs;
  };

  const executeReclaim = (reason: string, force: boolean): MainIdleHeapReclaimResult => {
    const beforeBytes = getHeapUsedBytes();
    if (!options.enabled || disposed) {
      return { reclaimed: false, beforeBytes, afterBytes: beforeBytes, freedBytes: 0, durationMs: 0, skippedReason: "disabled" };
    }
    const nowMs = clock.now();
    if (!force && inCooldown(nowMs)) {
      return { reclaimed: false, beforeBytes, afterBytes: beforeBytes, freedBytes: 0, durationMs: 0, skippedReason: "cooldown" };
    }
    if (!force && beforeBytes < heapThresholdBytes) {
      return { reclaimed: false, beforeBytes, afterBytes: beforeBytes, freedBytes: 0, durationMs: 0, skippedReason: "below_threshold" };
    }
    const gcFn = options.runGc ?? acquirePrivateV8Gc();
    if (!gcFn) {
      return { reclaimed: false, beforeBytes, afterBytes: beforeBytes, freedBytes: 0, durationMs: 0, skippedReason: "gc_unavailable" };
    }
    const startMs = clock.now();
    try {
      gcFn();
    } catch (error) {
      options.log("main idle_heap_reclaim failed: " + String(error));
      return { reclaimed: false, beforeBytes, afterBytes: beforeBytes, freedBytes: 0, durationMs: 0, skippedReason: "gc_error" };
    }
    const afterBytes = getHeapUsedBytes();
    const durationMs = Math.max(0, clock.now() - startMs);
    const freedBytes = Math.max(0, beforeBytes - afterBytes);
    reclaimCount += 1;
    totalFreedBytes += freedBytes;
    lastReclaimAt = clock.now();
    cooldownMs = freedBytes < minFreedBytes ? backoffCooldownMs : normalCooldownMs;
    options.log(
      `main idle_heap_reclaim (${reason}): ${mib(beforeBytes)}->${mib(afterBytes)} MiB (freed ${mib(freedBytes)} MiB) in ${Math.round(durationMs)} ms, next cooldown ${Math.round(cooldownMs / 1000)} s`,
    );
    return { reclaimed: true, beforeBytes, afterBytes, freedBytes, durationMs };
  };

  return {
    noteCandidate(reason) {
      if (!options.enabled || disposed || timer !== null) return;
      const nowMs = clock.now();
      if (inCooldown(nowMs)) return;
      if (getHeapUsedBytes() < heapThresholdBytes) return;
      timer = clock.setTimer(() => {
        timer = null;
        executeReclaim(reason, false);
      }, debounceMs);
    },

    noteActivity() {
      clearTimer();
    },

    reclaimNow(reason) {
      clearTimer();
      return executeReclaim(reason, true);
    },

    reclaimUnderPressure(reason) {
      return executeReclaim(reason, false);
    },

    stats() {
      return {
        enabled: options.enabled,
        reclaimCount,
        totalFreedBytes,
        lastReclaimAt,
        cooldownMs,
        currentHeapUsedBytes: getHeapUsedBytes(),
      };
    },

    dispose() {
      disposed = true;
      clearTimer();
    },
  };
}
