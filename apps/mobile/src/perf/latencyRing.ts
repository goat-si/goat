/** One frame at 120 Hz (ProMotion): the budget a streamed batch or a navigation paint should fit in. */
export const FRAME_BUDGET_120HZ_MS = 1000 / 120;

const DEFAULT_RING_CAPACITY = 1024;

export interface LatencySummary {
  /** Samples held now (at most the ring's capacity). */
  readonly count: number;
  /** Samples ever accepted, including the ones the ring has since overwritten. */
  readonly recorded: number;
  readonly overwritten: number;
  /** Non-finite or negative values refused by push. */
  readonly rejected: number;
  readonly min: number | null;
  readonly max: number | null;
  readonly mean: number | null;
  readonly p50: number | null;
  readonly p95: number | null;
  readonly p99: number | null;
  /** Null for a metric with no budget of its own. */
  readonly budgetMs: number | null;
  /** Held samples above budgetMs (null without a budget). */
  readonly overBudget: number | null;
}

export interface LatencyRing {
  readonly capacity: number;
  readonly push: (ms: number) => void;
  readonly summary: (budgetMs?: number | null) => LatencySummary;
  readonly clear: () => void;
}

/** Nearest-rank percentile of an ascending array: the smallest sample with at least p% of samples at or below it. */
export function nearestRankPercentile(sorted: ArrayLike<number>, p: number): number | null {
  if (sorted.length === 0) return null;
  const rank = Math.min(sorted.length, Math.max(1, Math.ceil((p / 100) * sorted.length)));
  return sorted[rank - 1] ?? null;
}

/**
 * Fixed-capacity latency ring: push is O(1) and allocation-free; the oldest sample is overwritten when full.
 * Percentiles are computed only when a summary is asked for.
 */
export function createLatencyRing(capacity: number = DEFAULT_RING_CAPACITY): LatencyRing {
  const size = Math.max(1, Math.floor(capacity));
  const samples = new Float64Array(size);
  let next = 0;
  let held = 0;
  let recorded = 0;
  let rejected = 0;

  const push = (ms: number) => {
    if (!Number.isFinite(ms) || ms < 0) {
      rejected += 1;
      return;
    }
    samples[next] = ms;
    next = (next + 1) % size;
    if (held < size) held += 1;
    recorded += 1;
  };

  const summary = (budgetMs: number | null = FRAME_BUDGET_120HZ_MS): LatencySummary => {
    const sorted = samples.slice(0, held).sort();
    let total = 0;
    let overBudget = 0;
    for (const value of sorted) {
      total += value;
      if (budgetMs !== null && value > budgetMs) overBudget += 1;
    }
    return {
      count: held,
      recorded,
      overwritten: recorded - held,
      rejected,
      min: held > 0 ? (sorted[0] ?? null) : null,
      max: held > 0 ? (sorted[held - 1] ?? null) : null,
      mean: held > 0 ? total / held : null,
      p50: nearestRankPercentile(sorted, 50),
      p95: nearestRankPercentile(sorted, 95),
      p99: nearestRankPercentile(sorted, 99),
      budgetMs,
      overBudget: budgetMs === null ? null : overBudget,
    };
  };

  const clear = () => {
    next = 0;
    held = 0;
    recorded = 0;
    rejected = 0;
  };

  return { capacity: size, push, summary, clear };
}
