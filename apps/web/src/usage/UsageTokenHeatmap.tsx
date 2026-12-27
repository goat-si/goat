// GitHub-style contribution calendar of CLI token use for 30D and All ($dev-design: monochrome ink intensity, neutral
// chrome, no gradients or shadows on the grid, semantic tokens only). Sunday-first week columns, localized weekday and
// month labels, a five-step quartile scale, a Less to More legend, and a tooltip with the day's tokens, cost and
// sessions on hover or keyboard focus (arrow keys move by day and week, Home and End jump to the ends).
import { useState } from "react";
import type { HeatmapDay, HeatmapGrade, LedgerHeatmap } from "@goat2/usage-model";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { formatCount, formatUsd } from "./usageNumberFormat";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";

export interface UsageTokenHeatmapProps {
  readonly heatmap: LedgerHeatmap;
  readonly metric: "tokens" | "cost";
}

/** Cell edge and gap in px for a year or more of weeks, and for a month (few weeks get larger cells). The grid and its
 * labels are placed from these; only the tooltip reads the hovered cell's box, as the grid may scroll. */
const LONG = { cell: 11, gap: 3 } as const;
const SHORT = { cell: 22, gap: 4 } as const;
const SHORT_MAX_WEEKS = 10;
const LABEL_WIDTH = 36;
const LEGEND_CELL = 11;

const GRADE_CLASS: Readonly<Record<HeatmapGrade, string>> = {
  0: "bg-foreground/[0.07]",
  1: "bg-foreground/25",
  2: "bg-foreground/45",
  3: "bg-foreground/70",
  4: "bg-foreground",
};

const GRADES: readonly HeatmapGrade[] = [0, 1, 2, 3, 4];

/** A day key "YYYY-MM-DD" read as that calendar day (noon UTC, so no zone moves it). */
function dayDate(date: string): Date {
  return new Date(`${date}T12:00:00Z`);
}

function safeFormat(locale: string, options: Intl.DateTimeFormatOptions, date: Date): string {
  try {
    return new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" }).format(date);
  } catch {
    return new Intl.DateTimeFormat("en-US", { ...options, timeZone: "UTC" }).format(date);
  }
}

/** A long history opens on its latest weeks. Module scope keeps the ref stable, so a re-render never scrolls back. */
function scrollToLatest(node: HTMLDivElement | null): void {
  if (node) node.scrollLeft = node.scrollWidth;
}

