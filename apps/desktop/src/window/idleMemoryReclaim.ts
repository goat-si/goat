// Perf-R1: idle memory reclamation for the app's own renderer (docs/design/devlog/2026-12-11-perf-r1-desktop-reclaim-compile-cache.md).
//
// A long-lived GOAT window keeps JS heap, Blink (Oilpan / PartitionAlloc) memory and decoded WebCache resources that
// V8 and Blink would give back only under memory pressure. This module decides when giving them back is worth a short
// main-thread pause, and it does so without polling: at rest it holds no timer at all. A single one-shot timer is armed
// only by a candidate event (a thread switch, a closed panel, a stream that went idle, the window hiding or losing
// focus), restarted by later candidates, and gone once it fired. User input never arms a timer; it only holds an armed
// one back until the person has been idle for IDLE_RECLAIM.inputGuardMs.
//
// When the timer fires, the controller asks the renderer for one memory sample and opens a reclaim only when one of four
// gates is open (unused JS heap, JS heap growth over a baseline, Blink growth, reclaimable WebCache). A full reclaim
// (a V8 full GC that also traces Oilpan, then the WebCache) is followed by a cooldown that grows with what the reclaim
// cost, so a large heap is never collected over and over. While the window is hidden and a turn is streaming, only the
// WebCache is cleared; the full GC waits for the stream-idle signal.
//
// Critical memory pressure (pressure(), the low-memory watchdog) skips the quiet window and the gates and keeps the
// cooldown. It waits for input to pause, but at most IDLE_RECLAIM.pressureMaxInputDeferMs, and a request that has to wait
// stays pending on the same one timer.
//
// Pure logic: the clock, the timers and the renderer/debugger ports are injected (idleMemoryReclaimWindow.ts wires
// Electron). Kill switch: GOAT2_RENDERER_IDLE_RECLAIM=0.

const MiB = 1024 * 1024;

export const IDLE_RECLAIM = Object.freeze({
  /** Quiet time after a candidate event while the window is visible. */
  visibleQuietMs: 20_000,
  /** Quiet time after a candidate event while the window is hidden or minimized. */
  hiddenQuietMs: 30_000,
  /** An armed reclaim waits until the last user input is at least this old. */
  inputGuardMs: 10_000,
  minCooldownMs: 30_000,
  maxCooldownMs: 300_000,
  /** How long user input may hold back a reclaim asked for by critical memory pressure. */
  pressureMaxInputDeferMs: 60_000,
  /** Cooldown per millisecond the full reclaim took (a 100 ms GC waits 50 s). */
  cooldownPerReclaimMs: 500,
  unusedHeapBytes: 12 * MiB,
  heapGrowthBytes: 16 * MiB,
  blinkGrowthBytes: 4 * MiB,
  webCacheBytes: 4 * MiB,
  /** Bounded heap-growth fallback: never defer full GC forever while hidden+busy once heap grows past this ceiling. */
  maxDeferredHeapGrowthBytes: 128 * MiB,
  /** Bounded absolute JS heap fallback: override hidden+busy deferral once renderer JS heap reaches this ceiling. */
  maxDeferredHeapUsedBytes: 512 * MiB,
});

/** What may arm the reclaim timer. */
export type ReclaimCandidate = "thread-switch" | "panel-close" | "stream-idle" | "window-hidden" | "window-blur";
/** What the trusted renderer reports (window.goat2Desktop.noteRendererActivity). */
export type RendererActivity = "thread-switch" | "panel-close" | "stream-busy" | "stream-idle";
const RENDERER_ACTIVITIES: ReadonlySet<string> = new Set<RendererActivity>(["thread-switch", "panel-close", "stream-busy", "stream-idle"]);

/** One reading of the renderer's memory, in bytes (preload.cts answers goat2:renderer-memory-probe with it). */
export interface RendererMemorySample {
  readonly heapUsedBytes: number;
  readonly heapTotalBytes: number;
  readonly blinkAllocatedBytes: number;
  /** Sum over WebCache resource kinds of size - liveSize. */
  readonly webCacheReclaimableBytes: number;
}

