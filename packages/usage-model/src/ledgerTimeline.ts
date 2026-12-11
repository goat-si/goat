// Hourly (1D) series and the contribution calendar (30D, All) of a CLI usage ledger bucket.
//
// The host keys hours "YYYY-MM-DDTHH" and days "YYYY-MM-DD" in its own time zone (crates/goat2-host-engines
// usage_ledger/aggregate.rs). Hours are folded by hour of day, so a merged fleet ledger whose machines sit in other
// zones still reads as one day of 24 hours.
import type { UsageLedgerBucket } from "@goat2/contracts-rs";
import type { UsageProviderKind } from "@goat2/contracts";
import type { DailyTotals } from "./dailyTotals.ts";
import { PROVIDER_ORDER } from "./drivers.ts";
import type { LedgerChartSeries } from "./ledgerChart.ts";

const HOUR_KEY_RE = /^\d{4}-\d{2}-\d{2}T(\d{2})$/;
const DAY_KEY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;
const DAY_MS = 86_400_000;
/** Weeks the all-time calendar shows at least, so a short history still reads as a year. */
export const HEATMAP_MIN_ALL_WEEKS = 53;
/** Most weeks the calendar draws (two years and a little, as the host sends at most 731 days). */
export const HEATMAP_MAX_WEEKS = 106;

/** The 24 hour keys of the hourly series, "00" to "23". */
export const HOURS_OF_DAY: readonly string[] = Array.from({ length: 24 }, (_, hour) => String(hour).padStart(2, "0"));

function positive(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : 0;
}

/** True when the bucket carries hourly rows (hosts before them send none). */
export function ledgerBucketHasHours(bucket: UsageLedgerBucket): boolean {
  return Array.isArray(bucket.byHour);
}

/** The today bucket as 24 stacked hour columns ("00".."23"), or null when the host sent no hourly rows. */
export function buildLedgerHourlyChartSeriesWithResolver(
  bucket: UsageLedgerBucket,
  resolveProviderKind: (provider: string) => UsageProviderKind | null,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
): LedgerChartSeries | null {
  if (!ledgerBucketHasHours(bucket)) return null;
  const byHour = new Map<string, Map<UsageProviderKind, { costUsd: number; totalTokens: number }>>();
  const active = new Set<UsageProviderKind>();
  for (const row of bucket.byHour ?? []) {
    const match = HOUR_KEY_RE.exec(row.hour);
    const hour = match?.[1];
    if (hour === undefined || Number(hour) > 23) continue;
    const kind = resolveProviderKind(row.provider);
    if (kind === null || hiddenProviders.has(kind)) continue;
    const totalTokens = positive(row.aggregate.totalTokens);
    const costUsd = positive(row.aggregate.effectiveCostUsd);
    if (totalTokens === 0 && costUsd === 0) continue;
    active.add(kind);
    let providers = byHour.get(hour);
    if (providers === undefined) {
      providers = new Map();
      byHour.set(hour, providers);
    }
    const entry = providers.get(kind) ?? { costUsd: 0, totalTokens: 0 };
    providers.set(kind, { costUsd: entry.costUsd + costUsd, totalTokens: entry.totalTokens + totalTokens });
  }
  const daily: DailyTotals[] = HOURS_OF_DAY.map((hour) => {
    const providers = byHour.get(hour) ?? new Map<UsageProviderKind, { costUsd: number; totalTokens: number }>();
    let totalTokens = 0;
    let costUsd = 0;
    for (const entry of providers.values()) {
      totalTokens += entry.totalTokens;
      costUsd += entry.costUsd;
    }
    return { day: hour, totalTokens, costUsd, byProvider: providers };
  });
  return {
    providers: PROVIDER_ORDER.filter((kind) => !hiddenProviders.has(kind) && active.has(kind)),
    days: HOURS_OF_DAY,
    daily,
  };
}

/** Intensity of a calendar day: 0 is no usage, 1 to 4 the quartile of the day among the days with usage. */
export type HeatmapGrade = 0 | 1 | 2 | 3 | 4;

