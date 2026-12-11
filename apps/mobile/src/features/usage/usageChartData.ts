import type { UsageProviderKind } from "@goat2/contracts";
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
