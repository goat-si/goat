import { describe, expect, it, vi } from "vite-plus/test";

// usageProviders reads theme colors through react-native; these tests need only the stacking order.
vi.mock("../usageProviders", () => ({
  PROVIDER_ORDER: ["codex", "claude", "grok", "cursor", "opencode", "antigravity", "pi", "omo", "muse"],
}));

import {
  buildChartDays,
  formatChartColumn,
  groupChartColumns,
  hourlyCoversDays,
  stackedLineBands,
  trimLeadingIdleDays,
} from "../usageChartData";
import { HEATMAP_LABEL_WIDTH, heatmapLayout } from "../usageHeatmapLayout";
import { notReporting, reporting, scopedLedger, shiftDay, snapshotOf } from "./ledgerFixtures.test-support";
import { machineRangeTotals, scopedLedgerUsage, usageScopeTarget } from "./scopedLedgerView";
import { usageRangeWindow } from "./usageRange";

// Local noon on 2026-12-11: the window helpers read the device zone, so the local day is that day in any zone.
const NOW = new Date(2026, 11, 11, 12, 0, 0);
const TODAY = "2026-12-11";

describe("usage ranges", () => {
  it("reads 1D as today from local midnight by hour, and All as the ledger's whole kept history", () => {
    const day = usageRangeWindow("1d", NOW);
    expect(day).toMatchObject({ sinceDay: TODAY, untilDay: TODAY, resolution: "hour" });
    expect(Date.parse(day.sinceTime ?? "")).toBe(new Date(2026, 11, 11).getTime());
    expect(Date.parse(day.untilTime ?? "")).toBe(NOW.getTime());
    expect(usageRangeWindow("7d", NOW)).toMatchObject({ sinceDay: shiftDay(TODAY, -6), untilDay: TODAY });
    // All is unbounded: older history must count too.
    expect(usageRangeWindow("all", NOW)).toMatchObject({ sinceDay: "2000-01-01", untilDay: TODAY });
  });
});

