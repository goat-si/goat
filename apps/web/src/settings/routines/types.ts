import "../../i18n/groups/settingsRoutines.ts";
import type { GateScriptTest, ScheduledTaskSchedule } from "@goat2/contracts-rs";
import { t, type WebLocale } from "../../i18n/index.ts";
import type {
  WebhookCapturedSample,
  WebhookDeliveryRecord,
  WebhookFilterValue,
  WebhookPresetId,
  WebhookSecretRotateResult,
  WebhookSignatureEncoding,
  WebhookTestEventResult,
  WebhookVerificationScheme,
} from "./webhookPresets.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";
import type { SettingsScopeMachine } from "../settingsScopeContext.ts";

/** A computer whose routines this page can show (#7636). */
export type RoutineComputer = SettingsScopeMachine;

/** One computer of a list: its bots, and why its routines are missing when they could not be read. */
export interface RoutineComputerStatus {
  readonly computer: RoutineComputer;
  /** The bots a routine there can belong to; null for this computer, whose bots the page already has. */
  readonly bots: readonly RoutineBotOption[] | null;
  readonly problem: string | null;
}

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

export interface RoutineWebhookDedupe {
  readonly replayKey?: string;
  readonly coalesceKey?: string;
  readonly coalesceWindowSeconds?: number;
}

export interface RoutineWebhookSchedule {
  readonly type: "webhook";
  readonly preset?: WebhookPresetId | null;
  readonly scheme?: WebhookVerificationScheme | null;
  readonly signatureSet?: boolean;
  readonly signatureRequired?: boolean;
  readonly signatureSecretRef?: string | null;
  readonly signatureHeader?: string | null;
  readonly signaturePrefix?: string | null;
  readonly signatureEncoding?: WebhookSignatureEncoding | null;
  readonly timestampHeader?: string | null;
  readonly webhookUrl?: string | null;
  /** The host's own path (/v1/hooks/...) when it reported no full address. */
  readonly webhookPath?: string | null;
  readonly webhookUrlUnavailableReason?: string | null;
  readonly secretPreview?: string | null;
  readonly secret?: string | null;
  readonly bearerToken?: string | null;
  readonly maxDeliveryAgeMinutes?: number | null;
  readonly dedupe?: RoutineWebhookDedupe | null;
  readonly allowChecksWithoutPullRequest?: boolean;
  readonly filters?: readonly WebhookFilterValue[];
  readonly captureMode?: boolean;
  readonly capturedSample?: WebhookCapturedSample | null;
}

export type RoutineAppEventSchedule = Extract<ScheduledTaskSchedule, { type: "app_event" }>;

export type RoutineSchedule =
  | RoutineIntervalSchedule
  | RoutineFixedTimeSchedule
  | RoutineWebhookSchedule
  | RoutineAppEventSchedule;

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
  /**
   * The thread every run posts into (ScheduledTaskView.boundThreadId), or null when each run starts a new thread.
   * A bot owns a routine when this is its sessionThreadId (GOAT 1 botRoutines.ts: task.threadId === botThreadId).
   */
  readonly boundThreadId: string | null;
  /** When the routine starts (RFC 3339); before that only a manual run starts it. Null or absent without a start. */
  readonly startsAt?: string | null;
  /** When the routine ends (RFC 3339); the host then turns it off. Null or absent without an end. */
  readonly expiresAt?: string | null;
  /** Optional 0-token shell pre-check command run before waking the agent. */
  readonly gateScript?: string | null;
  /** Optional timeout (ms, 100..=120_000) for the pre-check command. */
  readonly gateTimeoutMs?: number | null;
  /** The computer it runs on, when the page shows more than this one. */
  readonly computer?: RoutineComputer;
}

export interface CreateRoutineInput {
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: RoutineSchedule;
  readonly notificationPolicy: RoutineNotificationPolicy;
  readonly projectTitle?: string | null;
  /** The computer to make it on (its node id); this computer when omitted. */
  readonly computerId?: string;
  /** The bot chat (sessionThreadId) runs post into; null or omitted starts a new thread per run. */
  readonly boundThreadId?: string | null;
  /** Optional 0-token shell pre-check command. */
  readonly gateScript?: string | null;
  /** Optional timeout (ms, 100..=120_000) for the pre-check command. */
  readonly gateTimeoutMs?: number | null;
}

/** A partial update; an omitted field keeps its stored value. */
export interface UpdateRoutineInput {
  /** A thread id binds the routine to that chat; null unbinds it (update_scheduled_task present_nullable). */
  readonly boundThreadId?: string | null;
  readonly notificationPolicy?: RoutineNotificationPolicy;
  /** Present-nullable pre-check command: string sets/replaces, null clears, omitted preserves. */
  readonly gateScript?: string | null;
  /** Present-nullable pre-check timeout (ms): number sets/replaces, null resets to default, omitted preserves. */
  readonly gateTimeoutMs?: number | null;
}

