import { UsageDay, type UsageSummaryInput } from "@goat2/contracts";
import { makeWindow } from "@goat2/shared/usageFormat";

/** The ranges Tokens & cost offers, as on the web page: today by hour, then 7 and 30 days and everything. */
export type UsageRange = "1d" | "7d" | "30d" | "all";

export const USAGE_RANGES: readonly UsageRange[] = ["1d", "7d", "30d", "all"];

/** "All" asks for everything: no agent history predates this day. */
export const ALL_TIME_SINCE_DAY = UsageDay.make("2000-01-01");

const RANGE_DAYS: Record<Exclude<UsageRange, "1d" | "all">, number> = { "7d": 7, "30d": 30 };

/** The ranges that can open on the contribution calendar. */
export function heatmapRangeOf(range: UsageRange): "30d" | "all" | null {
  return range === "30d" || range === "all" ? range : null;
}

/**
 * The summary window of a range. 1D is today from local midnight by hour, so a server that buckets by hour answers
 * with today's hours; the other ranges are whole days ending today.
 */
export function usageRangeWindow(range: UsageRange, now: Date = new Date()): UsageSummaryInput {
  if (range === "all") return { ...makeWindow(1, now, "day"), sinceDay: ALL_TIME_SINCE_DAY };
  if (range !== "1d") return makeWindow(RANGE_DAYS[range], now, "day");
  const today = makeWindow(1, now, "day");
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const untilMs = Math.floor(now.getTime() / 60_000) * 60_000;
  return {
    sinceDay: UsageDay.make(today.untilDay),
    untilDay: today.untilDay,
    timeZone: today.timeZone,
    resolution: "hour",
    sinceTime: midnight.toISOString(),
    untilTime: new Date(Math.max(untilMs, midnight.getTime() + 60_000)).toISOString(),
  };
}
