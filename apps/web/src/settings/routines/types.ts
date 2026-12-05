import { t, type WebLocale } from "../../i18n/index.ts";

export const MIN_ROUTINE_INTERVAL_MS = 60_000;

export interface RoutineIntervalSchedule {
  readonly type: "interval";
  readonly everyMs: number;
}

export interface RoutineFixedTimeSchedule {
  readonly type: "fixed_time";
  /** Local 24-hour time formatted as HH:MM, e.g. "09:30". */
  readonly timeOfDay: string;
  /** Optional weekday numbers: 0 = Sunday .. 6 = Saturday. Omitted/empty means daily. */
  readonly weekdays?: readonly number[] | null;
}

export interface RoutineWebhookSchedule {
  readonly type: "webhook";
  readonly signatureSet?: boolean;
  readonly signatureHeader?: string | null;
  readonly webhookUrl?: string | null;
  readonly webhookUrlUnavailableReason?: string | null;
}

export type RoutineSchedule =
  | RoutineIntervalSchedule
  | RoutineFixedTimeSchedule
  | RoutineWebhookSchedule;

export type RoutineScheduleType = RoutineSchedule["type"];
export type RoutineLastRunStatus = "never" | "running" | "succeeded" | "failed";
export type RoutineNotificationPolicy = "all_runs" | "failed_runs_only" | "important_updates";
export type RoutineCreatorKind = "user" | "agent";
export type RoutineStatusFilter = "all" | "active" | "paused" | "failed";

export interface RoutineEntry {
  readonly id: string;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: RoutineSchedule;
  readonly nextRunAt: string | null;
  readonly lastRunAt: string | null;
  readonly lastRunStatus: RoutineLastRunStatus;
  readonly lastRunError: string | null;
  readonly lastRunThreadId: string | null;
  readonly runCount?: number;
  readonly notificationPolicy: RoutineNotificationPolicy;
  readonly projectTitle: string | null;
  readonly createdBy: RoutineCreatorKind;
  readonly createdByThreadId: string | null;
  readonly createdByThreadTitle: string | null;
  readonly createdAt: string;
}

export interface CreateRoutineInput {
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: RoutineSchedule;
  readonly notificationPolicy: RoutineNotificationPolicy;
  readonly projectTitle?: string | null;
}

export type RoutinesListResult =
  | { readonly ok: true; readonly routines: readonly RoutineEntry[]; readonly timeZone?: string | null }
  | {
      readonly ok: false;
      readonly kind: "unavailable" | "disconnected" | "error";
      readonly message?: string;
    };

export type RoutinesMutationResult<T = void> =
  | { readonly ok: true; readonly routine?: T }
  | {
      readonly ok: false;
      readonly message: string;
      readonly code?: "invalid_request" | "not_found" | "unavailable" | "error";
    };

export interface RoutinesStorePort {
  listRoutines(): Promise<RoutinesListResult>;
  createRoutine(input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>>;
  setRoutineEnabled(id: string, enabled: boolean): Promise<RoutinesMutationResult<RoutineEntry>>;
  runRoutineNow(id: string): Promise<RoutinesMutationResult<RoutineEntry>>;
  deleteRoutine(id: string): Promise<RoutinesMutationResult>;
}

export function validateTimeOfDay(raw: string): string | null {
  const match = /^([01]?\d|2[0-3]):([0-5]\d)$/.exec(raw.trim());
  if (!match) return null;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  if (!Number.isInteger(hour) || !Number.isInteger(minute)) return null;
  return `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
}

export function normalizeWeekdays(days: readonly number[] | null | undefined): number[] | undefined {
  if (!days || days.length === 0) return undefined;
  const unique = Array.from(new Set(days.filter((d) => Number.isInteger(d) && d >= 0 && d <= 6)));
  unique.sort((a, b) => a - b);
  return unique.length > 0 && unique.length < 7 ? unique : undefined;
}

/** Short weekday names, Sunday first (index = Date#getDay()), in the given language. */
export function getWeekdayLabels(locale: WebLocale): readonly string[] {
  const format = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  // 2023-01-01 was a Sunday.
  return [0, 1, 2, 3, 4, 5, 6].map((day) => format.format(new Date(Date.UTC(2023, 0, 1 + day))));
}

export function formatRoutineSchedule(schedule: RoutineSchedule, locale: WebLocale): string {
  if (schedule.type === "interval") {
    const totalMinutes = Math.max(1, Math.round(schedule.everyMs / 60_000));
    if (totalMinutes % (60 * 24) === 0) {
      const days = totalMinutes / (60 * 24);
      return days === 1
        ? t("settings.routines.schedule.everyDay", undefined, locale)
        : t("settings.routines.schedule.everyDays", { count: days }, locale);
    }
    if (totalMinutes % 60 === 0) {
      const hours = totalMinutes / 60;
      return hours === 1
        ? t("settings.routines.schedule.everyHour", undefined, locale)
        : t("settings.routines.schedule.everyHours", { count: hours }, locale);
    }
    return t("settings.routines.schedule.everyMinutes", { count: totalMinutes }, locale);
  }

  if (schedule.type === "fixed_time") {
    const time = schedule.timeOfDay;
    const days = normalizeWeekdays(schedule.weekdays);
    if (!days) {
      return t("settings.routines.schedule.dailyAt", { time }, locale);
    }
    const isWeekdays =
      days.length === 5 && days[0] === 1 && days[1] === 2 && days[2] === 3 && days[3] === 4 && days[4] === 5;
    if (isWeekdays) {
      return t("settings.routines.schedule.weekdaysAt", { time }, locale);
    }
    const labels = getWeekdayLabels(locale);
    const dayText = days.map((d) => labels[d] ?? String(d)).join(", ");
    return t("settings.routines.schedule.daysAt", { days: dayText, time }, locale);
  }

  return t("settings.routines.schedule.webhook", undefined, locale);
}

export function formatRoutineTimestamp(iso: string | null | undefined, locale: WebLocale): string {
  if (!iso) return t("settings.routines.never", undefined, locale);
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  try {
    return new Intl.DateTimeFormat(locale, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    }).format(parsed);
  } catch {
    return iso;
  }
}

export interface RoutineSummaryCounts {
  readonly total: number;
  readonly active: number;
  readonly paused: number;
  readonly failed: number;
}

export function summarizeRoutines(routines: readonly RoutineEntry[]): RoutineSummaryCounts {
  let active = 0;
  let paused = 0;
  let failed = 0;
  for (const routine of routines) {
    if (routine.enabled) active += 1;
    else paused += 1;
    if (routine.lastRunStatus === "failed") failed += 1;
  }
  return { total: routines.length, active, paused, failed };
}

export function filterRoutines(
  routines: readonly RoutineEntry[],
  statusFilter: RoutineStatusFilter,
  query: string,
): readonly RoutineEntry[] {
  const normalized = query.trim().toLowerCase();
  return routines.filter((routine) => {
    if (statusFilter === "active" && !routine.enabled) return false;
    if (statusFilter === "paused" && routine.enabled) return false;
    if (statusFilter === "failed" && routine.lastRunStatus !== "failed") return false;
    if (normalized.length === 0) return true;
    const haystack = [
      routine.title,
      routine.prompt,
      routine.projectTitle ?? "",
      routine.createdByThreadTitle ?? "",
      routine.schedule.type,
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(normalized);
  });
}
