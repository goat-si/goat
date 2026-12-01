import type { WebLocale } from "../../i18n/index.ts";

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

const WEEKDAY_SHORT_EN = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] as const;
const WEEKDAY_SHORT_KO = ["일", "월", "화", "수", "목", "금", "토"] as const;

export function getWeekdayLabels(locale: WebLocale): readonly string[] {
  return locale === "ko" ? WEEKDAY_SHORT_KO : WEEKDAY_SHORT_EN;
}

export function formatRoutineSchedule(schedule: RoutineSchedule, locale: WebLocale): string {
  if (schedule.type === "interval") {
    const totalMinutes = Math.max(1, Math.round(schedule.everyMs / 60_000));
    if (totalMinutes % (60 * 24) === 0) {
      const days = totalMinutes / (60 * 24);
      if (locale === "ko") return `${days}일마다`;
      return days === 1 ? "Every day" : `Every ${days} days`;
    }
    if (totalMinutes % 60 === 0) {
      const hours = totalMinutes / 60;
      if (locale === "ko") return `${hours}시간마다`;
      return hours === 1 ? "Every hour" : `Every ${hours} hr`;
    }
    return locale === "ko" ? `${totalMinutes}분마다` : `Every ${totalMinutes} min`;
  }

  if (schedule.type === "fixed_time") {
    const days = normalizeWeekdays(schedule.weekdays);
    if (!days) {
      return locale === "ko" ? `매일 ${schedule.timeOfDay}` : `Daily at ${schedule.timeOfDay}`;
    }
    const isWeekdays =
      days.length === 5 && days[0] === 1 && days[1] === 2 && days[2] === 3 && days[3] === 4 && days[4] === 5;
    if (isWeekdays) {
      return locale === "ko" ? `평일 ${schedule.timeOfDay}` : `Weekdays at ${schedule.timeOfDay}`;
    }
    const labels = getWeekdayLabels(locale);
    const dayText = days.map((d) => labels[d] ?? String(d)).join(", ");
    return locale === "ko" ? `${dayText} ${schedule.timeOfDay}` : `${dayText} at ${schedule.timeOfDay}`;
  }

  return locale === "ko" ? "웹훅" : "Webhook";
}

export function formatRoutineTimestamp(iso: string | null | undefined, locale: WebLocale): string {
  if (!iso) return locale === "ko" ? "기록 없음" : "Never";
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  try {
    return new Intl.DateTimeFormat(locale === "ko" ? "ko-KR" : "en-US", {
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
