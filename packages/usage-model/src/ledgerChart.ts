import type { UsageLedgerBucket } from "@goat2/contracts-rs";
import type { UsageProviderKind } from "@goat2/contracts";
import type { DailyTotals } from "./dailyTotals.ts";
import { PROVIDER_ORDER } from "./drivers.ts";

export type UsageLedgerRange = "today" | "7d" | "30d" | "90d" | "all";

export interface LedgerChartSeries {
  readonly providers: readonly UsageProviderKind[];
  readonly days: readonly string[];
  readonly daily: readonly DailyTotals[];
}

const DAY_MS = 24 * 60 * 60 * 1000;
const ISO_DAY_RE = /^\d{4}-\d{2}-\d{2}$/;
const MAX_ALL_RANGE_DAYS = 366;

function nonNegative(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : 0;
}

export function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

function resolveDayFormatter(timeZone: string | undefined): Intl.DateTimeFormat {
  const candidate = timeZone?.trim();
  if (candidate) {
    try {
      return new Intl.DateTimeFormat("en-US", {
        timeZone: candidate,
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
      });
    } catch {
      // Fall through to UTC on invalid time zones.
    }
  }
  return new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  });
}

function formatDayUtcMs(timestampMs: number, formatter: Intl.DateTimeFormat): string {
  const date = new Date(Number.isFinite(timestampMs) ? timestampMs : 0);
  const parts = formatter.formatToParts(date);
  let year = "1970";
  let month = "01";
  let day = "01";
  for (const part of parts) {
    if (part.type === "year") year = part.value.padStart(4, "0");
    else if (part.type === "month") month = part.value.padStart(2, "0");
    else if (part.type === "day") day = part.value.padStart(2, "0");
  }
  return `${year}-${month}-${day}`;
}

export function parseIsoDayUtcMs(day: string): number | null {
  if (!ISO_DAY_RE.test(day)) return null;
  const [yearStr, monthStr, dayStr] = day.split("-");
  const year = Number(yearStr);
  const month = Number(monthStr);
  const dayOfMonth = Number(dayStr);
  if (!Number.isInteger(year) || !Number.isInteger(month) || !Number.isInteger(dayOfMonth)) {
    return null;
  }
  const ms = Date.UTC(year, month - 1, dayOfMonth);
  const check = new Date(ms);
  if (
    check.getUTCFullYear() !== year ||
    check.getUTCMonth() !== month - 1 ||
    check.getUTCDate() !== dayOfMonth
  ) {
    return null;
  }
  return ms;
}

function formatUtcDayFromMs(utcMs: number): string {
  const d = new Date(utcMs);
  const y = String(d.getUTCFullYear()).padStart(4, "0");
  const m = String(d.getUTCMonth() + 1).padStart(2, "0");
  const day = String(d.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function buildContiguousDaysEndingAt(endDay: string, count: number): string[] {
  const endMs = parseIsoDayUtcMs(endDay);
  if (endMs === null || count <= 0) return [];
  const days: string[] = [];
  for (let offset = count - 1; offset >= 0; offset -= 1) {
    days.push(formatUtcDayFromMs(endMs - offset * DAY_MS));
  }
  return days;
}

function buildSpanDays(firstDay: string, lastDay: string): string[] {
  const startMs = parseIsoDayUtcMs(firstDay);
  const endMs = parseIsoDayUtcMs(lastDay);
  if (startMs === null || endMs === null || endMs < startMs) return [];
  const span = Math.round((endMs - startMs) / DAY_MS) + 1;
  if (span > MAX_ALL_RANGE_DAYS) return [];
  const days: string[] = [];
  for (let i = 0; i < span; i += 1) {
    days.push(formatUtcDayFromMs(startMs + i * DAY_MS));
  }
  return days;
}

export function buildLedgerDailyChartSeriesWithResolver(
  bucket: UsageLedgerBucket,
  resolveProviderKind: (provider: string) => UsageProviderKind | null,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
  range: UsageLedgerRange = "7d",
  nowMs: number = Date.now(),
  timeZone?: string,
): LedgerChartSeries {
  const formatter = resolveDayFormatter(timeZone);
  const todayDay = formatDayUtcMs(nowMs, formatter);

  const byDayMap = new Map<
    string,
    Map<UsageProviderKind, { costUsd: number; totalTokens: number }>
  >();
  const activeProviders = new Set<UsageProviderKind>();

  for (const row of bucket.byDay) {
    if (typeof row.day !== "string" || !ISO_DAY_RE.test(row.day)) continue;
    const providerKind = resolveProviderKind(row.provider);
    if (providerKind === null || hiddenProviders.has(providerKind)) continue;

    const totalTokens = nonNegative(row.aggregate.totalTokens);
    const costUsd = nonNegative(row.aggregate.effectiveCostUsd);
    if (totalTokens <= 0 && costUsd <= 0) continue;

    activeProviders.add(providerKind);
    let providerMap = byDayMap.get(row.day);
    if (providerMap === undefined) {
      providerMap = new Map();
      byDayMap.set(row.day, providerMap);
    }
    const existing = providerMap.get(providerKind);
    if (existing !== undefined) {
      existing.totalTokens = safeAddFinite(existing.totalTokens, totalTokens);
      existing.costUsd = safeAddFinite(existing.costUsd, costUsd);
    } else {
      providerMap.set(providerKind, { totalTokens, costUsd });
    }
  }

  const observedDays = [...byDayMap.keys()].sort();
  const latestObserved = observedDays[observedDays.length - 1];
  const buildRolling = (count: number): string[] => {
    const initialEnd =
      latestObserved !== undefined && latestObserved > todayDay ? latestObserved : todayDay;
    const candidate = buildContiguousDaysEndingAt(initialEnd, count);
    if (
      latestObserved !== undefined &&
      candidate.length > 0 &&
      latestObserved < (candidate[0] ?? "")
    ) {
      return buildContiguousDaysEndingAt(latestObserved, count);
    }
    return candidate;
  };

  let days: string[];
  if (range === "today") {
    days = [byDayMap.has(todayDay) ? todayDay : (latestObserved ?? todayDay)];
  } else if (range === "7d") {
    days = buildRolling(7);
  } else if (range === "30d") {
    days = buildRolling(30);
  } else if (range === "90d") {
    days = buildRolling(90);
  } else {
    const first = observedDays[0];
    const last = latestObserved;
    if (first === undefined || last === undefined) {
      days = [];
    } else if (observedDays.length === 1) {
      days = observedDays;
    } else {
      const filled = buildSpanDays(first, last);
      days = filled.length > 0 ? filled : observedDays;
    }
  }

  const daily: DailyTotals[] = days.map((day) => {
    const providerMap =
      byDayMap.get(day) ?? new Map<UsageProviderKind, { costUsd: number; totalTokens: number }>();
    let totalTokens = 0;
    let costUsd = 0;
    for (const entry of providerMap.values()) {
      totalTokens = safeAddFinite(totalTokens, entry.totalTokens);
      costUsd = safeAddFinite(costUsd, entry.costUsd);
    }
    return {
      day,
      totalTokens,
      costUsd,
      byProvider: providerMap,
    };
  });

  const providers = PROVIDER_ORDER.filter(
    (kind) => !hiddenProviders.has(kind) && activeProviders.has(kind),
  );

  return { providers, days, daily };
}