/** The opportunistic baseline growth is measured against: the lowest reading seen since the last full reclaim. */
export interface ReclaimBaseline {
  readonly heapUsedBytes: number;
  readonly blinkAllocatedBytes: number;
}

export type ReclaimGate = "unused-heap" | "heap-growth" | "blink-growth" | "web-cache" | "memory-pressure";

export interface ReclaimDecision {
  readonly action: "none" | "web-cache" | "full";
  readonly gates: readonly ReclaimGate[];
  /** A heap gate was open but the full reclaim waits for the stream to go idle. */
  readonly deferFull: boolean;
}

export type IdleReclaimOutcome =
  | {
      readonly kind: "skipped";
      /** interrupted: input or a new candidate arrived while the sample was out; the quiet window starts again. */
      readonly reason: "no-sample" | "below-thresholds" | "deferred-while-streaming" | "interrupted";
      readonly gates: readonly ReclaimGate[];
    }
  | { readonly kind: "web-cache"; readonly gates: readonly ReclaimGate[]; readonly deferredFull: boolean; readonly before: RendererMemorySample; readonly after: RendererMemorySample | null }
  | {
      readonly kind: "full";
      readonly gates: readonly ReclaimGate[];
      readonly gcCollected: boolean;
      readonly durationMs: number;
      readonly cooldownMs: number;
      readonly before: RendererMemorySample;
      readonly after: RendererMemorySample | null;
    };

/** clamp(30 s, round(durationMs * 500), 5 min). */
export function reclaimCooldownMs(durationMs: number): number {
  const scaled = Number.isFinite(durationMs) && durationMs > 0 ? Math.round(durationMs * IDLE_RECLAIM.cooldownPerReclaimMs) : 0;
  return Math.min(IDLE_RECLAIM.maxCooldownMs, Math.max(IDLE_RECLAIM.minCooldownMs, scaled));
}

/** The gates a sample opens against the baseline, in a fixed order. */
export function reclaimGates(sample: RendererMemorySample, baseline: ReclaimBaseline): ReclaimGate[] {
  const gates: ReclaimGate[] = [];
  if (sample.heapTotalBytes - sample.heapUsedBytes >= IDLE_RECLAIM.unusedHeapBytes) gates.push("unused-heap");
  if (sample.heapUsedBytes - baseline.heapUsedBytes >= IDLE_RECLAIM.heapGrowthBytes) gates.push("heap-growth");
  if (sample.blinkAllocatedBytes - baseline.blinkAllocatedBytes >= IDLE_RECLAIM.blinkGrowthBytes) gates.push("blink-growth");
  if (sample.webCacheReclaimableBytes >= IDLE_RECLAIM.webCacheBytes) gates.push("web-cache");
  return gates;
}

/**
 * A heap or Blink gate asks for a full reclaim; the WebCache gate alone only clears the WebCache (no GC pause). Hidden
 * while streaming, the full reclaim is deferred and only the WebCache is cleared — up to the bounded heap ceiling
 * (`maxDeferredHeapGrowthBytes` / `maxDeferredHeapUsedBytes`), beyond which full reclaim runs anyway so long-running
 * hidden streams cannot balloon memory unboundedly.
 */
export function decideReclaim(
  sample: RendererMemorySample,
  baseline: ReclaimBaseline,
  state: { readonly hidden: boolean; readonly busy: boolean },
): ReclaimDecision {
  const gates = reclaimGates(sample, baseline);
  const wantsFull = gates.some((gate) => gate !== "web-cache");
  const wantsWebCache = gates.includes("web-cache");
  const exceedsDeferCeiling =
    sample.heapUsedBytes - baseline.heapUsedBytes >= IDLE_RECLAIM.maxDeferredHeapGrowthBytes ||
    sample.heapUsedBytes >= IDLE_RECLAIM.maxDeferredHeapUsedBytes;
  if (wantsFull && state.hidden && state.busy && !exceedsDeferCeiling) {
    return { action: wantsWebCache ? "web-cache" : "none", gates, deferFull: true };
  }
  if (wantsFull) return { action: "full", gates, deferFull: false };
  return { action: wantsWebCache ? "web-cache" : "none", gates, deferFull: false };
}

