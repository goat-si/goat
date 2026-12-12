// Robust statistics for ademark schema v2 runs (no dependencies). Medians and the median absolute deviation (MAD)
// describe a metric's samples without letting one slow launch move the reported value; percentiles summarize the
// per-keystroke timings (A8 p95, C8 p99) inside one sample; the Theil-Sen slope turns a soak's memory samples into a
// growth rate (A12, MB per hour) that one garbage-collection dip or spike cannot tilt. The median is schema.ts's (even
// counts average the two middle values), so v1 and v2 report the same center for the same samples.
import { median as schemaMedian } from "./schema.ts";

export class StatsError extends Error {}

function finiteValues(where: string, values: readonly number[]): number[] {
  if (values.length === 0) throw new StatsError(`${where} of no samples`);
  for (const value of values) {
    if (typeof value !== "number" || !Number.isFinite(value)) throw new StatsError(`${where}: ${String(value)} is not a finite number`);
  }
  return [...values].sort((a, b) => a - b);
}

export function median(values: readonly number[]): number {
  return schemaMedian(finiteValues("median", values));
}

/** Median absolute deviation from the median (unscaled): 0 when every sample is equal. */
export function mad(values: readonly number[]): number {
  const center = median(values);
  return median(values.map((v) => Math.abs(v - center)));
}

/** Nearest-rank percentile, p in (0, 100]: the smallest sample with at least p% of the samples at or below it. */
export function percentile(values: readonly number[], p: number): number {
  if (!Number.isFinite(p) || p <= 0 || p > 100) throw new StatsError(`percentile: p must be in (0, 100], got ${p}`);
  const sorted = finiteValues("percentile", values);
  const rank = Math.ceil((p / 100) * sorted.length);
  return sorted[Math.max(0, rank - 1)] as number;
}

export interface SeriesPoint {
  readonly x: number;
  readonly y: number;
}

/**
 * Theil-Sen slope: the median of the slopes between every pair of points with different x. Needs at least two
 * distinct x values; robust to up to about 29% outlying points.
 */
export function theilSenSlope(points: readonly SeriesPoint[]): number {
  const slopes: number[] = [];
  for (let i = 0; i < points.length; i += 1) {
    const a = points[i] as SeriesPoint;
    if (!Number.isFinite(a.x) || !Number.isFinite(a.y)) throw new StatsError(`theilSenSlope: point ${i} is not finite`);
    for (let j = i + 1; j < points.length; j += 1) {
      const b = points[j] as SeriesPoint;
      if (b.x !== a.x) slopes.push((b.y - a.y) / (b.x - a.x));
    }
  }
  if (slopes.length === 0) throw new StatsError("theilSenSlope needs at least two points with different x");
  return median(slopes);
}

