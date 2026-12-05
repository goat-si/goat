import type { ScheduledTaskSchedule } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { webT } from "../../i18n/index.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import {
  MIN_ROUTINE_INTERVAL_MS,
  normalizeWeekdays,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type UpdateRoutineInput,
} from "./types.ts";

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asCommandPayload(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function parseLastRunStatus(value: unknown): RoutineLastRunStatus {
  if (value === "running" || value === "succeeded" || value === "failed" || value === "never") {
    return value;
  }
  return "never";
}

function parseNotificationPolicy(value: unknown): RoutineNotificationPolicy {
  if (value === "all_runs" || value === "failed_runs_only" || value === "important_updates") {
    return value;
  }
  return "important_updates";
}

function parseCreatorKind(value: unknown): RoutineCreatorKind {
  if (value === "agent") return "agent";
  if (isRecord(value) && value.kind === "agent") return "agent";
  return "user";
}

function parseSchedule(raw: unknown, taskRaw: Record<string, unknown>): RoutineSchedule | null {
  if (!isRecord(raw)) return null;
  if (raw.type === "interval") {
    const everyMs = typeof raw.everyMs === "number" && Number.isFinite(raw.everyMs)
      ? Math.max(MIN_ROUTINE_INTERVAL_MS, Math.round(raw.everyMs))
      : MIN_ROUTINE_INTERVAL_MS;
    return { type: "interval", everyMs };
  }
  if (raw.type === "fixed_time") {
    const timeOfDay = typeof raw.timeOfDay === "string" ? validateTimeOfDay(raw.timeOfDay) : null;
    if (!timeOfDay) return null;
    const rawDays = Array.isArray(raw.weekdays)
      ? raw.weekdays.filter((item): item is number => typeof item === "number")
      : undefined;
    const weekdays = normalizeWeekdays(rawDays);
    return {
      type: "fixed_time",
      timeOfDay,
      ...(weekdays ? { weekdays } : {}),
    };
  }
  if (raw.type === "webhook") {
    const sigObj = isRecord(raw.signature) ? raw.signature : null;
    const signatureSet =
      taskRaw.webhookSignature === "set" ||
      sigObj?.secretSet === true ||
      raw.signatureSet === true;
    const signatureHeader = asString(sigObj?.header) ?? asString(raw.signatureHeader);
    const webhookUrl = asString(taskRaw.webhookUrl) ?? asString(raw.webhookUrl);
    const webhookUrlUnavailableReason =
      asString(taskRaw.webhookUrlUnavailableReason) ?? asString(raw.webhookUrlUnavailableReason);
    return {
      type: "webhook",
      signatureSet,
      ...(signatureHeader ? { signatureHeader } : {}),
      ...(webhookUrl ? { webhookUrl } : {}),
      ...(webhookUrlUnavailableReason ? { webhookUrlUnavailableReason } : {}),
    };
  }
  return null;
}

function toWireSchedule(schedule: RoutineSchedule): ScheduledTaskSchedule {
  if (schedule.type === "interval") {
    return {
      type: "interval",
      everyMs: Math.max(MIN_ROUTINE_INTERVAL_MS, Math.round(schedule.everyMs)),
    };
  }
  if (schedule.type === "fixed_time") {
    const weekdays = normalizeWeekdays(schedule.weekdays);
    return {
      type: "fixed_time",
      timeOfDay: schedule.timeOfDay,
      ...(weekdays ? { weekdays } : {}),
    };
  }
  const signatureHeader = asString(schedule.signatureHeader);
  return {
    type: "webhook",
    ...(signatureHeader
      ? {
          signature: {
            header: signatureHeader,
            secretSet: Boolean(schedule.signatureSet),
          },
        }
      : {}),
  };
}

function parseRoutineEntry(raw: unknown, hostTimeZone?: string | null): RoutineEntry | null {
  if (!isRecord(raw)) return null;
  const id = asString(raw.scheduledTaskId) ?? asString(raw.id);
  const prompt = asString(raw.prompt);
  const title = asString(raw.title) ?? prompt;
  const schedule = parseSchedule(raw.schedule, raw);
  if (!id || !title || !prompt || !schedule) return null;

  const lastRunRecord = isRecord(raw.lastRun) ? raw.lastRun : null;
  const lastRunThreadId =
    asString(raw.lastRunThreadId) ?? asString(lastRunRecord?.threadId);
  const lastRunAt =
    asString(raw.lastRunAt) ??
    asString(lastRunRecord?.completedAt) ??
    asString(lastRunRecord?.dispatchedAt) ??
    asString(lastRunRecord?.requestedAt);
  const lastRunError =
    asString(raw.lastRunError) ?? asString(lastRunRecord?.error);

  const createdByActor = isRecord(raw.createdBy) ? raw.createdBy : null;
  const createdBy = parseCreatorKind(raw.createdBy);
  const createdByThreadId =
    asString(raw.createdByThreadId) ??
    asString(createdByActor?.threadId) ??
    (createdBy === "agent" ? asString(raw.boundThreadId) ?? asString(raw.threadId) : null);
  const createdByThreadTitle =
    asString(raw.createdByThreadTitle) ?? asString(createdByActor?.threadTitle);

  const hours = isRecord(raw.activeHours) ? raw.activeHours : null;
  const start = asString(hours?.start);
  const end = asString(hours?.end);
  const timezone = asString(hours?.timezone);
  const lastIsMissed = lastRunRecord?.status === "missed" || lastRunRecord?.dispatchStatus === "missed";
  const latestDispatch = lastIsMissed ? 0 : Date.parse(asString(lastRunRecord?.requestedAt) ?? asString(raw.lastRunAt) ?? "") || 0;
  const missed = schedule.type === "fixed_time" && Array.isArray(raw.recentRuns)
    ? raw.recentRuns.flatMap((run) => {
        if (!isRecord(run) || (run.status !== "missed" && run.dispatchStatus !== "missed")) return [];
        const at = asString(run.requestedAt);
        const timestamp = at ? Date.parse(at) : NaN;
        return at && Number.isFinite(timestamp) && timestamp > latestDispatch ? [{ at, timestamp }] : [];
      }).sort((a, b) => b.timestamp - a.timestamp)
    : [];
  const scheduleRaw = isRecord(raw.schedule) ? raw.schedule : null;
  return {
    routineMode: asString(raw.routineMode),
    ...(start && end ? { activeHours: { start, end, ...(timezone ? { timezone } : {}) } } : {}),
    missedAt: missed[0]?.at ?? null,
    missedCount: missed.length,
    timeZone: timezone ?? asString(scheduleRaw?.timeZone) ?? asString(scheduleRaw?.timezone) ?? hostTimeZone ?? null,
    id,
    title,
    prompt,
    enabled: raw.enabled !== false,
    schedule,
    nextRunAt: asString(raw.nextRunAt),
    lastRunAt,
    lastRunStatus: lastIsMissed ? "never" : parseLastRunStatus(raw.lastRunStatus),
    lastRunError,
    lastRunThreadId,
    ...(typeof raw.runCount === "number" ? { runCount: raw.runCount } : {}),
    notificationPolicy: parseNotificationPolicy(raw.notificationPolicy),
    projectTitle: asString(raw.projectTitle),
    createdBy,
    createdByThreadId,
    createdByThreadTitle,
    createdAt: asString(raw.createdAt) ?? new Date(0).toISOString(),
    boundThreadId: asString(raw.boundThreadId)?.trim() ?? null,
  };
}

function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    code === "unsupported_command" ||
    code === "not_available" ||
    code === "unimplemented" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "unimplemented" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message) ||
    /unknown variant/i.test(message)
  );
}

