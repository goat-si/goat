import { formatDayShort, formatTokens, formatUsd } from "@goat2/shared/usageFormat";
import type { DailyTotals } from "@goat2/shared/usageMerge";
import { useState } from "react";
import { Pressable, View } from "react-native";
import Svg, { Path } from "react-native-svg";

import { AppText as Text } from "../../components/ui/AppText";
import { buildChartDays, stackedLineBands, type UsageChartMetric } from "./usageChartData";
import { PROVIDER_LABEL, useProviderColors } from "./usageProviders";

/** Bars stack providers in each column; Line draws the same stack as bands (each provider on the ones below it). */
export type UsageChartKind = "bar" | "line";

export interface UsageDailyChartProps {
  readonly days: readonly string[];
  readonly daily: readonly DailyTotals[];
  readonly metric: UsageChartMetric;
  readonly height: number;
  readonly kind?: UsageChartKind;
  /** Names a column in the tooltip and its accessibility label (days by default). */
  readonly formatLabel?: (key: string) => string;
}

function niceMax(peak: number): number {
  if (!Number.isFinite(peak) || peak <= 0) return 0;
  const rawStep = peak / 2;
  const mag = 10 ** Math.floor(Math.log10(rawStep));
  const norm = rawStep / mag;
  const step = (norm > 5 ? 10 : norm > 2 ? 5 : norm > 1 ? 2 : 1) * mag;
  return Math.ceil(peak / step) * step;
}

function formatCompact(value: number, metric: UsageChartMetric): string {
  if (value <= 0) return "0";
  return metric === "cost" ? formatUsd(value) : formatTokens(value);
}

/**
 * Stacked usage chart for Mobile ($dev-design parity with Web):
 * - Neutral chrome & hairline gridlines; provider colors strictly in the data.
 * - Compact Y-axis max/mid ticks with tabular numerals.
 * - Bar: stacked columns, a single column capped in width so 1D never over-stretches.
 * - Line: the same vertical stack as bands, so the top edge reads as the column total.
 * - Tap any column to inspect its label, total, and per-provider breakdown.
 */