describe("scoped ledger view", () => {
  const days = [
    { day: TODAY, provider: "codex", tokens: 3_000, cost: 0.3 },
    { day: TODAY, provider: "claude", tokens: 1_000, cost: 0.2 },
    { day: shiftDay(TODAY, -2), provider: "codex", tokens: 5_000, cost: 0.5 },
    { day: shiftDay(TODAY, -40), provider: "claude", tokens: 9_000, cost: 0.9 },
  ];
  const hours = [
    { hour: `${TODAY}T09`, provider: "codex", tokens: 2_000, cost: 0.2 },
    { hour: `${TODAY}T09`, provider: "claude", tokens: 1_000, cost: 0.2 },
    { hour: `${TODAY}T14`, provider: "codex", tokens: 1_000, cost: 0.1 },
  ];
  const view = (range: "1d" | "7d" | "30d" | "all", withHours = true, nowMs = NOW.getTime()) => {
    const ledger = scopedLedger(snapshotOf({ today: TODAY, days, ...(withHours ? { hours } : {}) }), [
      reporting("studio", "Studio", 8_000, 0.8),
    ]);
    return scopedLedgerUsage({ ledger, range, metric: "tokens", nowMs, timeZone: "UTC", label: "All machines" });
  };

  it("draws 1D as 24 hour columns from the ledger's hourly rows, stacked by provider", () => {
    const today = view("1d");
    expect(today.hourly).toBe(true);
    expect(today.chartKeys).toHaveLength(24);
    expect(today.chartKeys[0]).toBe("00");
    const nine = today.chartTotals.find((hour) => hour.day === "09");
    expect(nine?.totalTokens).toBe(3_000);
    expect(nine?.byProvider.get("claude")?.totalTokens).toBe(1_000);
    expect(today.merged.totalTokens).toBe(4_000);
  });

  it("shows the day as one column when a merged machine sent no hourly rows", () => {
    const today = view("1d", false);
    expect(today.hourly).toBe(false);
    expect(today.chartKeys).toEqual([TODAY]);
    expect(today.merged.totalTokens).toBe(4_000);
  });

  it("projects 7D totals, providers and days from the scoped ledger", () => {
    const week = view("7d");
    expect(week.merged.totalTokens).toBe(9_000);
    expect(week.merged.providers.map((provider) => provider.provider).sort()).toEqual(["claude", "codex"]);
    expect(week.chartKeys).toHaveLength(7);
    expect(week.heatmap).toBeNull();
  });

  it("builds the 30D and All contribution calendars with quartile grades", () => {
    const month = view("30d");
    expect(month.heatmap?.activeDays).toBe(2);
    expect(month.heatmap?.days.filter((day) => day.inRange)).toHaveLength(30);
    const all = view("all");
    expect(all.heatmap?.activeDays).toBe(3);
    expect(all.heatmap?.weeks).toBeGreaterThanOrEqual(53);
    expect(all.heatmap?.days.find((day) => day.date === TODAY)?.grade).toBeGreaterThan(0);
    // All starts its chart columns at the first day with usage, not two years back.
    expect(all.chartKeys[0]).toBe(shiftDay(TODAY, -40));
  });

  it("counts All over all time even when the host keeps fewer day rows than its totals cover", () => {
    const base = snapshotOf({ today: TODAY, days });
    // The host's all-time totals include 100 tokens older than its 731 kept day rows.
    const older = { provider: "codex", model: "gpt-5.5" };
    const all = {
      ...base.all,
      totals: { ...base.all.totals, totalTokens: base.all.totals.totalTokens + 100 },
      byProvider: base.all.byProvider.map((row) =>
        row.provider === older.provider ? { ...row, aggregate: { ...row.aggregate, totalTokens: row.aggregate.totalTokens + 100, inputTokens: row.aggregate.inputTokens + 100 } } : row,
      ),
      byModel: base.all.byModel.map((row) =>
        row.provider === older.provider ? { ...row, aggregate: { ...row.aggregate, totalTokens: row.aggregate.totalTokens + 100, inputTokens: row.aggregate.inputTokens + 100 } } : row,
      ),
    };
    const usage = scopedLedgerUsage({
      ledger: scopedLedger({ ...base, all }, [reporting("studio", "Studio", 18_100, 1.9)]),
      range: "all",
      metric: "tokens",
      nowMs: NOW.getTime(),
      timeZone: "UTC",
      label: "All machines",
    });
    expect(usage.merged.totalTokens).toBe(18_100);
    // The chart still draws only the kept day rows.
    expect(usage.chartTotals.reduce((sum, day) => sum + day.totalTokens, 0)).toBe(18_000);
  });

  it("keeps the host's own windows when the phone is on the other side of midnight", () => {
    // The phone is still on the 10th while the host's today is the 11th.
    const phoneEvening = Date.parse(`${shiftDay(TODAY, -1)}T23:30:00Z`);
    const today = view("1d", true, phoneEvening);
    expect(today.merged.totalTokens).toBe(4_000);
    expect(today.chartTotals.reduce((sum, hour) => sum + hour.totalTokens, 0)).toBe(4_000);
    const week = view("7d", true, phoneEvening);
    expect(week.merged.totalTokens).toBe(9_000);
    expect(week.chartKeys.at(-1)).toBe(TODAY);
  });

  it("reads each machine's range totals only while it reports", () => {
    const studio = reporting("studio", "Studio", 8_000, 0.8);
    expect(machineRangeTotals(studio, "1d")?.totalTokens).toBe(8_000);
    expect(machineRangeTotals(notReporting("mini", "Mini", "unreachable"), "7d")).toBeNull();
    expect(usageScopeTarget({ kind: "connected" })).toBeNull();
    expect(usageScopeTarget({ kind: "fleet" })).toEqual({ fleet: true });
    expect(usageScopeTarget({ kind: "machine", machine: { nodeId: "mini", name: "Mini" } })).toEqual({
      machine: { nodeId: "mini", name: "Mini" },
    });
  });
});