function isDisconnectedResult(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  return (
    code === "not_connected" ||
    code === "disconnected" ||
    reason === "not_connected" ||
    reason === "disconnected"
  );
}

export type RoutinesHostAvailability = "disconnected" | "available" | "unavailable";

/**
 * Probes scheduled-task command availability directly via `list_scheduled_tasks`.
 * Live hosts implement scheduled-task WS commands unconditionally without advertising a
 * separate `host_status` capability bit, while older or restricted hosts reject the frame
 * with an explicit unsupported/bad_frame error.
 */
async function probeHostRoutinesSupport(client: HostClient): Promise<RoutinesHostAvailability> {
  if (client.getSnapshot().connection !== "open") {
    return "disconnected";
  }
  try {
    const result = await sendRoutineCommand(client, { type: "list_scheduled_tasks" });
    if (!result.ok) {
      if (isDisconnectedResult(result)) return "disconnected";
      if (isUnsupportedCommand(result)) return "unavailable";
      return "unavailable";
    }
    const valueRecord = asCommandPayload(result.value);
    return valueRecord && Array.isArray(valueRecord.scheduledTasks) ? "available" : "unavailable";
  } catch {
    return client.getSnapshot().connection === "open" ? "unavailable" : "disconnected";
  }
}

export async function probeRoutinesHostAvailability(
  client: HostClient | null,
): Promise<RoutinesHostAvailability> {
  if (!client || client.getSnapshot().connection !== "open") {
    return "disconnected";
  }
  return probeHostRoutinesSupport(client);
}