/** A bot a routine can belong to: its runs post into the bot's own chat. */
export interface RoutineBotOption {
  readonly botId: string;
  readonly name: string;
  /** The bot's sessionThreadId. */
  readonly threadId: string;
}

export type RoutinesListResult =
  | {
      readonly ok: true;
      readonly routines: readonly RoutineEntry[];
      readonly timeZone?: string | null;
      readonly computers?: readonly RoutineComputerStatus[];
    }
  | {
      readonly ok: false;
      readonly kind: "unavailable" | "disconnected" | "error";
      readonly message?: string;
    };

export interface GateScriptTestInput {
  readonly gateScript: string;
  readonly gateTimeoutMs: number | null;
}

export type RoutinesMutationResult<T = void> =
  | { readonly ok: true; readonly routine?: T }
  | {
      readonly ok: false;
      readonly message: string;
      readonly code?: "invalid_request" | "not_found" | "unavailable" | "error";
    };

export type WebhookDeliveriesListResult =
  | { readonly ok: true; readonly deliveries: readonly WebhookDeliveryRecord[] }
  | {
      readonly ok: false;
      readonly message: string;
      readonly code?: "invalid_request" | "not_found" | "unavailable" | "error";
    };

export interface RoutinesStorePort {
  listRoutines(): Promise<RoutinesListResult>;
  createRoutine(input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>>;
  updateRoutine(id: string, input: UpdateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>>;
  setRoutineEnabled(id: string, enabled: boolean): Promise<RoutinesMutationResult<RoutineEntry>>;
  runRoutineNow(id: string): Promise<RoutinesMutationResult<RoutineEntry>>;
  deleteRoutine(id: string): Promise<RoutinesMutationResult>;
  /** Runs the pre-check once without running the routine. */
  testGateScript?(id: string, input: GateScriptTestInput): Promise<RoutinesMutationResult<GateScriptTest>>;
  rotateWebhookSecret?(id: string): Promise<RoutinesMutationResult<WebhookSecretRotateResult>>;
  replaceWebhookSigningSecret?(
    id: string,
    secret: string,
    schedule: RoutineWebhookSchedule,
  ): Promise<RoutinesMutationResult<RoutineEntry>>;
  setWebhookCaptureMode?(
    id: string,
    captureMode: boolean,
    schedule?: RoutineWebhookSchedule,
  ): Promise<RoutinesMutationResult<RoutineEntry>>;
  sendWebhookTestEvent?(id: string): Promise<RoutinesMutationResult<WebhookTestEventResult>>;
  listWebhookDeliveries?(id: string, limit?: number): Promise<WebhookDeliveriesListResult>;
  getWebhookDelivery?(
    id: string,
    deliveryId: string,
  ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  replayWebhookDelivery?(
    id: string,
    deliveryId: string,
  ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
}

/**
 * The policies a routine may use: "important_updates" posts into a chat, so the host refuses it on a routine with no
 * bound thread (scheduled_tasks/runner.rs create_task and update_task).
 */
export function allowedNotificationPolicies(boundThreadId: string | null): readonly RoutineNotificationPolicy[] {
  return boundThreadId ? ["important_updates", "all_runs", "failed_runs_only"] : ["all_runs", "failed_runs_only"];
}

export interface RoutineBotChoice {
  /** The bound thread id; "" stands for no bot (a new thread per run). */
  readonly value: string;
  readonly label: string;
}

/**
 * The owner picker's options: every active bot, then "Another thread" when the routine is bound to a thread that is no
 * bot's chat (an agent's own cron), then no bot.
 */
export function routineBotChoices(
  bots: readonly RoutineBotOption[],
  current: string | null,
  labels: { readonly none: string; readonly otherThread: string },
): RoutineBotChoice[] {
  const choices: RoutineBotChoice[] = bots.map((bot) => ({ value: bot.threadId, label: bot.name }));
  if (current && !bots.some((bot) => bot.threadId === current)) choices.push({ value: current, label: labels.otherThread });
  choices.push({ value: "", label: labels.none });
  return choices;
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

  if (schedule.type === "app_event") {
    const provider = t(`settings.routines.appEvent.providers.${schedule.provider}`, undefined, locale);
    return t("settings.routines.schedule.appEvent", { provider, eventType: schedule.eventType }, locale);
  }
  return t("settings.routines.schedule.webhook", undefined, locale);
}

export function formatRoutineTimestamp(iso: string | null | undefined, locale: WebLocale): string {
  if (!iso) return t("settings.routines.never", undefined, locale);
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  try {
    return uiDateTimeFormat({
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    }, locale).format(parsed);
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
