import type { ScheduledTaskSchedule } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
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

function parseRoutineEntry(raw: unknown): RoutineEntry | null {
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

  return {
    id,
    title,
    prompt,
    enabled: raw.enabled !== false,
    schedule,
    nextRunAt: asString(raw.nextRunAt),
    lastRunAt,
    lastRunStatus: parseLastRunStatus(raw.lastRunStatus),
    lastRunError,
    lastRunThreadId,
    ...(typeof raw.runCount === "number" ? { runCount: raw.runCount } : {}),
    notificationPolicy: parseNotificationPolicy(raw.notificationPolicy),
    projectTitle: asString(raw.projectTitle),
    createdBy,
    createdByThreadId,
    createdByThreadTitle,
    createdAt: asString(raw.createdAt) ?? new Date(0).toISOString(),
  };
}

const CAPABILITY_PROBE_TIMEOUT_MS = 1_200;

function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message)
  );
}

function isDisconnectedResult(result: CommandResult): boolean {
  const reason = result.error?.reason ?? "";
  return reason === "not_connected" || reason === "disconnected";
}

/**
 * Capability gate: scheduled-task WS commands are enabled only when the connected host
 * advertises `scheduledTasks: true` or `routines: true` in `host_status`. Hosts that only
 * expose `schedule.*` on the agent MCP surface degrade cleanly without receiving unsupported
 * WS frames.
 */
function probeHostRoutinesSupport(client: HostClient): Promise<boolean> {
  const maybeWatch = (
    client as unknown as {
      watchHostStatus?: (cb: (status: Record<string, unknown> | null) => void) => () => void;
    }
  ).watchHostStatus;
  if (typeof maybeWatch !== "function") {
    return Promise.resolve(true);
  }
  return new Promise<boolean>((resolve) => {
    let settled = false;
    let unsubscribe: (() => void) | null = null;
    const finish = (supported: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (unsubscribe) {
        const stop = unsubscribe;
        unsubscribe = null;
        stop();
      }
      resolve(supported);
    };
    const timer = setTimeout(() => finish(false), CAPABILITY_PROBE_TIMEOUT_MS);
    try {
      unsubscribe = maybeWatch.call(client, (status) => {
        if (status === null) return;
        finish(status.scheduledTasks === true || status.routines === true);
      });
      if (settled && unsubscribe) {
        const stop = unsubscribe;
        unsubscribe = null;
        stop();
      }
    } catch {
      finish(false);
    }
  });
}

export type RoutinesHostAvailability = "disconnected" | "available" | "unavailable";

export async function probeRoutinesHostAvailability(
  client: HostClient | null,
): Promise<RoutinesHostAvailability> {
  if (!client || client.getSnapshot().connection !== "open") {
    return "disconnected";
  }
  const supported = await probeHostRoutinesSupport(client);
  return supported ? "available" : "unavailable";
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
 * Probes host_status capability before sending scheduled-task WS commands so hosts
 * that only expose schedule tools via MCP degrade cleanly to an explicit unavailable
 * state without dispatching unsupported WS frames or hanging.
 */
export function createHostRoutinesStore(client: HostClient | null): RoutinesStorePort {
  return {
    async listRoutines(): Promise<RoutinesListResult> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, kind: "disconnected" };
      }
      if (!(await probeHostRoutinesSupport(client))) {
        return { ok: false, kind: "unavailable" };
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
      const routines: RoutineEntry[] = [];
      for (const item of rawTasks) {
        const parsed = parseRoutineEntry(item);
        if (parsed) routines.push(parsed);
      }
      const timeZone = valueRecord ? asString(valueRecord.timeZone) : null;
      return { ok: true, routines, ...(timeZone ? { timeZone } : {}) };
    },

    async createRoutine(input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: "Not connected to the host.", code: "unavailable" };
      }
      if (!(await probeHostRoutinesSupport(client))) {
        return {
          ok: false,
          message: "Scheduled tasks are unavailable over WebSocket on this host.",
          code: "unavailable",
        };
      }
      const result = await sendRoutineCommand(client, {
        type: "create_scheduled_task",
        title: input.title,
        prompt: input.prompt,
        enabled: input.enabled,
        schedule: toWireSchedule(input.schedule),
        notificationPolicy: input.notificationPolicy,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? "Could not create routine.",
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseRoutineEntry(valueRecord.scheduledTask) : null;
      if (!parsed) {
        return { ok: false, message: "Host returned an unexpected routine payload.", code: "error" };
      }
      return { ok: true, routine: parsed };
    },

    async setRoutineEnabled(
      id: string,
      enabled: boolean,
    ): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: "Not connected to the host.", code: "unavailable" };
      }
      if (!(await probeHostRoutinesSupport(client))) {
        return {
          ok: false,
          message: "Scheduled tasks are unavailable over WebSocket on this host.",
          code: "unavailable",
        };
      }
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        enabled,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? "Could not update routine.",
          code: mutationErrorCode(result),
        };
      }
      const valueRecord = asCommandPayload(result.value);
      const parsed = valueRecord ? parseRoutineEntry(valueRecord.scheduledTask) : null;
      return parsed ? { ok: true, routine: parsed } : { ok: true };
    },

    async runRoutineNow(id: string): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: "Not connected to the host.", code: "unavailable" };
      }
      if (!(await probeHostRoutinesSupport(client))) {
        return {
          ok: false,
          message: "Scheduled tasks are unavailable over WebSocket on this host.",
          code: "unavailable",
        };
      }
      const result = await sendRoutineCommand(client, {
        type: "run_scheduled_task",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? "Could not start routine.",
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
        return { ok: false, message: "Not connected to the host.", code: "unavailable" };
      }
      if (!(await probeHostRoutinesSupport(client))) {
        return {
          ok: false,
          message: "Scheduled tasks are unavailable over WebSocket on this host.",
          code: "unavailable",
        };
      }
      const result = await sendRoutineCommand(client, {
        type: "delete_scheduled_task",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? "Could not delete routine.",
          code: mutationErrorCode(result),
        };
      }
      return { ok: true };
    },
  };
}
