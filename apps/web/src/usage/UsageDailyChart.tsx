// GOAT 2 usage time-series chart ($dev-design: neutral chrome, color strictly in data & focus, zero side-accent bars,
// crisp tabular-nums Y-axis & tooltip): stacked bars or stacked lines per provider, by day (7D, 90D) or by hour (1D).
import { useState } from "react";
import type { UsageProviderKind } from "@goat2/contracts";
import { formatDayShort, type DailyTotals } from "@goat2/usage-model";
import { useWebT } from "../i18n/index.ts";
import { PROVIDER_ORDER, PROVIDER_PRESENTATION } from "../components/usage/usageProviders";
import { Button } from "../components/ui/button";
import { cn } from "../lib/utils";
import { formatUsd } from "./usageNumberFormat";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";

export type DailyChartMetric = "tokens" | "cost";
/** Stacked bars or vertically stacked lines, one per provider. */
export type UsageChartKind = "bar" | "line";

export interface UsageDailyChartProps {
  readonly providers: readonly UsageProviderKind[];
  readonly days: readonly string[];
  readonly daily: readonly DailyTotals[];
  readonly metric: DailyChartMetric;
  readonly onOpenModelPrices?: (() => void) | undefined;
  /** Bars (default) or lines. */
  readonly kind?: UsageChartKind;
  /** Column keys are hours of the day ("00".."23") instead of days. */
  readonly hourly?: boolean;
}

interface StackedBarSegment {
  readonly provider: UsageProviderKind;
  readonly value: number;
  readonly heightPct: number;
}

interface StackedDayColumn {
  readonly day: string;
  readonly total: number;
  readonly segments: readonly StackedBarSegment[];
}

const TICK_COUNT = 4;

/**
 * Fritsch-Carlson tangents of the monotone cubic through (xs, ys): the curve bends between readings without
 * overshooting them, never leaves the range of its two end readings and stays flat where two readings are equal.
 */
function monotoneTangents(xs: readonly number[], ys: readonly number[]): number[] {
  const n = xs.length;
  if (n < 2) return xs.map(() => 0);
  const slopes: number[] = [];
  for (let i = 0; i < n - 1; i += 1) {
    const dx = (xs[i + 1] ?? 0) - (xs[i] ?? 0);
    slopes.push(dx === 0 ? 0 : ((ys[i + 1] ?? 0) - (ys[i] ?? 0)) / dx);
  }
  const tangents: number[] = [slopes[0] ?? 0];
  for (let i = 1; i < n - 1; i += 1) {
    const before = slopes[i - 1] ?? 0;
    const after = slopes[i] ?? 0;
    tangents.push(before * after <= 0 ? 0 : (before + after) / 2);
  }
  tangents.push(slopes[n - 2] ?? 0);
  for (let i = 0; i < n - 1; i += 1) {
    const slope = slopes[i] ?? 0;
    if (slope === 0) {
      tangents[i] = 0;
      tangents[i + 1] = 0;
      continue;
    }
    const a = (tangents[i] ?? 0) / slope;
    const b = (tangents[i + 1] ?? 0) / slope;
    const length = a * a + b * b;
    if (length > 9) {
      const scale = 3 / Math.sqrt(length);
      tangents[i] = scale * a * slope;
      tangents[i + 1] = scale * b * slope;
    }
  }
  return tangents;
}

/** The cubic Hermite path through (xs, ys) with the given tangents, as SVG Bezier segments. */
function hermitePath(xs: readonly number[], ys: readonly number[], tangents: readonly number[]): string {
  const n = xs.length;
  if (n === 0) return "";
  const round = (value: number) => Math.round(value * 1000) / 1000;
  const parts = [`M${round(xs[0] ?? 0)},${round(ys[0] ?? 0)}`];
  for (let i = 0; i < n - 1; i += 1) {
    const x0 = xs[i] ?? 0;
    const x1 = xs[i + 1] ?? 0;
    const third = (x1 - x0) / 3;
    const c1 = `${round(x0 + third)},${round((ys[i] ?? 0) + (tangents[i] ?? 0) * third)}`;
    const c2 = `${round(x1 - third)},${round((ys[i + 1] ?? 0) - (tangents[i + 1] ?? 0) * third)}`;
    parts.push(` C${c1} ${c2} ${round(x1)},${round(ys[i + 1] ?? 0)}`);
  }
  return parts.join("");
}

/**
 * Vertically stacked smooth lines (monotone cubic, Fritsch-Carlson), bottom layer first: `bands[k][i]` is layer k's
 * own height (percent of the plot) at `xs[i]`, and line k is drawn at the sum of layers 0..k. Each band is smoothed on
 * its own (a monotone curve through non-negative readings stays non-negative) and the curves are added, so line k lands
 * on the stacked total at every reading and never dips below line k-1 between readings. SVG y runs down.
 */
