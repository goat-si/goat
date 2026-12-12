import { FRAME_BUDGET_120HZ_MS, createLatencyRing, type LatencyRing, type LatencySummary } from "./latencyRing";
import { perfNow } from "./perfClock";

/**
 * Part 12 tap-to-paint marks: NAV-01 workspace tab switch, NAV-02 GOAT Bot open, NAV-03 GOAT Bot -> thread,
 * NAV-04 Home or sidebar -> thread.
 */
export type NavMarkId = "NAV-01" | "NAV-02" | "NAV-03" | "NAV-04";

const NAV_MARK_IDS: ReadonlyArray<NavMarkId> = ["NAV-01", "NAV-02", "NAV-03", "NAV-04"];
/** Streamed chunk arrival -> the frame that painted it (the earliest chunk of each frame batch). */
export const STREAM_BATCH_METRIC = "STREAM-BATCH";
/**
 * STREAM-BATCH budget: two 120 Hz frames. The paint end point (two animation frames after the update) lands at
 * least one frame after the chunk, so a batch painted in the next frame measures up to two frames. Navigation and
 * route metrics have no frame budget here: their targets belong to the Part 12 lanes that change those paths.
 */
const STREAM_BATCH_BUDGET_MS = 2 * FRAME_BUDGET_120HZ_MS;
/** A navigation mark still open after this long was abandoned (no paint, or the app went to the background). */
const NAV_MARK_TIMEOUT_MS = 10_000;
/** 2048 samples per metric (16 KB): enough for a p99 that rests on about 20 samples above it. */
const RING_CAPACITY = 2048;
/** Below this many samples a p99 sits within a handful of the slowest samples; reports flag it as unreliable. */
const MIN_SAMPLES_FOR_P99 = 1000;

interface TraceState {
  readonly startedAtMs: number;
  readonly rings: Map<string, LatencyRing>;
  readonly abandoned: Map<string, number>;
  readonly openNav: Map<NavMarkId, number>;
  streamPendingSinceMs: number | null;
  streamPendingChunks: number;
  streamChunks: number;
  streamBatches: number;
  maxChunksPerBatch: number;
}

// Off is the null state: no rings, no maps, and every mark returns after one comparison.
let trace: TraceState | null = null;

function createTraceState(): TraceState {
  return {
    startedAtMs: perfNow(),
    rings: new Map(),
    abandoned: new Map(),
    openNav: new Map(),
    streamPendingSinceMs: null,
    streamPendingChunks: 0,
    streamChunks: 0,
    streamBatches: 0,
    maxChunksPerBatch: 0,
  };
}

function ringFor(state: TraceState, metric: string): LatencyRing {
  let ring = state.rings.get(metric);
  if (ring === undefined) {
    ring = createLatencyRing(RING_CAPACITY);
    state.rings.set(metric, ring);
  }
  return ring;
}

function abandon(state: TraceState, metric: string): void {
  state.abandoned.set(metric, (state.abandoned.get(metric) ?? 0) + 1);
}

export function isPerfTracingEnabled(): boolean {
  return trace !== null;
}

/** Turning tracing on starts empty; turning it off drops every sample. */
export function setPerfTracingEnabled(enabled: boolean): void {
  if (enabled === (trace !== null)) return;
  trace = enabled ? createTraceState() : null;
}

/** Drops every sample and open mark, keeping tracing on when it was on. */
export function resetPerfTrace(): void {
  if (trace !== null) trace = createTraceState();
}

/** Records one latency sample under a named metric (for example a route group's tap-to-paint). */
export function recordPerfLatency(metric: string, ms: number): void {
  const state = trace;
  if (state === null) return;
  ringFor(state, metric).push(ms);
}

/**
 * The tap: opens a mark. A mark of the same id still open was abandoned. NAV-02..04 come from the root-stack
 * tracer (navigationTrace.ts); other call sites mark NAV-01 (workspace tab switch).
 */
export function beginNavMark(id: NavMarkId, atMs?: number): void {
  const state = trace;
  if (state === null) return;
  if (state.openNav.has(id)) abandon(state, id);
  state.openNav.set(id, atMs ?? perfNow());
}

