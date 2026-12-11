import { describe, expect, it } from "vitest";
import type { UsageLedgerAggregate, UsageLedgerBucket } from "@goat2/contracts-rs";
import { buildLedgerHeatmap, buildLedgerHourlyChartSeries } from "./ledger.ts";
import { HEATMAP_MIN_ALL_WEEKS, heatmapGrades } from "./ledgerTimeline.ts";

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

describe("heatmapGrades", () => {
  it("grades by quartile among active days, so one outlier does not flatten the rest", () => {
    expect(heatmapGrades([0, 1, 2, 3, 4, 1000])).toEqual([0, 1, 2, 3, 4, 4]);
    // A share of the peak would put every day but the outlier in grade 1.
    expect(heatmapGrades([0, 10, 20, 30, 40, 50, 60, 70, 10_000]).filter((grade) => grade === 1)).toHaveLength(2);
    expect(heatmapGrades([0, 5, 5, 5])).toEqual([0, 4, 4, 4]);
    expect(heatmapGrades([0, 0])).toEqual([0, 0]);
  });
});

describe("buildLedgerHeatmap", () => {
  const nowMs = Date.parse("2026-12-10T12:00:00Z"); // a Thursday

  it("draws 30 days as Sunday-first weeks with sessions and grades per day", () => {
    const heatmap = buildLedgerHeatmap(
      bucket({
        window: "month30d",
        byDay: [
          { day: "2026-12-10", provider: "codex", sessionCount: 3, aggregate: agg(400, 4) },
          { day: "2026-12-10", provider: "claude", sessionCount: 1, aggregate: agg(100, 1) },
          { day: "2026-12-01", provider: "codex", sessionCount: 1, aggregate: agg(10, 0.1) },
          { day: "2026-11-11", provider: "codex", aggregate: agg(7) },
          { day: "2026-11-10", provider: "codex", sessionCount: 9, aggregate: agg(1_000_000) },
        ],
      }),
      { range: "30d", metric: "tokens", nowMs, timeZone: "UTC" },
    );
    const inRange = heatmap.days.filter((day) => day.inRange);
    expect(inRange).toHaveLength(30);
    expect(heatmap.startDate).toBe("2026-11-11");
    expect(heatmap.endDate).toBe("2026-12-10");
    // 2026-11-11 is a Wednesday: the grid opens on Sunday 11-08 with three padding days.
    expect(heatmap.days[0]?.date).toBe("2026-11-08");
    expect(heatmap.days[0]?.inRange).toBe(false);
    expect(heatmap.days.length % 7).toBe(0);
    expect(heatmap.weeks).toBe(heatmap.days.length / 7);
    const today = heatmap.days.find((day) => day.date === "2026-12-10");
    expect(today).toMatchObject({ totalTokens: 500, costUsd: 5, sessions: 4, grade: 4, weekday: 4 });
    // A host row without a session count leaves that day's count unknown.
    expect(heatmap.days.find((day) => day.date === "2026-11-11")?.sessions).toBeNull();
    // Out of the 30 days: not counted.
    expect(heatmap.totalTokens).toBe(517);
    expect(heatmap.activeDays).toBe(3);
    expect(heatmap.days.find((day) => day.date === "2026-12-05")).toMatchObject({ grade: 0, sessions: 0 });
    expect(heatmap.months.map((marker) => marker.month)).toEqual([10, 11]);
  });

  it("grades by cost when the metric is cost", () => {
    const heatmap = buildLedgerHeatmap(
      bucket({
        byDay: [
          { day: "2026-12-09", provider: "codex", sessionCount: 1, aggregate: agg(1_000, 0.01) },
          { day: "2026-12-10", provider: "codex", sessionCount: 1, aggregate: agg(10, 9) },
        ],
      }),
      { range: "30d", metric: "cost", nowMs, timeZone: "UTC" },
    );
    expect(heatmap.days.find((day) => day.date === "2026-12-10")?.grade).toBe(4);
    expect(heatmap.days.find((day) => day.date === "2026-12-09")?.grade).toBe(2);
  });

  it("shows at least a year for All and the whole bounded history beyond it", () => {
    const short = buildLedgerHeatmap(
      bucket({ window: "all", byDay: [{ day: "2026-12-01", provider: "codex", sessionCount: 1, aggregate: agg(5) }] }),
      { range: "all", metric: "tokens", nowMs, timeZone: "UTC" },
    );
    expect(short.weeks).toBeGreaterThanOrEqual(HEATMAP_MIN_ALL_WEEKS);
    expect(short.endDate).toBe("2026-12-10");

    const long = buildLedgerHeatmap(
      bucket({ window: "all", byDay: [{ day: "2025-03-02", provider: "codex", sessionCount: 1, aggregate: agg(5) }] }),
      { range: "all", metric: "tokens", nowMs, timeZone: "UTC" },
    );
    expect(long.startDate).toBe("2025-03-02");
    expect(long.days.find((day) => day.date === "2025-03-02")?.grade).toBe(4);
    const labels = long.months.map((marker) => `${marker.year}-${marker.month}`);
    expect(new Set(labels).size).toBe(labels.length);
    for (let index = 1; index < long.months.length; index += 1) {
      expect((long.months[index]?.week ?? 0) - (long.months[index - 1]?.week ?? 0)).toBeGreaterThanOrEqual(3);
    }
  });

  it("ends on the browser's today in its time zone", () => {
    // 2026-12-10T20:00Z is already 2026-12-11 in Seoul.
    const heatmap = buildLedgerHeatmap(bucket({ byDay: [] }), {
      range: "30d",
      metric: "tokens",
      nowMs: Date.parse("2026-12-10T20:00:00Z"),
      timeZone: "Asia/Seoul",
    });
    expect(heatmap.endDate).toBe("2026-12-11");
  });
});
