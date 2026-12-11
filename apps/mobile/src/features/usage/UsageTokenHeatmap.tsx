import type {
  HeatmapDay,
  HeatmapGrade,
  LedgerHeatmap,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { formatTokens, formatUsd } from "@goat2/shared/usageFormat";
import { useRef, useState, type ComponentRef } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useFormattingLocale, useSafeGT } from "../../i18n/safeGT";
import type { UsageChartMetric } from "./usageChartData";
import { HEATMAP_LABEL_WIDTH, heatmapLayout } from "./usageHeatmapLayout";

/**
 * GitHub-style contribution calendar of 30D and All ($dev-design: monochrome ink intensity, neutral chrome, semantic
 * tokens only). Sunday-first week columns, a five-step quartile scale, a Less to More legend, and the tapped day's
 * tokens, cost and sessions. A month fits the width with larger cells; a year or more scrolls sideways and opens on
 * its latest weeks, so a 375 pt phone never clips a column.
 */
export interface UsageTokenHeatmapProps {
  readonly heatmap: LedgerHeatmap;
  readonly metric: UsageChartMetric;
}


const LEGEND_CELL = 11;

/** Ink strength per grade, on the foreground token. */
const GRADE_OPACITY: Readonly<Record<HeatmapGrade, number>> = { 0: 0.07, 1: 0.25, 2: 0.45, 3: 0.7, 4: 1 };
const GRADES: readonly HeatmapGrade[] = [0, 1, 2, 3, 4];

function safeFormat(locale: string, options: Intl.DateTimeFormatOptions, date: Date): string {
  try {
    return new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" }).format(date);
  } catch {
    return new Intl.DateTimeFormat("en-US", { ...options, timeZone: "UTC" }).format(date);
  }
}

function dayDate(date: string): Date {
  return new Date(`${date}T12:00:00Z`);
}

export function UsageTokenHeatmap({ heatmap, metric }: UsageTokenHeatmapProps) {
  const gt = useSafeGT();
  const locale = useFormattingLocale();
  const scrollRef = useRef<ComponentRef<typeof ScrollView>>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const { cell, gap, step, width: gridWidth, scrolls } = heatmapLayout(heatmap.weeks);
  const columns: HeatmapDay[][] = Array.from({ length: heatmap.weeks }, () => []);
  for (const day of heatmap.days) columns[day.week]?.push(day);
  const picked = selected === null ? undefined : heatmap.days.find((day) => day.date === selected && day.inRange);

  const weekdayLabel = (row: number) =>
    safeFormat(locale, { weekday: "short" }, new Date(Date.UTC(2026, 0, 4 + row, 12)));
  const monthLabel = (month: number, year: number) =>
    safeFormat(locale, { month: "short" }, new Date(Date.UTC(year, month, 15, 12)));
  const longDate = (date: string) =>
    safeFormat(locale, { year: "numeric", month: "short", day: "numeric", weekday: "short" }, dayDate(date));
  const value = (day: HeatmapDay) =>
    metric === "cost" ? formatUsd(day.costUsd) : gt("{tokens} tokens", { tokens: formatTokens(day.totalTokens) });

  const grid = (
    <View style={{ width: gridWidth }}>
      <View style={{ height: 14, width: gridWidth }} className="relative">
        {heatmap.months.map((marker) => (
          <Text
            key={`${marker.year}-${marker.month}`}
            numberOfLines={1}
            className="absolute top-0 text-3xs text-foreground-tertiary"
            style={{ left: marker.week * step }}
          >
            {monthLabel(marker.month, marker.year)}
          </Text>
        ))}
      </View>
      <View className="flex-row" style={{ gap }}>
        {columns.map((week, index) => (
          <View key={index} style={{ gap }}>
            {week.map((day) => (
              <Pressable
                key={day.date}
                disabled={!day.inRange}
                accessibilityRole="button"
                accessibilityLabel={day.inRange ? `${longDate(day.date)}: ${value(day)}` : undefined}
                accessibilityState={{ selected: day.date === selected }}
                onPress={() => setSelected((current) => (current === day.date ? null : day.date))}
                style={{ width: cell, height: cell }}
                className={
                  day.date === selected
                    ? "rounded-[3px] border border-foreground"
                    : "rounded-[3px]"
                }
              >
                {day.inRange ? (
                  <View
                    className="flex-1 rounded-[3px] bg-foreground"
                    style={{ opacity: GRADE_OPACITY[day.grade] }}
                  />
                ) : null}
              </Pressable>
            ))}
          </View>
        ))}
      </View>
    </View>
  );

  return (
    <View className="gap-3" testID="usage-token-heatmap">
      <View className="flex-row">
        <View style={{ width: HEATMAP_LABEL_WIDTH, paddingTop: 14 }}>
          {[0, 1, 2, 3, 4, 5, 6].map((row) => (
            <View key={row} style={{ height: step }} className="justify-center">
              {row % 2 === 1 ? (
                <Text numberOfLines={1} className="text-3xs text-foreground-tertiary">
                  {weekdayLabel(row)}
                </Text>
              ) : null}
            </View>
          ))}
        </View>
        {scrolls ? (
          <ScrollView
            ref={scrollRef}
            horizontal
            showsHorizontalScrollIndicator={false}
            className="min-w-0 flex-1"
            onContentSizeChange={() => scrollRef.current?.scrollToEnd({ animated: false })}
          >
            {grid}
          </ScrollView>
        ) : (
          <View className="min-w-0 flex-1">{grid}</View>
        )}
      </View>

      {picked !== undefined ? (
        <View
          accessibilityLiveRegion="polite"
          className="gap-0.5 rounded-xl border border-border-subtle bg-subtle px-3 py-2"
        >
          <Text className="text-xs font-goat-medium text-foreground">{longDate(picked.date)}</Text>
          <Text className="text-xs tabular-nums text-foreground-muted">
            {[
              gt("{tokens} tokens", { tokens: formatTokens(picked.totalTokens) }),
              formatUsd(picked.costUsd),
              picked.sessions === null
                ? null
                : gt("{count, plural, one {# session} other {# sessions}}", { count: picked.sessions }),
            ]
              .filter((part) => part !== null)
              .join(" · ")}
          </Text>
        </View>
      ) : null}

      <View className="flex-row items-center justify-between gap-3">
        <Text className="shrink text-xs text-foreground-muted" numberOfLines={1}>
          {gt("{count, plural, one {# active day} other {# active days}}", {
            count: heatmap.activeDays,
          })}
        </Text>
        <View className="flex-row items-center gap-1">
          <Text className="text-3xs text-foreground-tertiary">{gt("Less")}</Text>
          {GRADES.map((grade) => (
            <View
              key={grade}
              className="rounded-[3px] bg-foreground"
              style={{ width: LEGEND_CELL, height: LEGEND_CELL, opacity: GRADE_OPACITY[grade] }}
            />
          ))}
          <Text className="text-3xs text-foreground-tertiary">{gt("More")}</Text>
        </View>
      </View>
    </View>
  );
}