export function stackedSmoothLinePaths(
  xs: readonly number[],
  bands: ReadonlyArray<readonly number[]>,
): string[] {
  return stackedCurves(xs, bands).map(({ heights, slopes }) =>
    hermitePath(
      xs,
      heights.map((height) => 100 - height),
      slopes.map((slope) => -slope),
    ),
  );
}

/** Each stacked line's heights and tangents at the readings: running sums of every band's own monotone curve. */
function stackedCurves(
  xs: readonly number[],
  bands: ReadonlyArray<readonly number[]>,
): Array<{ heights: number[]; slopes: number[] }> {
  const heights = xs.map(() => 0);
  const slopes = xs.map(() => 0);
  return bands.map((band) => {
    const values = xs.map((_, i) => band[i] ?? 0);
    const tangents = monotoneTangents(xs, values);
    for (let i = 0; i < xs.length; i += 1) {
      heights[i] = (heights[i] ?? 0) + (values[i] ?? 0);
      slopes[i] = (slopes[i] ?? 0) + (tangents[i] ?? 0);
    }
    return { heights: [...heights], slopes: [...slopes] };
  });
}

/**
 * The highest point of the top stacked line, readings and the curve between them. Each band stays within its own
 * readings, but their sum can bend slightly above the highest stacked reading, so the axis is sized to this peak.
 */
export function stackedCurvePeak(xs: readonly number[], bands: ReadonlyArray<readonly number[]>): number {
  const top = stackedCurves(xs, bands).at(-1);
  if (top === undefined) return 0;
  let peak = top.heights.reduce((acc, height) => Math.max(acc, height), 0);
  for (let i = 0; i < xs.length - 1; i += 1) {
    // The segment as a cubic Bezier in t: control values p0..p3; its extremes are where the derivative is zero.
    const third = ((xs[i + 1] ?? 0) - (xs[i] ?? 0)) / 3;
    const p0 = top.heights[i] ?? 0;
    const p3 = top.heights[i + 1] ?? 0;
    const p1 = p0 + (top.slopes[i] ?? 0) * third;
    const p2 = p3 - (top.slopes[i + 1] ?? 0) * third;
    const a = -p0 + 3 * p1 - 3 * p2 + p3;
    const b = 2 * (p0 - 2 * p1 + p2);
    const c = p1 - p0;
    const roots: number[] = [];
    if (Math.abs(a) < 1e-12) {
      if (Math.abs(b) > 1e-12) roots.push(-c / b);
    } else {
      const disc = b * b - 4 * a * c;
      if (disc >= 0) {
        const sq = Math.sqrt(disc);
        roots.push((-b + sq) / (2 * a), (-b - sq) / (2 * a));
      }
    }
    for (const t of roots) {
      if (!(t > 0 && t < 1)) continue;
      const u = 1 - t;
      peak = Math.max(peak, u * u * u * p0 + 3 * u * u * t * p1 + 3 * u * t * t * p2 + t * t * t * p3);
    }
  }
  return peak;
}

function niceScale(peak: number, count: number): { max: number; ticks: readonly number[] } {
  if (!Number.isFinite(peak) || peak <= 0) return { max: 0, ticks: [0] };
  const rawStep = peak / count;
  const magnitude = 10 ** Math.floor(Math.log10(rawStep));
  const normalized = rawStep / magnitude;
  const step = (normalized > 5 ? 10 : normalized > 2 ? 5 : normalized > 1 ? 2 : 1) * magnitude;
  const max = Math.ceil(peak / step) * step;
  const ticks: number[] = [];
  for (let v = 0; v <= max + step * 1e-6; v += step) {
    ticks.push(v);
  }
  return { max, ticks };
}

function formatAxisTick(value: number, metric: DailyChartMetric): string {
  if (value <= 0) return "0";
  if (metric === "cost") {
    if (value >= 100) return `$${Math.round(value)}`;
    if (value >= 1) return `$${value.toFixed(value % 1 === 0 ? 0 : 2)}`;
    return formatUsd(value);
  }
  return formatTokens(value);
}

function xAxisTickIndices(count: number, hourly: boolean): readonly number[] {
  if (count <= 0) return [];
  if (hourly) return Array.from({ length: count }, (_, i) => i).filter((i) => i % 6 === 0 || i === count - 1);
  if (count === 1) return [0];
  if (count <= 7) return Array.from({ length: count }, (_, i) => i);
  const mid = Math.floor((count - 1) / 2);
  return [0, mid, count - 1];
}