export function UsageTokenHeatmap({ heatmap, metric }: UsageTokenHeatmapProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const inRange = heatmap.days.filter((day) => day.inRange);
  const lastDate = inRange.at(-1)?.date ?? "";
  const [focusDate, setFocusDate] = useState<string | null>(null);
  const [tip, setTip] = useState<{ readonly date: string; readonly left: number; readonly top: number; readonly align: "start" | "center" | "end" } | null>(null);
  const tipDate = tip?.date ?? null;
  const { cell, gap } = heatmap.weeks <= SHORT_MAX_WEEKS ? SHORT : LONG;
  const step = cell + gap;
  // The tooltip sits in the card, outside the scrolling grid, below the cell it describes.
  const showTip = (date: string, target: HTMLElement) => {
    const card = target.closest<HTMLElement>("[data-usage-heatmap]");
    if (!card) return;
    const cardBox = card.getBoundingClientRect();
    const box = target.getBoundingClientRect();
    const center = box.left + box.width / 2 - cardBox.left;
    const align = center < 140 ? "start" : center > cardBox.width - 140 ? "end" : "center";
    setTip({ date, left: align === "start" ? box.left - cardBox.left : align === "end" ? box.right - cardBox.left : center, top: box.bottom - cardBox.top + 6, align });
  };
  const hideTip = (date: string) => setTip((current) => (current?.date === date ? null : current));
  const rovingDate = focusDate !== null && inRange.some((day) => day.date === focusDate) ? focusDate : lastDate;
  const tipDay = tipDate === null ? undefined : heatmap.days.find((day) => day.date === tipDate && day.inRange);

  // Sunday 2026-01-04: Monday, Wednesday and Friday follow it on rows 1, 3 and 5.
  const weekdayLabel = (row: number) => safeFormat(locale, { weekday: "short" }, new Date(Date.UTC(2026, 0, 4 + row, 12)));
  const monthLabel = (month: number, year: number) => safeFormat(locale, { month: "short" }, new Date(Date.UTC(year, month, 15, 12)));
  const longDate = (date: string) => safeFormat(locale, { year: "numeric", month: "short", day: "numeric", weekday: "short" }, dayDate(date));

  const valueText = (day: HeatmapDay) =>
    metric === "cost" ? formatUsd(day.costUsd) : t("usage.heatmap.tokens", { tokens: formatTokens(day.totalTokens) });
  const sessionsText = (day: HeatmapDay) =>
    day.sessions === null
      ? null
      : t(day.sessions === 1 ? "usage.heatmap.sessionOne" : "usage.heatmap.sessionOther", { count: formatCount(day.sessions) });
  const cellLabel = (day: HeatmapDay) =>
    [longDate(day.date), t("usage.heatmap.tokens", { tokens: formatTokens(day.totalTokens) }), formatUsd(day.costUsd), sessionsText(day)]
      .filter((part): part is string => part !== null)
      .join(", ");

  const move = (from: string, key: string): string | null => {
    const index = inRange.findIndex((day) => day.date === from);
    if (index < 0) return null;
    const delta = key === "ArrowUp" ? -1 : key === "ArrowDown" ? 1 : key === "ArrowLeft" ? -7 : key === "ArrowRight" ? 7 : 0;
    if (key === "Home") return inRange[0]?.date ?? null;
    if (key === "End") return inRange.at(-1)?.date ?? null;
    if (delta === 0) return null;
    return inRange[Math.max(0, Math.min(inRange.length - 1, index + delta))]?.date ?? null;
  };

  const gridWidth = heatmap.weeks * step - gap;
  const gridHeight = 7 * step - gap;

  return (
    <div data-usage-heatmap="" className="relative flex flex-col gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 pt-3.5 pb-3">
      <div className="flex flex-wrap items-baseline justify-between gap-2 text-xs text-muted-foreground tabular-nums">
        <span data-usage-heatmap-summary="">
          {t(heatmap.activeDays === 1 ? "usage.heatmap.activeDayOne" : "usage.heatmap.activeDayOther", { count: formatCount(heatmap.activeDays) })}
          {" · "}
          {metric === "cost" ? formatUsd(heatmap.costUsd) : t("usage.heatmap.tokens", { tokens: formatTokens(heatmap.totalTokens) })}
        </span>
        {heatmap.startDate && heatmap.endDate ? (
          <span>
            {safeFormat(locale, { year: "numeric", month: "short", day: "numeric" }, dayDate(heatmap.startDate))}
            {" – "}
            {safeFormat(locale, { year: "numeric", month: "short", day: "numeric" }, dayDate(heatmap.endDate))}
          </span>
        ) : null}
      </div>

      <div className="relative overflow-x-auto pb-1" ref={scrollToLatest}>
        <div className="relative" style={{ width: LABEL_WIDTH + gridWidth, paddingTop: 18 }}>
          <div aria-hidden className="absolute top-0 h-4 text-xs leading-none text-muted-foreground" style={{ left: LABEL_WIDTH }}>
            {heatmap.months.map((marker) => (
              <span
                key={`${marker.year}-${marker.month}`}
                data-usage-heatmap-month={marker.month}
                className="absolute whitespace-nowrap"
                style={{ left: marker.week * step }}
              >
                {monthLabel(marker.month, marker.year)}
              </span>
            ))}
          </div>

          <div className="flex">
            <div aria-hidden className="relative shrink-0 text-xs leading-none text-muted-foreground" style={{ width: LABEL_WIDTH, height: gridHeight }}>
              {[1, 3, 5].map((row) => (
                <span
                  key={row}
                  data-usage-heatmap-weekday={row}
                  className="absolute left-0 whitespace-nowrap"
                  style={{ top: row * step + (cell - 12) / 2 }}
                >
                  {weekdayLabel(row)}
                </span>
              ))}
            </div>

            <div
              role="group"
              aria-label={t("usage.heatmap.aria")}
              className="relative"
              style={{ width: gridWidth, height: gridHeight }}
              onMouseLeave={() => setTip(null)}
            >
              {heatmap.days.map((day) =>
                day.inRange ? (
                  <button
                    key={day.date}
                    type="button"
                    data-usage-heatmap-cell={day.date}
                    data-grade={day.grade}
                    tabIndex={day.date === rovingDate ? 0 : -1}
                    aria-label={cellLabel(day)}
                    onMouseEnter={(event) => showTip(day.date, event.currentTarget)}
                    onFocus={(event) => {
                      setFocusDate(day.date);
                      showTip(day.date, event.currentTarget);
                    }}
                    onBlur={() => hideTip(day.date)}
                    onKeyDown={(event) => {
                      if (event.key === "Escape") {
                        setTip(null);
                        return;
                      }
                      const next = move(day.date, event.key);
                      if (next === null) return;
                      event.preventDefault();
                      setFocusDate(next);
                      const grid = event.currentTarget.parentElement;
                      grid?.querySelector<HTMLButtonElement>(`[data-usage-heatmap-cell="${next}"]`)?.focus();
                    }}
                    className={cn(
                      "absolute rounded-[2px] outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-background",
                      GRADE_CLASS[day.grade],
                      tipDate === day.date && "ring-1 ring-foreground/60",
                    )}
                    style={{ left: day.week * step, top: day.weekday * step, width: cell, height: cell }}
                  />
                ) : null,
              )}
            </div>
          </div>

        </div>
      </div>

      {tipDay && tip ? (
        <div
          role="tooltip"
          data-usage-heatmap-tooltip={tipDay.date}
          className={cn(
            "pointer-events-none absolute z-20 min-w-36 rounded-xl border border-border bg-popover px-3 py-2 text-[length:max(12px,0.75rem)] text-popover-foreground shadow-md",
            tip.align === "center" ? "-translate-x-1/2" : tip.align === "end" ? "-translate-x-full" : "",
          )}
          style={{ left: tip.left, top: tip.top }}
        >
          <div className="mb-1 font-semibold text-foreground">{longDate(tipDay.date)}</div>
          <div className="flex flex-col gap-0.5 tabular-nums">
            <span className="font-medium text-foreground">{valueText(tipDay)}</span>
            <span className="text-muted-foreground">
              {metric === "cost" ? t("usage.heatmap.tokens", { tokens: formatTokens(tipDay.totalTokens) }) : formatUsd(tipDay.costUsd)}
            </span>
            {sessionsText(tipDay) !== null ? <span className="text-muted-foreground">{sessionsText(tipDay)}</span> : null}
          </div>
        </div>
      ) : null}

      <div className="flex items-center justify-end gap-1.5 text-xs text-muted-foreground" data-usage-heatmap-legend="">
        <span>{t("usage.heatmap.less")}</span>
        {GRADES.map((grade) => (
          <span key={grade} aria-hidden data-grade={grade} className={cn("rounded-[2px]", GRADE_CLASS[grade])} style={{ width: LEGEND_CELL, height: LEGEND_CELL }} />
        ))}
        <span>{t("usage.heatmap.more")}</span>
      </div>
    </div>
  );
}