describe("stacked chart data", () => {
  const totals = (codex: number, claude: number) => ({
    day: "",
    totalTokens: codex + claude,
    costUsd: 0,
    byProvider: new Map([
      ["codex", { totalTokens: codex, costUsd: 0 }],
      ["claude", { totalTokens: claude, costUsd: 0 }],
    ] as const),
  });

  it("stacks providers vertically in each column: the top band's edge is that column's total, never a running total", () => {
    const chartDays = buildChartDays(
      ["a", "b"],
      [
        { ...totals(60, 40), day: "a" },
        { ...totals(20, 0), day: "b" },
      ],
      "tokens",
    );
    const bands = stackedLineBands(chartDays, { width: 200, height: 100, scaleMax: 100 });
    expect(bands.map((band) => band.provider)).toEqual(["codex", "claude"]);
    // Columns are centred at x 50 and 150; y is 100 minus the stacked value.
    expect(bands[0]?.line).toBe("M50,40 L150,80");
    expect(bands[1]?.line).toBe("M50,0 L150,80");
    expect(bands[1]?.area).toBe("M50,0 L150,80 L150,80 L50,40 Z");
  });

  it("spans a single column across the width", () => {
    const bands = stackedLineBands(buildChartDays(["a"], [{ ...totals(50, 0), day: "a" }], "tokens"), {
      width: 120,
      height: 100,
      scaleMax: 100,
    });
    expect(bands[0]?.line).toBe("M0,50 L120,50");
  });

  it("starts All at the first active day but keeps at least the last 30 columns", () => {
    const days = Array.from({ length: 100 }, (_, index) => shiftDay("2026-01-01", index));
    expect(trimLeadingIdleDays(days, [{ ...totals(1, 0), day: days[10]! }], true)[0]).toBe(days[10]);
    expect(trimLeadingIdleDays(days, [{ ...totals(1, 0), day: days[95]! }], true)).toHaveLength(30);
    expect(trimLeadingIdleDays(days, [], false)).toHaveLength(100);
  });
});

describe("long ranges and partial hours", () => {
  const day = (date: string, tokens: number) => ({
    day: date,
    totalTokens: tokens,
    costUsd: tokens / 1000,
    byProvider: new Map([["codex", { totalTokens: tokens, costUsd: tokens / 1000 }]] as const),
  });

  it("adds 731 days up into at most 120 columns ending on the last day, keeping every token", () => {
    const keys = Array.from({ length: 731 }, (_, index) => shiftDay("2025-01-01", index));
    const totals = keys.map((key) => day(key, 10));
    const grouped = groupChartColumns(keys, totals);
    expect(grouped.grouped).toBe(true);
    expect(grouped.keys.length).toBeLessThanOrEqual(120);
    expect(grouped.keys.at(-1)?.endsWith(`..${keys.at(-1)}`)).toBe(true);
    expect(grouped.totals.reduce((sum, column) => sum + column.totalTokens, 0)).toBe(7_310);
    expect(formatChartColumn(grouped.keys.at(-1)!)).toContain("–");
    expect(groupChartColumns(keys.slice(0, 30), totals.slice(0, 30)).grouped).toBe(false);
  });

  it("uses hours only when they add up to the day totals", () => {
    expect(hourlyCoversDays([day("09", 100)], [day(TODAY, 100)])).toBe(true);
    // An hourly server with 100 tokens next to a days-only server with 900.
    expect(hourlyCoversDays([day("09", 100)], [day(TODAY, 1_000)])).toBe(false);
    expect(hourlyCoversDays([], [day(TODAY, 1)])).toBe(false);
  });
});

describe("heatmap layout on a 375 pt phone", () => {
  // Screen 375 minus the screen's 20 pt gutters and the card's 16 pt padding, minus the weekday labels.
  const available = 375 - 2 * 20 - 2 * 16 - HEATMAP_LABEL_WIDTH;

  it("fits a month without scrolling and scrolls a year or more sideways instead of clipping", () => {
    const month = heatmapLayout(6);
    expect(month.scrolls).toBe(false);
    expect(month.width).toBeLessThanOrEqual(available);
    const year = heatmapLayout(53);
    expect(year.scrolls).toBe(true);
    expect(year.width).toBeGreaterThan(available);
  });
});