/** The baseline follows the heap down when it shrank on its own (natural GC); it never moves up between reclaims. */
export function ratchetBaseline(baseline: ReclaimBaseline | null, sample: RendererMemorySample): ReclaimBaseline {
  if (baseline === null) return { heapUsedBytes: sample.heapUsedBytes, blinkAllocatedBytes: sample.blinkAllocatedBytes };
  return {
    heapUsedBytes: Math.min(baseline.heapUsedBytes, sample.heapUsedBytes),
    blinkAllocatedBytes: Math.min(baseline.blinkAllocatedBytes, sample.blinkAllocatedBytes),
  };
}

/** Kill switch: GOAT2_RENDERER_IDLE_RECLAIM=0 turns the whole feature off. */
export function idleReclaimEnabled(env: Readonly<Record<string, string | undefined>>): boolean {
  return env["GOAT2_RENDERER_IDLE_RECLAIM"]?.trim() !== "0";
}

export function parseRendererActivity(value: unknown): RendererActivity | null {
  return typeof value === "string" && RENDERER_ACTIVITIES.has(value) ? (value as RendererActivity) : null;
}

const MAX_SAMPLE_BYTES = 2 ** 50;
const sampleField = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) && value >= 0 && value < MAX_SAMPLE_BYTES ? value : null;

export function parseMemorySample(value: unknown): RendererMemorySample | null {
  if (typeof value !== "object" || value === null) return null;
  const raw = value as Record<string, unknown>;
  const heapUsedBytes = sampleField(raw["heapUsedBytes"]);
  const heapTotalBytes = sampleField(raw["heapTotalBytes"]);
  const blinkAllocatedBytes = sampleField(raw["blinkAllocatedBytes"]);
  const webCacheReclaimableBytes = sampleField(raw["webCacheReclaimableBytes"]);
  if (heapUsedBytes === null || heapTotalBytes === null || blinkAllocatedBytes === null || webCacheReclaimableBytes === null) return null;
  return { heapUsedBytes, heapTotalBytes, blinkAllocatedBytes, webCacheReclaimableBytes };
}