export function UsageDailyChart({
  days,
  daily,
  metric,
  height,
  kind = "bar",
  formatLabel = formatDayShort,
}: UsageDailyChartProps) {
  const colors = useProviderColors();
  const [selectedDay, setSelectedDay] = useState<string | null>(null);
  const [plotWidth, setPlotWidth] = useState(0);
  const chartDays = buildChartDays(days, daily, metric);
  const rawPeak = chartDays.reduce((peak, day) => Math.max(peak, day.total), 0);
  const scaleMax = niceMax(rawPeak);
  const active = selectedDay ? (chartDays.find((d) => d.day === selectedDay) ?? null) : null;
  const isSingleDay = chartDays.length === 1;
  const isLine = kind === "line";
  const barGapClass = isLine ? "" : chartDays.length > 35 ? "gap-px" : "gap-1";
  const bands = isLine ? stackedLineBands(chartDays, { width: plotWidth, height, scaleMax }) : [];

  return (
    <View className="gap-2" testID={`usage-chart-${kind}`}>
      {active !== null ? (
        <View
          accessibilityLiveRegion="polite"
          className="gap-1.5 rounded-xl border border-border-subtle bg-subtle px-3 py-2"
        >
          <View className="flex-row items-baseline justify-between gap-2">
            <Text className="text-xs font-goat-medium text-foreground">
              {formatLabel(active.day)}
            </Text>
            <Text className="text-xs font-goat-semibold tabular-nums text-foreground">
              {formatCompact(active.total, metric)}
            </Text>
          </View>
          <View className="flex-row flex-wrap gap-x-3 gap-y-1">
            {active.values
              .filter((entry) => entry.value > 0)
              .map((entry) => (
                <View key={entry.provider} className="flex-row items-center gap-1">
                  <View
                    className="size-1.5 rounded-full"
                    style={{ backgroundColor: colors[entry.provider] }}
                  />
                  <Text className="text-xs text-foreground-muted">
                    {PROVIDER_LABEL[entry.provider]}
                  </Text>
                  <Text className="text-xs tabular-nums text-foreground">
                    {formatCompact(entry.value, metric)}
                  </Text>
                </View>
              ))}
          </View>
        </View>
      ) : null}

      <View className="flex-row items-stretch gap-2">
        <View style={{ height }} className="w-11 justify-between py-0.5">
          <Text
            numberOfLines={1}
            className="text-right text-3xs tabular-nums text-foreground-tertiary"
          >
            {formatCompact(scaleMax, metric)}
          </Text>
          <Text
            numberOfLines={1}
            className="text-right text-3xs tabular-nums text-foreground-tertiary"
          >
            {scaleMax > 0 ? formatCompact(scaleMax / 2, metric) : ""}
          </Text>
          <Text
            numberOfLines={1}
            className="text-right text-3xs tabular-nums text-foreground-tertiary"
          >
            0
          </Text>
        </View>

        <View
          style={{ height }}
          className="relative min-w-0 flex-1"
          onLayout={(event) => setPlotWidth(Math.round(event.nativeEvent.layout.width))}
        >
          <View pointerEvents="none" className="absolute inset-0 justify-between">
            <View className="border-t border-border-subtle opacity-60" />
            <View className="border-t border-border-subtle opacity-60" />
            <View className="border-t border-border-subtle" />
          </View>

          {isLine && bands.length > 0 ? (
            <View pointerEvents="none" className="absolute inset-0">
              <Svg width={plotWidth} height={height}>
                {bands.map((band) => (
                  <Path
                    key={`${band.provider}-area`}
                    d={band.area}
                    fill={colors[band.provider]}
                    fillOpacity={active === null ? 0.28 : 0.16}
                  />
                ))}
                {bands.map((band) => (
                  <Path
                    key={`${band.provider}-line`}
                    d={band.line}
                    stroke={colors[band.provider]}
                    strokeWidth={1.75}
                    strokeLinejoin="round"
                    strokeLinecap="round"
                    fill="none"
                  />
                ))}
              </Svg>
            </View>
          ) : null}

          <View
            className={`h-full flex-row items-end ${barGapClass} ${isSingleDay && !isLine ? "justify-center" : ""}`}
          >
            {/* Use column-reverse: provider values are bottom-first and Hermes lacks toReversed. */}
            {chartDays.map((day) => {
              const nonZero = day.values.filter((entry) => entry.value > 0);
              const isSelected = active?.day === day.day;
              const isDimmed = active !== null && !isSelected;
              const totalPx =
                scaleMax > 0 && day.total > 0
                  ? Math.max(2, Math.min(height, (day.total / scaleMax) * height))
                  : 0;
              return (
                <Pressable
                  key={day.day}
                  accessibilityRole="button"
                  accessibilityLabel={`${formatLabel(day.day)}: ${formatCompact(day.total, metric)}`}
                  accessibilityState={{ selected: isSelected }}
                  onPress={() => setSelectedDay((prev) => (prev === day.day ? null : day.day))}
                  className={
                    isSingleDay && !isLine
                      ? "h-full w-11 items-center justify-end"
                      : "h-full min-w-0 flex-1 items-center justify-end"
                  }
                >
                  {isLine ? (
                    isSelected ? (
                      <View className="h-full w-px bg-foreground-tertiary" />
                    ) : null
                  ) : totalPx > 0 ? (
                    <View
                      className="w-full flex-col-reverse overflow-hidden rounded-t-[3px]"
                      style={{
                        height: totalPx,
                        maxWidth: isSingleDay ? 44 : 28,
                        opacity: isDimmed ? 0.45 : 1,
                      }}
                    >
                      {nonZero.map((entry) => (
                        <View
                          key={entry.provider}
                          style={{
                            height: day.total > 0 ? (entry.value / day.total) * totalPx : 0,
                            backgroundColor: colors[entry.provider],
                          }}
                        />
                      ))}
                    </View>
                  ) : null}
                </Pressable>
              );
            })}
          </View>
        </View>
      </View>
    </View>
  );
}
