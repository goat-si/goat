import type { ScheduledTask } from "@goat2/contracts";
import { scheduleTimeZoneLabel } from "@goat2/client-runtime/scheduledTasks";
import { presentMemoryRunAccess } from "@goat2/client-runtime/memory-presentation";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

function memoryAccessLevelLabel(level: "none" | "read" | "read_write", gt: SafeGTFn): string {
  switch (level) {
    case "none":
      return gt("None");
    case "read":
      return gt("Read only");
    case "read_write":
      return gt("Read and write");
  }
}

function memoryAccessReasonLabel(
  reason:
    | "policy_unready"
    | "environment_off"
    | "legacy_none"
    | "ceiling"
    | "read_only_destination"
    | "dispatch_scope",
  gt: SafeGTFn,
): string {
  switch (reason) {
    case "policy_unready":
      return gt("Policy is not ready");
    case "environment_off":
      return gt("Agent memory access is off");
    case "legacy_none":
      return gt("No saved access");
    case "ceiling":
      return gt("Within the saved limit");
    case "read_only_destination":
      return gt("Destination allows reading only");
    case "dispatch_scope":
      return gt("Limited by dispatch permissions");
  }
}

export function scheduledMemoryAccess(
  input: Parameters<typeof presentMemoryRunAccess>[0],
  gt: SafeGTFn = fallbackTranslate,
) {
  const view = presentMemoryRunAccess(input);
  if (input.memoryGrantCeiling === undefined && view.effectiveAccess === "unknown") return null;
  if (view.effectiveAccess === "unknown") return view.savedCeilingLabel;
  const level = memoryAccessLevelLabel(view.effectiveAccess, gt);
  if (view.effectiveReason) {
    const reason = memoryAccessReasonLabel(view.effectiveReason, gt);
    return gt("{saved} · Allowed now: {level} ({reason})", {
      saved: view.savedCeilingLabel,
      level,
      reason,
    });
  }
  return gt("{saved} · Allowed now: {level}", {
    saved: view.savedCeilingLabel,
    level,
  });
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

type IntervalUnit = "week" | "day" | "hour" | "minute" | "second" | "millisecond";

function everySingleUnitLabel(unit: IntervalUnit, gt: SafeGTFn): string {
  switch (unit) {
    case "week":
      return gt("Every week");
    case "day":
      return gt("Every day");
    case "hour":
      return gt("Every hour");
    case "minute":
      return gt("Every minute");
    case "second":
      return gt("Every second");
    case "millisecond":
      return gt("Every millisecond");
  }
}

function intervalUnitCountLabel(unit: IntervalUnit, count: number, gt: SafeGTFn): string {
  switch (unit) {
    case "week":
      return gt("{count, plural, one {# week} other {# weeks}}", { count });
    case "day":
      return gt("{count, plural, one {# day} other {# days}}", { count });
    case "hour":
      return gt("{count, plural, one {# hour} other {# hours}}", { count });
    case "minute":
      return gt("{count, plural, one {# minute} other {# minutes}}", { count });
    case "second":
      return gt("{count, plural, one {# second} other {# seconds}}", { count });
    case "millisecond":
      return gt("{count, plural, one {# millisecond} other {# milliseconds}}", { count });
  }
}

export function formatScheduledTaskInterval(
  everyMs: number,
  gt: SafeGTFn = fallbackTranslate,
): string {
  const units: ReadonlyArray<readonly [number, IntervalUnit]> = [
    [7 * DAY, "week"],
    [DAY, "day"],
    [HOUR, "hour"],
    [MINUTE, "minute"],
    [1_000, "second"],
    [1, "millisecond"],
  ];
  let remaining = everyMs;
  const parts: string[] = [];
  for (const [size, unit] of units) {
    const count = Math.floor(remaining / size);
    if (count === 0) continue;
    if (count === 1 && remaining === everyMs && remaining === size)
      return everySingleUnitLabel(unit, gt);
    parts.push(intervalUnitCountLabel(unit, count, gt));
    remaining %= size;
  }
  return gt("Every {duration}", { duration: parts.join(" ") });
}

function localCalendarDay(date: Date): number {
  // Compare calendar days, not 24-hour spans: DST days can have 23 or 25 hours.
  return Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / DAY;
}

export function formatNextScheduledTaskRun(
  nextRunAt: string,
  now: number,
  gt: SafeGTFn = fallbackTranslate,
  locale?: string,
): string {
  const next = new Date(nextRunAt);
  const current = new Date(now);
  const remaining = next.getTime() - now;
  if (!Number.isFinite(remaining)) return gt("Next run unavailable");
  if (remaining <= 0) return gt("Next run due");

  const days = localCalendarDay(next) - localCalendarDay(current);
  if (days === 0) {
    if (remaining < MINUTE) return gt("Next run in less than a minute");
    if (remaining < HOUR) {
      const count = Math.round(remaining / MINUTE);
      return gt("{count, plural, one {Next run in # minute} other {Next run in # minutes}}", {
        count,
      });
    }
    const count = Math.round(remaining / HOUR);
    return gt("{count, plural, one {Next run in # hour} other {Next run in # hours}}", {
      count,
    });
  }

  const locales = locale ? [locale] : [];
  const time = next.toLocaleTimeString(locales, { hour: "numeric", minute: "2-digit" });
  if (days === 1) return gt("Next run tomorrow at {time}", { time });
  if (days <= 7) {
    const weekday = next.toLocaleDateString(locales, { weekday: "long" });
    return gt("Next run next {weekday} at {time}", { weekday, time });
  }
  const date = next.toLocaleDateString(locales, {
    month: "short",
    day: "numeric",
    ...(next.getFullYear() !== current.getFullYear() ? { year: "numeric" as const } : {}),
  });
  return gt("Next run {date} at {time}", { date, time });
}

export const DAYS = [
  { index: 1, label: "Mon" },
  { index: 2, label: "Tue" },
  { index: 3, label: "Wed" },
  { index: 4, label: "Thu" },
  { index: 5, label: "Fri" },
  { index: 6, label: "Sat" },
  { index: 0, label: "Sun" },
] as const;

export function localizedDayLabel(index: number, gt: SafeGTFn = fallbackTranslate): string {
  switch (index) {
    case 1:
      return gt("Mon");
    case 2:
      return gt("Tue");
    case 3:
      return gt("Wed");
    case 4:
      return gt("Thu");
    case 5:
      return gt("Fri");
    case 6:
      return gt("Sat");
    case 0:
      return gt("Sun");
    default:
      return "";
  }
}

export function describeSchedule(
  task: ScheduledTask,
  timeZone?: string,
  gt: SafeGTFn = fallbackTranslate,
  locale?: string,
): string {
  if (task.schedule.type === "webhook") return gt("On webhook");
  if (task.schedule.type === "interval") return formatScheduledTaskInterval(task.schedule.everyMs, gt);
  const days = task.schedule.weekdays?.length
    ? repeatLabel(task.schedule.weekdays, gt)
    : gt("Every day");
  const zone = scheduleTimeZoneLabel(timeZone, task.nextRunAt);
  const time = formatTime(task.schedule.timeOfDay, locale);
  return zone === undefined
    ? gt("{days} at {time}", { days, time })
    : gt("{days} at {time} {zone}", { days, time, zone });
}

// A stored wall time names no date or zone, so format it in UTC where nothing can shift it.
export function formatTime(value: string, locale?: string): string {
  const [hours, minutes] = value.split(":").map(Number);
  if (!Number.isInteger(hours) || !Number.isInteger(minutes)) return value;
  return new Date(Date.UTC(2000, 0, 1, hours ?? 9, minutes ?? 0)).toLocaleTimeString(
    locale ? [locale] : [],
    {
      hour: "numeric",
      minute: "2-digit",
      timeZone: "UTC",
    },
  );
}

export function timePickerValue(value: string): Date {
  const [hours, minutes] = value.split(":").map(Number);
  // Native pickers read local hours, and 2000-01-01 has no DST change in any zone, unlike today.
  const time = new Date(2000, 0, 1);
  time.setHours(
    Number.isInteger(hours) ? (hours ?? 9) : 9,
    Number.isInteger(minutes) ? (minutes ?? 0) : 0,
    0,
    0,
  );
  return time;
}

export function repeatLabel(
  weekdays: ReadonlyArray<number>,
  gt: SafeGTFn = fallbackTranslate,
): string {
  const days = new Set(weekdays);
  if (days.size === 7) return gt("Every day");
  if (days.size === 5 && [1, 2, 3, 4, 5].every((day) => days.has(day))) return gt("Weekdays");
  return (
    DAYS.filter((day) => days.has(day.index))
      .map((day) => localizedDayLabel(day.index, gt))
      .join(", ") || gt("Choose days")
  );
}