export interface IdleReclaimClock {
  now(): number;
  setTimer(run: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
}

export interface IdleReclaimPorts {
  /** One memory sample from the renderer, or null when it did not answer. */
  sample(): Promise<RendererMemorySample | null>;
  /** Clears Blink's WebCache in the renderer and answers a sample taken afterwards. */
  clearWebCache(): Promise<RendererMemorySample | null>;
  /** A full V8 GC (it traces Oilpan too); false when it could not run. */
  collectGarbage(): Promise<boolean>;
}

export interface IdleReclaimSnapshot {
  readonly hidden: boolean;
  readonly busy: boolean;
  readonly running: boolean;
  readonly deadline: number | null;
  readonly cooldownUntil: number;
  readonly baseline: ReclaimBaseline | null;
  readonly deferredFull: boolean;
}

export interface IdleMemoryReclaimer {
  /** A candidate event: arms (or restarts) the one quiet-window timer. */
  candidate(kind: ReclaimCandidate): void;
  /** A renderer signal: stream-busy only marks the turn busy; stream-idle clears it and is a candidate. */
  activity(kind: RendererActivity): void;
  /** The window was hidden/minimized (true) or shown/restored (false). Never arms a timer by itself. */
  setHidden(hidden: boolean): void;
  /** The page navigated: a new page starts idle, with a fresh baseline. */
  resetRenderer(): void;
  /** User input: holds an armed timer back; never arms one. */
  recordUserInput(): void;
  /**
   * Critical memory pressure: a full reclaim now (true), or as soon as the cooldown and the person's input allow (false).
   * Requests that wait share one.
   */
  pressure(): Promise<boolean>;
  armedTimerCount(): number;
  snapshot(): IdleReclaimSnapshot;
  dispose(): void;
}

export interface IdleMemoryReclaimerOptions {
  readonly clock: IdleReclaimClock;
  readonly ports: IdleReclaimPorts;
  readonly initiallyHidden?: boolean;
  readonly onOutcome?: (outcome: IdleReclaimOutcome) => void;
  readonly onError?: (error: unknown) => void;
}

export function createIdleMemoryReclaimer(options: IdleMemoryReclaimerOptions): IdleMemoryReclaimer {
  const { clock, ports } = options;
  let timer: unknown = null;
  let deadline: number | null = null;
  let hidden = options.initiallyHidden === true;
  let busy = false;
  let running = false;
  let candidateWhileRunning = false;
  let disposed = false;
  let lastInputAt: number | null = null;
  let cooldownUntil = Number.NEGATIVE_INFINITY;
  let baseline: ReclaimBaseline | null = null;
  let deferredFull = false;
  /** When the waiting critical-pressure request was made. */
  let pressureSince: number | null = null;

  const disarm = (): void => {
    if (timer !== null) clock.clearTimer(timer);
    timer = null;
    deadline = null;
  };
  const arm = (delayMs: number): void => {
    disarm();
    const delay = Math.max(0, delayMs);
    deadline = clock.now() + delay;
    timer = clock.setTimer(fire, delay);
  };
  /** How long a critical-pressure request still has to wait; 0 when it may run. */
  const pressureWaitMs = (since: number): number => {
    const now = clock.now();
    const input =
      lastInputAt === null ? 0 : Math.min(lastInputAt + IDLE_RECLAIM.inputGuardMs, since + IDLE_RECLAIM.pressureMaxInputDeferMs) - now;
    return Math.max(0, cooldownUntil - now, input);
  };
  const armQuietWindow = (): void => {
    if (pressureSince !== null) {
      arm(pressureWaitMs(pressureSince));
      return;
    }
    const quiet = hidden ? IDLE_RECLAIM.hiddenQuietMs : IDLE_RECLAIM.visibleQuietMs;
    arm(Math.max(quiet, cooldownUntil - clock.now()));
  };

  function fire(): void {
    timer = null;
    deadline = null;
    if (disposed) return;
    if (pressureSince !== null) {
      const wait = pressureWaitMs(pressureSince);
      if (wait > 0) arm(wait);
      else void start(reclaimUnderPressure);
      return;
    }
    const now = clock.now();
    if (lastInputAt !== null && now - lastInputAt < IDLE_RECLAIM.inputGuardMs) {
      arm(lastInputAt + IDLE_RECLAIM.inputGuardMs - now);
      return;
    }
    if (now < cooldownUntil) {
      arm(cooldownUntil - now);
      return;
    }
    void start(reclaim);
  }

  /** Runs one reclaim; a candidate or a pressure request that is still waiting afterwards gets the timer back. */
  async function start<T>(task: () => Promise<T>): Promise<T | undefined> {
    running = true;
    try {
      return await task();
    } catch (error) {
      options.onError?.(error);
      return undefined;
    } finally {
      running = false;
      if ((candidateWhileRunning || pressureSince !== null) && !disposed) {
        candidateWhileRunning = false;
        armQuietWindow();
      }
    }
  }

  /** Critical memory pressure: no gates, no quiet window and no streaming deferral. */
  async function reclaimUnderPressure(): Promise<boolean> {
    const before = await ports.sample();
    if (disposed) return false;
    if (before === null) {
      // The page did not answer: the request keeps waiting and asks again after the shortest cooldown.
      cooldownUntil = Math.max(cooldownUntil, clock.now() + IDLE_RECLAIM.minCooldownMs);
      options.onOutcome?.({ kind: "skipped", reason: "no-sample", gates: ["memory-pressure"] });
      return false;
    }
    pressureSince = null;
    const webCache: readonly ReclaimGate[] = before.webCacheReclaimableBytes >= IDLE_RECLAIM.webCacheBytes ? ["web-cache"] : [];
    await fullReclaim(before, ["memory-pressure", ...webCache]);
    return true;
  }

  async function reclaim(): Promise<void> {
    const before = await ports.sample();
    if (disposed) return;
    if (before === null) {
      options.onOutcome?.({ kind: "skipped", reason: "no-sample", gates: [] });
      return;
    }
    // The person came back (or switched view) while the sample was out: never pause an active window for a GC.
    const now = clock.now();
    if (candidateWhileRunning || (lastInputAt !== null && now - lastInputAt < IDLE_RECLAIM.inputGuardMs)) {
      candidateWhileRunning = true;
      options.onOutcome?.({ kind: "skipped", reason: "interrupted", gates: [] });
      return;
    }
    const decision = decideReclaim(before, baseline ?? ratchetBaseline(null, before), { hidden, busy });
    baseline = ratchetBaseline(baseline, before);
    if (decision.action === "none") {
      if (decision.deferFull) deferredFull = true;
      options.onOutcome?.({ kind: "skipped", reason: decision.deferFull ? "deferred-while-streaming" : "below-thresholds", gates: decision.gates });
      return;
    }
    if (decision.action === "web-cache") {
      const after = await ports.clearWebCache();
      if (decision.deferFull) deferredFull = true;
      options.onOutcome?.({ kind: "web-cache", gates: decision.gates, deferredFull: decision.deferFull, before, after });
      return;
    }
    await fullReclaim(before, decision.gates);
  }

  async function fullReclaim(before: RendererMemorySample, gates: readonly ReclaimGate[]): Promise<void> {
    const startedAt = clock.now();
    const gcCollected = await ports.collectGarbage();
    const after = gates.includes("web-cache") ? await ports.clearWebCache() : await ports.sample();
    const durationMs = clock.now() - startedAt;
    // A GC that could not run (no debugger) keeps the baseline and any deferral, and retries after the shortest cooldown.
    const cooldownMs = gcCollected ? reclaimCooldownMs(durationMs) : IDLE_RECLAIM.minCooldownMs;
    cooldownUntil = clock.now() + cooldownMs;
    if (gcCollected) {
      deferredFull = false;
      if (after !== null) baseline = ratchetBaseline(null, after);
    }
    options.onOutcome?.({ kind: "full", gates, gcCollected, durationMs, cooldownMs, before, after });
  }

  const candidate = (kind: ReclaimCandidate): void => {
    if (disposed) return;
    if (kind === "window-hidden") hidden = true;
    if (kind === "stream-idle") busy = false;
    if (running) {
      candidateWhileRunning = true;
      return;
    }
    armQuietWindow();
  };

  return {
    candidate,
    activity: (kind) => {
      if (kind === "stream-busy") {
        if (!disposed) busy = true;
        return;
      }
      candidate(kind);
    },
    setHidden: (value) => {
      hidden = value;
    },
    resetRenderer: () => {
      busy = false;
      baseline = null;
      deferredFull = false;
      pressureSince = null;
    },
    recordUserInput: () => {
      lastInputAt = clock.now();
    },
    pressure: async () => {
      if (disposed) return false;
      pressureSince ??= clock.now();
      // A reclaim already under way hands the timer to this request when it ends.
      if (running) return false;
      const wait = pressureWaitMs(pressureSince);
      if (wait > 0) {
        arm(wait);
        return false;
      }
      disarm();
      return (await start(reclaimUnderPressure)) === true;
    },
    armedTimerCount: () => (timer === null ? 0 : 1),
    snapshot: () => ({ hidden, busy, running, deadline, cooldownUntil, baseline, deferredFull }),
    dispose: () => {
      disposed = true;
      disarm();
    },
  };
}
