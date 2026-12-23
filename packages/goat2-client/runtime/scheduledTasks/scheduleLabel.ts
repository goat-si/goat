// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/projections.rs
import { scheduleTimeZoneLabel } from "@goat2/client/scheduled-task-time-zone";
import type { ScheduledTaskSchedule } from "@goat2/contracts";

export const WEEKDAY_LABELS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] as const;

export function scheduleLabel(
  schedule: ScheduledTaskSchedule,
  timeZone?: string,
  runAt?: string | null,
  formatTime: (value: string) => string = (value) => value,
  labels?: {
    readonly webhook: string;
    readonly minutes: (count: number) => string;
    readonly seconds: (count: number) => string;
    readonly daily: string;
    readonly weekdays: string;
    readonly locale: string;
    readonly at: (days: string, time: string) => string;
  },
): string {
  if (schedule.type === "webhook") return labels?.webhook ?? "On webhook";
  if (schedule.type === "interval") {
    const minutes = schedule.everyMs / 60_000;
    if (Number.isInteger(minutes)) return labels?.minutes(minutes) ?? `Every ${minutes} min`;
    const seconds = Math.round(schedule.everyMs / 1000);
    return labels?.seconds(seconds) ?? `Every ${seconds} sec`;
  }
  const weekdays = schedule.weekdays ?? [];
  const weekday = labels
    ? new Intl.DateTimeFormat(labels.locale, { weekday: "short", timeZone: "UTC" })
    : null;
  const days =
    weekdays.length === 0
      ? (labels?.daily ?? "Daily")
      : weekdays.length === 5 && weekdays.every((day) => day >= 1 && day <= 5)
        ? (labels?.weekdays ?? "Weekdays")
        : labels && weekday
          ? listWeekdays(
              labels.locale,
              weekdays.map((day) => weekday.format(Date.UTC(2023, 0, 1 + day))),
            )
          : weekdays.map((day) => WEEKDAY_LABELS[day]).join(", ");
  const zone = scheduleTimeZoneLabel(timeZone, runAt, labels?.locale);
  const time = [formatTime(schedule.timeOfDay), zone].filter(Boolean).join(" ");
  return labels?.at(days, time) ?? `${days} at ${time}`;
}

/** Hermes (the phone) has no Intl.ListFormat; there the names are joined with commas. */
function listWeekdays(locale: string, names: ReadonlyArray<string>): string {
  return typeof Intl.ListFormat === "function"
    ? new Intl.ListFormat(locale, { type: "unit", style: "short" }).format(names)
    : names.join(", ");
}

/** Label for a positive delay until an upcoming run, such as "in 3h". */
export function formatTimeUntil(diffMs: number): string {
  const minutes = Math.ceil(diffMs / 60_000);
  if (minutes < 2) return "in under a minute";
  if (minutes < 60) return `in ${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `in ${hours}h`;
  return `in ${Math.round(hours / 24)}d`;
}
