import type { UsageProviderKind } from "@goat2/contracts";
import { formatDayShort } from "@goat2/shared/usageFormat";
import type { DailyTotals } from "@goat2/shared/usageMerge";

import { PROVIDER_ORDER } from "./usageProviders";

export type UsageChartMetric = "cost" | "tokens";

export interface UsageChartDay {
  readonly day: string;
  readonly values: readonly { readonly provider: UsageProviderKind; readonly value: number }[];
  readonly total: number;
}

export function buildChartDays(
  days: readonly string[],
  daily: readonly DailyTotals[],
  metric: UsageChartMetric,
): readonly UsageChartDay[] {
  const byDay = new Map(daily.map((totals) => [totals.day, totals]));
  return days.map((day) => {
    const totals = byDay.get(day);
    const values = PROVIDER_ORDER.map((provider) => {
      const entry = totals?.byProvider.get(provider);
      const value = entry === undefined ? 0 : metric === "cost" ? entry.costUsd : entry.totalTokens;
      return { provider, value };
    });
    return {
      day,
      values,
      total: values.reduce((sum, entry) => sum + entry.value, 0),
    };
  });
}

export interface StackedLineBand {
  readonly provider: UsageProviderKind;
  /** The band between the providers below and this one, closed. */
  readonly area: string;
  /** This provider's top edge: the sum of its value and every provider stacked under it. */
  readonly line: string;
}

/**
 * The Line view as stacked bands: each provider sits on top of the providers before it in the same column, so the
 * top edge of the last band is that column's total (a vertical stack per day or hour, never a running total over
 * time). Columns are centred like the bars; a single column spans the width.
 */
export function stackedLineBands(
  chartDays: readonly UsageChartDay[],
  size: { readonly width: number; readonly height: number; readonly scaleMax: number },
): readonly StackedLineBand[] {
  const { width, height, scaleMax } = size;
  if (chartDays.length === 0 || width <= 0 || height <= 0 || scaleMax <= 0) return [];
  const columns = chartDays.length === 1 ? [chartDays[0]!, chartDays[0]!] : chartDays;
  const step = chartDays.length === 1 ? width : width / columns.length;
  const xs = columns.map((_, index) => (chartDays.length === 1 ? index * width : (index + 0.5) * step));
  const y = (value: number) => Number((height - (Math.min(value, scaleMax) / scaleMax) * height).toFixed(2));
  const x = (index: number) => Number((xs[index] ?? 0).toFixed(2));
  const providers = PROVIDER_ORDER.filter((provider) =>
    columns.some((day) => (day.values.find((entry) => entry.provider === provider)?.value ?? 0) > 0),
  );
  const below = columns.map(() => 0);
  return providers.map((provider) => {
    const bottom = [...below];
    const top = columns.map((day, index) => {
      const value = day.values.find((entry) => entry.provider === provider)?.value ?? 0;
      below[index] = (below[index] ?? 0) + Math.max(0, value);
      return below[index] ?? 0;
    });
    const line = top.map((value, index) => `${index === 0 ? "M" : "L"}${x(index)},${y(value)}`).join(" ");
    const back = bottom
      .map((value, index) => ({ value, index }))
      .reverse()
      .map(({ value, index }) => `L${x(index)},${y(value)}`)
      .join(" ");
    return { provider, area: `${line} ${back} Z`, line };
  });
}

/** Columns All keeps at least, so a short history still reads as a month. */
const ALL_MIN_COLUMNS = 30;

/**
 * All starts at the first day with usage (or the last 30 days when that is later), so a short history is not drawn
 * as two years of empty columns.
 */
export function trimLeadingIdleDays(
  days: readonly string[],
  daily: readonly DailyTotals[],
  trim: boolean,
): readonly string[] {
  if (!trim) return days;
  const active = new Set(
    daily.filter((totals) => totals.totalTokens > 0 || totals.costUsd > 0).map((totals) => totals.day),
  );
  const first = days.findIndex((day) => active.has(day));
  const latestStart = Math.max(0, days.length - ALL_MIN_COLUMNS);
  return days.slice(first < 0 ? latestStart : Math.min(first, latestStart));
}

/** Most columns a phone-width chart draws; longer ranges add up whole groups of days. */
export const MAX_CHART_COLUMNS = 120;

/**
 * Adds days up into at most `maxColumns` columns of equal length (the newest group ends on the last day), so All
 * never squeezes hundreds of columns into a phone's width. Grouped keys read "first..last".
 */
export function groupChartColumns(
  keys: readonly string[],
  totals: readonly DailyTotals[],
  maxColumns: number = MAX_CHART_COLUMNS,
): { readonly keys: readonly string[]; readonly totals: readonly DailyTotals[]; readonly grouped: boolean } {
  if (keys.length <= maxColumns) return { keys, totals, grouped: false };
  const size = Math.ceil(keys.length / maxColumns);
  const byDay = new Map(totals.map((entry) => [entry.day, entry]));
  const groupedKeys: string[] = [];
  const groupedTotals: DailyTotals[] = [];
  for (let end = keys.length; end > 0; end -= size) {
    const slice = keys.slice(Math.max(0, end - size), end);
    const key = `${slice[0]}..${slice[slice.length - 1]}`;
    const byProvider = new Map<UsageProviderKind, { costUsd: number; totalTokens: number }>();
    let totalTokens = 0;
    let costUsd = 0;
    for (const day of slice) {
      const entry = byDay.get(day);
      if (entry === undefined) continue;
      totalTokens += entry.totalTokens;
      costUsd += entry.costUsd;
      for (const [provider, value] of entry.byProvider) {
        const sum = byProvider.get(provider) ?? { costUsd: 0, totalTokens: 0 };
        byProvider.set(provider, { costUsd: sum.costUsd + value.costUsd, totalTokens: sum.totalTokens + value.totalTokens });
      }
    }
    groupedKeys.unshift(key);
    groupedTotals.unshift({ day: key, totalTokens, costUsd, byProvider });
  }
  return { keys: groupedKeys, totals: groupedTotals, grouped: true };
}

/**
 * True when the hourly buckets add up to the day totals: one server that only reports days would otherwise leave
 * an hourly chart showing part of the usage next to totals that count all of it.
 */
export function hourlyCoversDays(
  hourly: ReadonlyArray<{ readonly totalTokens: number; readonly costUsd: number }>,
  daily: ReadonlyArray<{ readonly totalTokens: number; readonly costUsd: number }>,
): boolean {
  if (hourly.length === 0) return false;
  const sum = (rows: ReadonlyArray<{ readonly totalTokens: number; readonly costUsd: number }>) =>
    rows.reduce((acc, row) => ({ tokens: acc.tokens + row.totalTokens, cost: acc.cost + row.costUsd }), { tokens: 0, cost: 0 });
  const hours = sum(hourly);
  const days = sum(daily);
  return hours.tokens >= days.tokens && hours.cost + 1e-9 >= days.cost;
}

/** Names a chart column: a day, or "first – last" for a group of days. */
export function formatChartColumn(key: string): string {
  const [first, last] = key.split("..");
  if (first === undefined || first === "") return "";
  return last === undefined ? formatDayShort(first) : `${formatDayShort(first)} – ${formatDayShort(last)}`;
}