/** The paint: closes the open mark of this id and records tap-to-paint; no open mark records nothing. */
export function markNavPainted(id: NavMarkId, atMs?: number): void {
  const state = trace;
  if (state === null) return;
  const startedAtMs = state.openNav.get(id);
  if (startedAtMs === undefined) return;
  state.openNav.delete(id);
  const elapsed = (atMs ?? perfNow()) - startedAtMs;
  if (elapsed > NAV_MARK_TIMEOUT_MS) abandon(state, id);
  else ringFor(state, id).push(elapsed);
}

/** A streamed chunk reached the client; the batch's latency runs from its earliest chunk. */
export function noteStreamChunk(atMs?: number): void {
  const state = trace;
  if (state === null) return;
  if (state.streamPendingSinceMs === null) state.streamPendingSinceMs = atMs ?? perfNow();
  state.streamPendingChunks += 1;
}

/** A frame painted the chunks noted since the previous frame: records one frame-batch latency sample. */
export function noteStreamFramePainted(atMs?: number): void {
  const state = trace;
  if (state === null || state.streamPendingSinceMs === null) return;
  ringFor(state, STREAM_BATCH_METRIC).push((atMs ?? perfNow()) - state.streamPendingSinceMs);
  state.streamChunks += state.streamPendingChunks;
  state.streamBatches += 1;
  state.maxChunksPerBatch = Math.max(state.maxChunksPerBatch, state.streamPendingChunks);
  state.streamPendingSinceMs = null;
  state.streamPendingChunks = 0;
}

export interface PerfMetricReport extends LatencySummary {
  readonly abandoned: number;
  /** Whether count reaches MIN_SAMPLES_FOR_P99; gate qualification on p99 only when true. */
  readonly p99Reliable: boolean;
}

export interface PerfReport {
  readonly schema: "goat.mobile.perf.v1";
  readonly enabled: boolean;
  /** Wall-clock capture time, for matching a report to a device session. */
  readonly capturedAt: string;
  /** Monotonic milliseconds since tracing was turned on or reset. */
  readonly windowMs: number;
  /** One 120 Hz frame; STREAM-BATCH's budget is two of them (see each metric's budgetMs). */
  readonly frameBudgetMs: number;
  /** Nearest rank (the smallest held sample with at least p% of samples at or below it): always a measured value. */
  readonly percentileMethod: "nearest-rank";
  readonly ringCapacity: number;
  /** NAV-01..04 and STREAM-BATCH are always present (count 0 when nothing was measured). */
  readonly metrics: Readonly<Record<string, PerfMetricReport>>;
  /** Marks begun and not yet painted at capture time. */
  readonly openNavMarks: ReadonlyArray<NavMarkId>;
  readonly stream: {
    readonly chunks: number;
    readonly batches: number;
    readonly maxChunksPerBatch: number;
  };
  readonly context: Readonly<Record<string, unknown>>;
}

/** A JSON-ready summary of every metric, for release-device qualification runs. */
export function exportPerfReport(context: Readonly<Record<string, unknown>> = {}): PerfReport {
  const state = trace;
  const metrics: Record<string, PerfMetricReport> = {};
  const names = new Set<string>([...NAV_MARK_IDS, STREAM_BATCH_METRIC, ...(state?.rings.keys() ?? [])]);
  for (const name of [...names].sort()) {
    const budgetMs = name === STREAM_BATCH_METRIC ? STREAM_BATCH_BUDGET_MS : null;
    const summary = (state?.rings.get(name) ?? createLatencyRing(1)).summary(budgetMs);
    metrics[name] = {
      ...summary,
      abandoned: state?.abandoned.get(name) ?? 0,
      p99Reliable: summary.count >= MIN_SAMPLES_FOR_P99,
    };
  }
  return {
    schema: "goat.mobile.perf.v1",
    enabled: state !== null,
    capturedAt: new Date().toISOString(),
    windowMs: state === null ? 0 : perfNow() - state.startedAtMs,
    frameBudgetMs: FRAME_BUDGET_120HZ_MS,
    percentileMethod: "nearest-rank",
    ringCapacity: RING_CAPACITY,
    metrics,
    openNavMarks: state === null ? [] : [...state.openNav.keys()].sort(),
    stream: {
      chunks: state?.streamChunks ?? 0,
      batches: state?.streamBatches ?? 0,
      maxChunksPerBatch: state?.maxChunksPerBatch ?? 0,
    },
    context,
  };
}
