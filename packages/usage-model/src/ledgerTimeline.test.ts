import { describe, expect, it } from "vitest";
import type { UsageLedgerAggregate, UsageLedgerBucket } from "@goat2/contracts-rs";
import { buildLedgerHourlyChartSeries } from "./ledger.ts";

function agg(totalTokens: number, effectiveCostUsd = 0): UsageLedgerAggregate {
  return {
    eventCount: 1,
    inputTokens: totalTokens,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens,
    cacheHitRate: 0,
    estimatedCostUsd: effectiveCostUsd,
    effectiveCostUsd,
    pricedEventCount: 1,
    unpricedEventCount: 0,
  };
}

function bucket(partial: Partial<UsageLedgerBucket>): UsageLedgerBucket {
  return { window: "today", totals: agg(0), byProvider: [], byModel: [], byDay: [], bySession: [], ...partial };
}

describe("buildLedgerHourlyChartSeries", () => {
  it("lays the day out as 24 hours, folding hosts' dates by hour and dropping hidden providers", () => {
    const series = buildLedgerHourlyChartSeries(
      bucket({
        byHour: [
          { hour: "2026-12-01T09", provider: "codex", sessionCount: 2, aggregate: agg(100, 1) },
          // Another machine a zone away: still hour 09 of its day.
          { hour: "2026-11-30T09", provider: "codex", sessionCount: 1, aggregate: agg(50, 0.5) },
          { hour: "2026-12-01T23", provider: "claude", sessionCount: 1, aggregate: agg(10, 0.1) },
          { hour: "2026-12-01T14", provider: "cursor", sessionCount: 1, aggregate: agg(999) },
          { hour: "garbage", provider: "codex", sessionCount: 1, aggregate: agg(5) },
        ],
      }),
      new Set(["cursor" as const]),
    );
    expect(series).not.toBeNull();
    expect(series?.days).toHaveLength(24);
    expect(series?.days[0]).toBe("00");
    expect(series?.days[23]).toBe("23");
    expect(series?.providers).toEqual(["codex", "claude"]);
    const nine = series?.daily[9];
    expect(nine?.totalTokens).toBe(150);
    expect(nine?.costUsd).toBeCloseTo(1.5);
    expect(series?.daily[23]?.totalTokens).toBe(10);
    expect(series?.daily[14]?.totalTokens).toBe(0);
  });

  it("is null for a host that sends no hourly rows, so the day falls back to its daily column", () => {
    expect(buildLedgerHourlyChartSeries(bucket({}))).toBeNull();
  });
});