export function UsageDailyChart({
  providers,
  days,
  daily,
  metric,
  onOpenModelPrices,
  kind = "bar",
  hourly = false,
}: UsageDailyChartProps) {
  const t = useWebT();
  const [activeIndex, setActiveIndex] = useState<number | null>(null);

  const byDay = new Map(daily.map((entry) => [entry.day, entry]));
  const activeProviders = PROVIDER_ORDER.filter((p) => providers.includes(p));

  const rawColumns = days.map((day) => {
    const totals = byDay.get(day);
    const items: Array<{ provider: UsageProviderKind; value: number }> = [];
    let total = 0;
    for (const provider of activeProviders) {
      const entry = totals?.byProvider.get(provider);
      const val = entry === undefined ? 0 : metric === "cost" ? entry.costUsd : entry.totalTokens;
      const safe = Number.isFinite(val) && val > 0 ? val : 0;
      if (safe > 0) {
        items.push({ provider, value: safe });
        total += safe;
      }
    }
    return { day, total, items };
  });

  const peak = rawColumns.reduce((acc, col) => (col.total > acc ? col.total : acc), 0);
  const isLine = kind === "line";
  // Today's lines stop at the latest hour with usage: the hours still ahead are not zero use yet.
  let lastFilled = rawColumns.length - 1;
  if (hourly) {
    while (lastFilled > 0 && (rawColumns[lastFilled]?.total ?? 0) <= 0) lastFilled -= 1;
  }
  // Lines stack vertically like the bars: each provider is drawn on top of the providers listed before it.
  const lineColumns = rawColumns.slice(0, lastFilled + 1);
  const lineXs = lineColumns.map((_, index) => index + 0.5);
  const lineBands = activeProviders.map((provider) =>
    lineColumns.map((column) => column.items.find((item) => item.provider === provider)?.value ?? 0),
  );
  // The smoothed stacked top can bend a little above the tallest column between readings: the axis covers it too.
  const scale = niceScale(isLine ? Math.max(peak, stackedCurvePeak(lineXs, lineBands)) : peak, TICK_COUNT);

  const columns: readonly StackedDayColumn[] = rawColumns.map((col) => ({
    day: col.day,
    total: col.total,
    segments: col.items.map((item) => ({
      provider: item.provider,
      value: item.value,
      heightPct: col.total > 0 ? (item.value / col.total) * 100 : 0,
    })),
  }));

  const formatValue = (value: number) => (metric === "cost" ? formatUsd(value) : formatTokens(value));
  const formatColumn = (key: string) => (hourly ? t("usage.chart.hourLabel", { hour: key }) : formatDayShort(key));
  const heightPct = (value: number) => (scale.max > 0 ? Math.min(100, (value / scale.max) * 100) : 0);
  const stackedPaths = stackedSmoothLinePaths(
    lineXs,
    lineBands.map((band) => band.map(heightPct)),
  );
  const linePaths = new Map(activeProviders.map((provider, index) => [provider, stackedPaths[index] ?? ""] as const));
  /** Top of a provider's layer in a column: its own value plus every provider stacked below it. */
  const stackedTop = (column: StackedDayColumn, provider: UsageProviderKind) => {
    let top = 0;
    for (const segment of column.segments) {
      top += segment.value;
      if (segment.provider === provider) break;
    }
    return top;
  };
  const safeActiveIndex =
    activeIndex !== null && activeIndex >= 0 && activeIndex < columns.length ? activeIndex : null;
  const activeColumn = safeActiveIndex !== null ? columns[safeActiveIndex] : undefined;

  if (metric === "cost" && peak <= 0) {
    return (
      <div
        data-usage-chart-empty="unpriced"
        className="flex flex-wrap items-center justify-between gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-5 text-[length:max(12px,0.75rem)] text-muted-foreground"
      >
        <span>{t("usage.tokens.noPrices")}</span>
        {onOpenModelPrices ? (
          <Button size="xs" variant="outline" onClick={onOpenModelPrices}>
            {t("usage.prices.title")}
          </Button>
        ) : null}
      </div>
    );
  }

  const labelIndices = xAxisTickIndices(days.length, hourly);
  const isSingleDay = days.length === 1;
  const isDense = days.length > 35;

  const tooltipAlignClass =
    safeActiveIndex === null || columns.length <= 1
      ? "left-1/2 -translate-x-1/2"
      : safeActiveIndex / (columns.length - 1) > 0.68
        ? "right-2"
        : safeActiveIndex / (columns.length - 1) < 0.32
          ? "left-2"
          : "left-1/2 -translate-x-1/2";

  return (
    <div
      data-usage-chart-kind={kind}
      className="flex flex-col gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 pt-3.5 pb-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
          {activeProviders.map((provider) => {
            const { label, color } = PROVIDER_PRESENTATION[provider];
            return (
              <span
                key={provider}
                className="inline-flex items-center gap-1.5 text-xs text-muted-foreground"
              >
                <span
                  aria-hidden
                  className="size-2 shrink-0 rounded-full"
                  style={{ backgroundColor: color }}
                />
                <span>{label}</span>
              </span>
            );
          })}
        </div>
        {peak > 0 ? (
          <span className="text-xs text-muted-foreground tabular-nums">
            {formatValue(peak)}
          </span>
        ) : null}
      </div>

      <div className="flex items-stretch gap-2.5">
        <div
          aria-hidden
          className="relative h-[200px] w-14 shrink-0 select-none text-right text-xs text-muted-foreground tabular-nums"
        >
          {scale.ticks.map((tick) => {
            const bottomPct = scale.max > 0 ? (tick / scale.max) * 100 : 0;
            return (
              <span
                key={tick}
                className="absolute right-0 translate-y-1/2 leading-none"
                style={{ bottom: `${bottomPct}%` }}
              >
                {formatAxisTick(tick, metric)}
              </span>
            );
          })}
        </div>

        <div
          className="relative h-[200px] min-w-0 flex-1"
          onMouseLeave={() => setActiveIndex(null)}
        >
          {/* Horizontal reference gridlines */}
          <div aria-hidden className="pointer-events-none absolute inset-0">
            {scale.ticks.map((tick) => {
              const bottomPct = scale.max > 0 ? (tick / scale.max) * 100 : 0;
              return (
                <div
                  key={tick}
                  className={cn(
                    "absolute inset-x-0 border-t",
                    tick === 0 ? "border-border/80" : "border-border/40",
                  )}
                  style={{ bottom: `${bottomPct}%` }}
                />
              );
            })}
          </div>

          {isLine ? (
            <svg
              aria-hidden
              data-usage-chart-lines=""
              className="pointer-events-none absolute inset-0 z-[1] h-full w-full overflow-visible"
              viewBox={`0 0 ${Math.max(1, columns.length)} 100`}
              preserveAspectRatio="none"
            >
              {activeProviders.map((provider) => (
                <path
                  key={provider}
                  data-usage-chart-line={provider}
                  d={linePaths.get(provider) ?? ""}
                  fill="none"
                  stroke={PROVIDER_PRESENTATION[provider].color}
                  strokeWidth={1.75}
                  strokeLinejoin="round"
                  strokeLinecap="round"
                  vectorEffect="non-scaling-stroke"
                />
              ))}
            </svg>
          ) : null}

          {/* Stacked bar columns, or the hover and focus targets of the lines */}
          <div
            role="list"
            aria-label={t("usage.tokens.dailyChart")}
            className={cn(
              "relative z-[1] flex h-full w-full items-end",
              isSingleDay ? "justify-center" : isLine ? "gap-0" : isDense ? "gap-px" : "gap-1.5",
            )}
          >
            {columns.map((column, index) => {
              const isSelected = safeActiveIndex === index;
              const isDimmed = safeActiveIndex !== null && !isSelected;
              return (
                <div
                  key={column.day}
                  role="listitem"
                  tabIndex={0}
                  data-usage-chart-column={column.day}
                  aria-label={`${formatColumn(column.day)}: ${formatValue(column.total)}`}
                  onMouseEnter={() => setActiveIndex(index)}
                  onFocus={() => setActiveIndex(index)}
                  onBlur={() => setActiveIndex((prev) => (prev === index ? null : prev))}
                  onKeyDown={(event) => {
                    if (event.key === "Escape") setActiveIndex(null);
                  }}
                  className={cn(
                    "group relative flex h-full items-end justify-center rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    isSingleDay ? "w-20 max-w-full" : "min-w-0 flex-1",
                  )}
                >
                  {/* Neutral hover column wash */}
                  <div
                    aria-hidden
                    className={cn(
                      "pointer-events-none absolute inset-0 rounded-sm bg-foreground/[0.04] transition-opacity duration-75",
                      isSelected ? "opacity-100" : "opacity-0",
                    )}
                  />
                  {isLine ? (
                    isSelected || columns.length === 1 ? (
                      column.segments.map((segment) => (
                        <span
                          key={segment.provider}
                          aria-hidden
                          data-usage-chart-point={segment.provider}
                          className="pointer-events-none absolute left-1/2 size-1.5 -translate-x-1/2 translate-y-1/2 rounded-full ring-2 ring-background"
                          style={{
                            bottom: `${heightPct(stackedTop(column, segment.provider))}%`,
                            backgroundColor: PROVIDER_PRESENTATION[segment.provider].color,
                          }}
                        />
                      ))
                    ) : null
                  ) : column.segments.length > 0 ? (
                    <div
                      data-usage-chart-bar={column.day}
                      className={cn(
                        "relative flex w-full flex-col-reverse overflow-hidden rounded-t-[3px] transition-opacity duration-75",
                        isSingleDay ? "max-w-14" : "max-w-10",
                        isDimmed && "opacity-45",
                      )}
                      style={{
                        height: `${scale.max > 0 ? Math.min(100, (column.total / scale.max) * 100) : 0}%`,
                        minHeight: 2,
                      }}
                    >
                      {column.segments.map((segment) => (
                        <div
                          key={segment.provider}
                          data-usage-chart-segment={segment.provider}
                          className="w-full shrink-0 first:rounded-b-none last:rounded-t-[3px]"
                          style={{
                            height: `${segment.heightPct}%`,
                            backgroundColor: PROVIDER_PRESENTATION[segment.provider].color,
                          }}
                        />
                      ))}
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>

          {/* Floating tooltip on hover or keyboard focus */}
          {activeColumn !== undefined ? (
            <div
              role="tooltip"
              data-usage-chart-tooltip=""
              className={cn(
                "pointer-events-none absolute top-2 z-20 min-w-40 rounded-xl border border-border bg-popover px-3 py-2 text-[length:max(12px,0.75rem)] text-popover-foreground shadow-md",
                tooltipAlignClass,
              )}
            >
              <div className="mb-1.5 font-semibold text-foreground">
                {formatColumn(activeColumn.day)}
              </div>
              <div className="flex flex-col gap-1">
                {activeProviders.map((provider) => {
                  const seg = activeColumn.segments.find((s) => s.provider === provider);
                  const val = seg?.value ?? 0;
                  const { label, color } = PROVIDER_PRESENTATION[provider];
                  return (
                    <div key={provider} className="flex items-center justify-between gap-4">
                      <span className="flex items-center gap-1.5 text-muted-foreground">
                        <span
                          aria-hidden
                          className="size-1.5 shrink-0 rounded-full"
                          style={{ backgroundColor: color }}
                        />
                        {label}
                      </span>
                      <span className="font-medium text-foreground tabular-nums">
                        {formatValue(val)}
                      </span>
                    </div>
                  );
                })}
                {activeProviders.length > 1 ? (
                  <div className="mt-1 flex items-center justify-between gap-4 border-t border-border/60 pt-1">
                    <span className="text-muted-foreground">{t("usage.tokens.totals")}</span>
                    <span className="font-semibold text-foreground tabular-nums">
                      {formatValue(activeColumn.total)}
                    </span>
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}
        </div>
      </div>

      {/* X-axis date labels aligned dead-center beneath each day column */}
      <div
        aria-hidden
        className={cn(
          "flex pl-16.5 text-xs text-muted-foreground tabular-nums",
          isLine ? "gap-0" : "gap-1.5",
        )}
      >
        {days.map((day, idx) => (
          <div key={day} className="flex min-w-0 flex-1 justify-center overflow-visible">
            {labelIndices.includes(idx) ? (
              <span className="whitespace-nowrap">{formatColumn(day)}</span>
            ) : null}
          </div>
        ))}
      </div>

      {/* Accessible data table for screen readers and keyboard/DOM inspection */}
      <div className="sr-only">
        <table>
          <caption>{metric === "cost" ? t("usage.tokens.dailyCost") : t("usage.tokens.dailyTokens")}</caption>
          <thead>
            <tr>
              <th scope="col">{hourly ? t("usage.chart.hourColumn") : t("usage.tokens.dayColumn")}</th>
              {activeProviders.map((provider) => (
                <th key={provider} scope="col">
                  {PROVIDER_PRESENTATION[provider].label}
                </th>
              ))}
              {activeProviders.length > 1 ? (
                <th scope="col">{t("usage.tokens.totalColumn")}</th>
              ) : null}
            </tr>
          </thead>
          <tbody>
            {columns.map((column) => (
              <tr key={column.day}>
                <th scope="row">{formatColumn(column.day)}</th>
                {activeProviders.map((provider) => {
                  const val = column.segments.find((s) => s.provider === provider)?.value ?? 0;
                  return <td key={provider}>{formatValue(val)}</td>;
                })}
                {activeProviders.length > 1 ? <td>{formatValue(column.total)}</td> : null}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