export interface HeatmapDay {
  /** "YYYY-MM-DD" in the host's zone. */
  readonly date: string;
  readonly totalTokens: number;
  readonly costUsd: number;
  /** Distinct sessions that day, or null when a host did not count them. */
  readonly sessions: number | null;
  readonly grade: HeatmapGrade;
  /** False for the padding days of the first and last week, outside the range shown. */
  readonly inRange: boolean;
  /** Column: weeks since the first Sunday of the grid. */
  readonly week: number;
  /** Row: 0 Sunday to 6 Saturday. */
  readonly weekday: number;
}

export interface HeatmapMonthMarker {
  /** 0 January to 11 December. */
  readonly month: number;
  readonly year: number;
  readonly week: number;
}

export interface LedgerHeatmap {
  readonly days: readonly HeatmapDay[];
  readonly weeks: number;
  readonly months: readonly HeatmapMonthMarker[];
  readonly startDate: string | null;
  readonly endDate: string | null;
  readonly activeDays: number;
  readonly totalTokens: number;
  readonly costUsd: number;
}

function parseDayMs(day: string): number | null {
  const match = DAY_KEY_RE.exec(day);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]) - 1;
  const date = Number(match[3]);
  const ms = Date.UTC(year, month, date);
  const check = new Date(ms);
  return check.getUTCFullYear() === year && check.getUTCMonth() === month && check.getUTCDate() === date ? ms : null;
}

function dayKey(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
}

function todayIn(nowMs: number, timeZone: string | undefined): string {
  try {
    const parts = new Intl.DateTimeFormat("en-US", { timeZone: timeZone?.trim() || "UTC", year: "numeric", month: "2-digit", day: "2-digit" }).formatToParts(new Date(nowMs));
    const get = (type: string) => parts.find((part) => part.type === type)?.value ?? "";
    const key = `${get("year")}-${get("month")}-${get("day")}`;
    if (parseDayMs(key) !== null) return key;
  } catch {
    // An unknown zone reads as UTC.
  }
  return dayKey(nowMs);
}

/**
 * Quartile grades over the days with usage: a day's grade is where it falls in the sorted values of all active
 * days (share at or below it), so one heavy day does not flatten every other day to the lightest shade.
 */
export function heatmapGrades(values: readonly number[]): HeatmapGrade[] {
  const active = values.filter((value) => value > 0).sort((a, b) => a - b);
  const count = active.length;
  return values.map((value) => {
    if (!(value > 0) || count === 0) return 0;
    let atOrBelow = 0;
    let low = 0;
    let high = count;
    while (low < high) {
      const mid = (low + high) >> 1;
      if ((active[mid] ?? 0) <= value) low = mid + 1;
      else high = mid;
    }
    atOrBelow = low;
    const share = atOrBelow / count;
    return share <= 0.25 ? 1 : share <= 0.5 ? 2 : share <= 0.75 ? 3 : 4;
  });
}

/**
 * The bucket's days as a contribution calendar: Sunday-first week columns from the first day to the last.
 * "30d" shows the 30 days ending today; "all" the whole history the bucket carries, at least
 * HEATMAP_MIN_ALL_WEEKS weeks and at most HEATMAP_MAX_WEEKS. Grades follow the chosen metric.
 */