function mutationErrorCode(
  result: CommandResult,
): "invalid_request" | "not_found" | "unavailable" | "error" {
  if (isDisconnectedResult(result) || isUnsupportedCommand(result)) return "unavailable";
  if (result.error?.code === "invalid_request") return "invalid_request";
  if (result.error?.code === "not_found") return "not_found";
  return "error";
}

function sendRoutineCommand(
  client: HostClient,
  payload: CommandBody,
): Promise<CommandResult> {
  return client.command(payload);
}

/**
 * Host-backed RoutinesStorePort adapter.
 * Dispatches scheduled-task WS commands directly when connected and maps disconnected,
 * unsupported-command, and malformed-payload responses cleanly to explicit store states.
 */
export function createHostRoutinesStore(client: HostClient | null): RoutinesStorePort {
  return {
    async listRoutines(): Promise<RoutinesListResult> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, kind: "disconnected" };
      }
      const result = await sendRoutineCommand(client, { type: "list_scheduled_tasks" });
      if (!result.ok) {
        if (isDisconnectedResult(result)) return { ok: false, kind: "disconnected" };
        if (isUnsupportedCommand(result)) {
          return {
            ok: false,
            kind: "unavailable",
            ...(result.error?.message ? { message: result.error.message } : {}),
          };
        }
        return {
          ok: false,
          kind: "error",
          ...(result.error?.message ? { message: result.error.message } : {}),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const rawTasks = valueRecord && Array.isArray(valueRecord.scheduledTasks)
        ? valueRecord.scheduledTasks
        : null;
      if (!rawTasks) {
        return { ok: false, kind: "unavailable" };
      }
      const timeZone = valueRecord ? asString(valueRecord.timeZone) : null;
      const routines: RoutineEntry[] = [];
      for (const item of rawTasks) {
        const parsed = parseRoutineEntry(item, timeZone);
        if (parsed) routines.push(parsed);
      }
      return { ok: true, routines, ...(timeZone ? { timeZone } : {}) };
    },

    async createRoutine(input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const boundThreadId = asString(input.boundThreadId)?.trim() ?? null;
      const result = await sendRoutineCommand(client, {
        type: "create_scheduled_task",
        title: input.title,
        prompt: input.prompt,
        enabled: input.enabled,
        schedule: toWireSchedule(input.schedule),
        notificationPolicy: input.notificationPolicy,
        // A bot's routine posts every run into the bot's own chat (freshSession stays off: the WS host refuses it).
        ...(boundThreadId ? { boundThreadId } : {}),
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.error.createFailed"),
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseRoutineEntry(valueRecord.scheduledTask) : null;
      if (!parsed) {
        return { ok: false, message: webT("settings.routines.error.unexpectedPayload"), code: "error" };
      }
      return { ok: true, routine: parsed };
    },

    async updateRoutine(
      id: string,
      input: UpdateRoutineInput,
    ): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const boundThreadId =
        input.boundThreadId === undefined ? undefined : (asString(input.boundThreadId)?.trim() ?? null);
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        // Present-nullable on the wire: a thread id binds, null unbinds, absent keeps the stored binding.
        ...(boundThreadId !== undefined ? { boundThreadId } : {}),
        ...(input.notificationPolicy ? { notificationPolicy: input.notificationPolicy } : {}),
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.error.updateFailed"),
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseRoutineEntry(valueRecord.scheduledTask) : null;
      return parsed ? { ok: true, routine: parsed } : { ok: true };
    },

    async setRoutineEnabled(
      id: string,
      enabled: boolean,
    ): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        enabled,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.error.updateFailed"),
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseRoutineEntry(valueRecord.scheduledTask) : null;
      return parsed ? { ok: true, routine: parsed } : { ok: true };
    },

    async runRoutineNow(id: string): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "run_scheduled_task",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.error.startFailed"),
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const runRecord =
        valueRecord && isRecord(valueRecord.scheduledTaskRun)
          ? valueRecord.scheduledTaskRun
          : null;
      const rawTask = runRecord?.task ?? valueRecord?.scheduledTask;
      const parsed = rawTask !== undefined ? parseRoutineEntry(rawTask) : null;
      if (!parsed) return { ok: true };
      const runThreadId = asString(runRecord?.threadId);
      const routine =
        parsed.lastRunThreadId === null && runThreadId !== null
          ? { ...parsed, lastRunThreadId: runThreadId }
          : parsed;
      return { ok: true, routine };
    },

    async deleteRoutine(id: string): Promise<RoutinesMutationResult> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "delete_scheduled_task",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.error.deleteFailed"),
          code: mutationErrorCode(result),
        };
      }
      return { ok: true };
    },
  };
}
