import { formatDayShort, formatTokens, formatUsd } from "@goat/shared/usageFormat";
import type { DailyTotals } from "@goat/shared/usageMerge";
import { useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { buildChartDays, type UsageChartMetric } from "./usageChartData";
import { PROVIDER_LABEL, useProviderColors } from "./usageProviders";

export interface UsageDailyChartProps {
  readonly days: readonly string[];
  readonly daily: readonly DailyTotals[];
  readonly metric: UsageChartMetric;
  readonly height: number;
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
 * Redesigned stacked daily bar chart for Mobile ($dev-design parity with Web):
 * - Neutral chrome & hairline gridlines; provider colors strictly in bar data segments.
 * - Compact Y-axis max/mid ticks with tabular numerals.
 * - Clean single-day bar width cap so `24h` / single-day ranges never over-stretch.
 * - Tap any day bar to inspect exact date, total, and per-provider breakdown.
 */
export function UsageDailyChart({ days, daily, metric, height }: UsageDailyChartProps) {
  const colors = useProviderColors();
  const [selectedDay, setSelectedDay] = useState<string | null>(null);
  const chartDays = buildChartDays(days, daily, metric);
  const rawPeak = chartDays.reduce((peak, day) => Math.max(peak, day.total), 0);
  const scaleMax = niceMax(rawPeak);
  const active = selectedDay ? chartDays.find((d) => d.day === selectedDay) ?? null : null;
  const isSingleDay = chartDays.length === 1;
  const barGapClass = chartDays.length > 35 ? "gap-px" : "gap-1";

  return (
    <View className="gap-2">
      {active !== null ? (
        <View
          accessibilityLiveRegion="polite"
          className="gap-1.5 rounded-xl border border-border-subtle bg-subtle px-3 py-2"
        >
          <View className="flex-row items-baseline justify-between gap-2">
            <Text className="text-xs font-goat-medium text-foreground">
              {formatDayShort(active.day)}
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
            className="text-right text-[10px] tabular-nums text-foreground-tertiary"
          >
            {formatCompact(scaleMax, metric)}
          </Text>
          <Text
            numberOfLines={1}
            className="text-right text-[10px] tabular-nums text-foreground-tertiary"
          >
            {scaleMax > 0 ? formatCompact(scaleMax / 2, metric) : ""}
          </Text>
          <Text
            numberOfLines={1}
            className="text-right text-[10px] tabular-nums text-foreground-tertiary"
          >
            0
          </Text>
        </View>

        <View style={{ height }} className="relative min-w-0 flex-1">
          <View
            pointerEvents="none"
            className="absolute inset-0 justify-between"
          >
            <View className="border-t border-border-subtle opacity-60" />
            <View className="border-t border-border-subtle opacity-60" />
            <View className="border-t border-border-subtle" />
          </View>

          <View
            className={`h-full flex-row items-end ${barGapClass} ${isSingleDay ? "justify-center" : ""}`}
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
                  accessibilityLabel={`${formatDayShort(day.day)}: ${formatCompact(day.total, metric)}`}
                  accessibilityState={{ selected: isSelected }}
                  onPress={() => setSelectedDay((prev) => (prev === day.day ? null : day.day))}
                  className={
                    isSingleDay
                      ? "h-full w-11 items-center justify-end"
                      : "h-full min-w-0 flex-1 items-center justify-end"
                  }
                >
                  {totalPx > 0 ? (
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