export function buildLedgerHeatmapWithResolver(
  bucket: UsageLedgerBucket,
  resolveProviderKind: (provider: string) => UsageProviderKind | null,
  options: {
    readonly range: "30d" | "all";
    readonly metric: "tokens" | "cost";
    readonly hiddenProviders?: ReadonlySet<UsageProviderKind>;
    readonly nowMs?: number;
    readonly timeZone?: string;
  },
): LedgerHeatmap {
  const hidden = options.hiddenProviders ?? new Set<UsageProviderKind>();
  const totals = new Map<number, { totalTokens: number; costUsd: number; sessions: number | null }>();
  for (const row of bucket.byDay) {
    const ms = parseDayMs(row.day);
    if (ms === null) continue;
    const kind = resolveProviderKind(row.provider);
    if (kind === null || hidden.has(kind)) continue;
    const entry = totals.get(ms) ?? { totalTokens: 0, costUsd: 0, sessions: 0 };
    const sessions = typeof row.sessionCount === "number" && Number.isFinite(row.sessionCount) ? row.sessionCount : null;
    totals.set(ms, {
      totalTokens: entry.totalTokens + positive(row.aggregate.totalTokens),
      costUsd: entry.costUsd + positive(row.aggregate.effectiveCostUsd),
      sessions: entry.sessions === null || sessions === null ? null : entry.sessions + sessions,
    });
  }

  const observed = [...totals.keys()].sort((a, b) => a - b);
  const todayMs = parseDayMs(todayIn(options.nowMs ?? Date.now(), options.timeZone)) ?? 0;
  const lastObserved = observed.at(-1);
  const endMs = lastObserved !== undefined && lastObserved > todayMs ? lastObserved : todayMs;
  let startMs: number;
  if (options.range === "30d") {
    startMs = endMs - 29 * DAY_MS;
  } else {
    const firstObserved = observed[0] ?? endMs;
    const minStart = endMs - (HEATMAP_MIN_ALL_WEEKS * 7 - 1) * DAY_MS;
    const maxStart = endMs - (HEATMAP_MAX_WEEKS * 7 - 7) * DAY_MS;
    startMs = Math.max(Math.min(firstObserved, minStart), maxStart);
  }

  const gridStart = startMs - new Date(startMs).getUTCDay() * DAY_MS;
  const gridEnd = endMs + (6 - new Date(endMs).getUTCDay()) * DAY_MS;
  const gridDays = Math.round((gridEnd - gridStart) / DAY_MS) + 1;
  const metricOf = (entry: { totalTokens: number; costUsd: number } | undefined) =>
    entry === undefined ? 0 : options.metric === "cost" ? entry.costUsd : entry.totalTokens;

  const inRangeValues: number[] = [];
  for (let ms = startMs; ms <= endMs; ms += DAY_MS) inRangeValues.push(metricOf(totals.get(ms)));
  const grades = heatmapGrades(inRangeValues);

  const days: HeatmapDay[] = [];
  let activeDays = 0;
  let totalTokens = 0;
  let costUsd = 0;
  for (let offset = 0; offset < gridDays; offset += 1) {
    const ms = gridStart + offset * DAY_MS;
    const inRange = ms >= startMs && ms <= endMs;
    const entry = inRange ? totals.get(ms) : undefined;
    const grade = inRange ? (grades[Math.round((ms - startMs) / DAY_MS)] ?? 0) : 0;
    if (entry !== undefined && (entry.totalTokens > 0 || entry.costUsd > 0)) {
      activeDays += 1;
      totalTokens += entry.totalTokens;
      costUsd += entry.costUsd;
    }
    days.push({
      date: dayKey(ms),
      totalTokens: entry?.totalTokens ?? 0,
      costUsd: entry?.costUsd ?? 0,
      sessions: entry === undefined ? (inRange ? 0 : null) : entry.sessions,
      grade,
      inRange,
      week: Math.floor(offset / 7),
      weekday: offset % 7,
    });
  }

  // A month label sits on the week holding the month's first shown day; labels closer than three weeks
  // to the one before are dropped so they never overlap (the first one gives way to a full month after it).
  const months: HeatmapMonthMarker[] = [];
  for (let ms = startMs; ms <= endMs; ms += DAY_MS) {
    const date = new Date(ms);
    if (ms !== startMs && date.getUTCDate() !== 1) continue;
    const marker = { month: date.getUTCMonth(), year: date.getUTCFullYear(), week: Math.floor((ms - gridStart) / DAY_MS / 7) };
    const previous = months.at(-1);
    if (previous !== undefined && marker.week - previous.week < 3) {
      if (months.length === 1 && previous.week === 0) months[0] = marker;
      continue;
    }
    months.push(marker);
  }

  return {
    days,
    weeks: Math.ceil(gridDays / 7),
    months,
    startDate: dayKey(startMs),
    endDate: dayKey(endMs),
    activeDays,
    totalTokens,
    costUsd,
  };
}

