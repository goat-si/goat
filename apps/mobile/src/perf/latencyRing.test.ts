import { describe, expect, it } from "vite-plus/test";

import { FRAME_BUDGET_120HZ_MS, createLatencyRing, nearestRankPercentile } from "./latencyRing";

describe("latency ring", () => {
  it("reports nearest-rank percentiles of 1..100", () => {
    const ring = createLatencyRing(128);
    // Pushed out of order: the summary sorts.
    for (let value = 100; value >= 1; value -= 1) ring.push(value);
    const summary = ring.summary(50);
    expect(summary).toMatchObject({ count: 100, recorded: 100, overwritten: 0, min: 1, max: 100, p50: 50, p95: 95, p99: 99 });
    expect(summary.mean).toBe(50.5);
    expect(summary.overBudget).toBe(50);
  });

  it("keeps the newest samples once full and counts the overwritten ones", () => {
    const ring = createLatencyRing(4);
    for (const value of [1, 2, 3, 4, 5, 6]) ring.push(value);
    expect(ring.summary()).toMatchObject({ count: 4, recorded: 6, overwritten: 2, min: 3, max: 6 });
  });

  it("refuses negative and non-finite samples", () => {
    const ring = createLatencyRing(4);
    for (const value of [-1, Number.NaN, Number.POSITIVE_INFINITY, 2]) ring.push(value);
    expect(ring.summary()).toMatchObject({ count: 1, rejected: 3, p99: 2 });
  });

  it("returns nulls when empty and starts over after clear", () => {
    const ring = createLatencyRing(4);
    expect(ring.summary()).toMatchObject({ count: 0, min: null, p50: null, p99: null, mean: null });
    ring.push(20);
    ring.clear();
    expect(ring.summary().count).toBe(0);
  });

  it("counts samples over the 120 Hz frame budget by default", () => {
    const ring = createLatencyRing(4);
    for (const value of [4, 8, 9, 30]) ring.push(value);
    expect(ring.summary()).toMatchObject({ budgetMs: FRAME_BUDGET_120HZ_MS, overBudget: 2 });
    expect(ring.summary(null)).toMatchObject({ budgetMs: null, overBudget: null, p99: 30 });
  });

  it("nearest rank never interpolates", () => {
    expect(nearestRankPercentile([10, 20], 50)).toBe(10);
    expect(nearestRankPercentile([10, 20], 51)).toBe(20);
    expect(nearestRankPercentile([], 99)).toBeNull();
  });
});
