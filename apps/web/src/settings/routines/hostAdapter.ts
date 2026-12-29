import "../../i18n/groups/settingsRoutines.ts";
import type {
  GateScriptTest,
  ScheduledTaskSchedule,
  ScheduledTaskWebhookDelivery,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { webT } from "../../i18n/index.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import {
  MIN_ROUTINE_INTERVAL_MS,
  normalizeWeekdays,
  validateTimeOfDay,
  type CreateRoutineInput,
  type GateScriptTestInput,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineWebhookSchedule,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type UpdateRoutineInput,
  type WebhookDeliveriesListResult,
} from "./types.ts";
import {
  buildReplacementSigningSecretSchedule,
  capturedSampleFromDelivery,
  extractUrlTokenFromHookEndpoint,
  hasMismatchedWebhookTaskId,
  parseWebhookDedupe,
  parseWebhookEncoding,
  parseWebhookFilters,
  parseWebhookScheme,
  presetFromWebhookAuth,
  resolveWebhookUrl,
  toWireWebhookSchedule,
} from "./webhookHostCodec.ts";
import {
  hasExplicitFailureSignal,
  inferWebhookPreset,
  isOwnerWebhookDeliveryId,
  parseWebhookCapturedSample,
  parseWebhookDeliveriesPayload,
  parseWebhookDeliveryRecord,
  parseWebhookReplayPayload,
  parseWebhookSecretRotatePayload,
  parseWebhookTestEventPayload,
  type WebhookDeliveryRecord,
  type WebhookSecretRotateResult,
  type WebhookTestEventResult,
} from "./webhookPresets.ts";
import { isRecord } from "~/lib/records.ts";
import { isUnsupportedCommand, isDisconnectedResult } from "~/host/commandResultKinds.ts";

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
  if (raw.type === "app_event") {
    if (!asString(raw.provider) || !asString(raw.connectionId) || !asString(raw.eventType) || !isRecord(raw.config) || typeof raw.sameConversation !== "boolean") return null;
    return raw as unknown as Extract<ScheduledTaskSchedule, { type: "app_event" }>;
  }
  if (raw.type === "webhook") {
    const sigObj = isRecord(raw.signature) ? raw.signature : null;
    const signatureSet =
      taskRaw.webhookSignature === "set" ||
      sigObj?.secretSet === true ||
      raw.signatureSet === true;
    const signatureRequired =
      typeof sigObj?.required === "boolean" ? sigObj.required : undefined;
    const signatureSecretRef =
      asString(sigObj?.secretRef) ??
      asString(taskRaw.webhookSignatureSecretRef) ??
      asString(raw.signatureSecretRef);
    const signatureHeader = asString(sigObj?.header) ?? asString(raw.signatureHeader);
    const signaturePrefix =
      typeof sigObj?.prefix === "string" && sigObj.prefix.length > 0
        ? sigObj.prefix
        : typeof raw.signaturePrefix === "string" && raw.signaturePrefix.length > 0
          ? raw.signaturePrefix
          : null;
    const signatureEncoding =
      parseWebhookEncoding(sigObj?.encoding) ?? parseWebhookEncoding(raw.signatureEncoding);
    const timestampHeader =
      asString(sigObj?.timestampHeader) ??
      asString(raw.timestampHeader) ??
      asString(raw.timestamp_header);
    const scheme =
      parseWebhookScheme(taskRaw.webhookAuth) ??
      parseWebhookScheme(raw.scheme) ??
      parseWebhookScheme(sigObj?.scheme) ??
      parseWebhookScheme(taskRaw.webhookScheme);
    const authPreset = presetFromWebhookAuth(taskRaw.webhookAuth);
    const rawPreset =
      asString(raw.preset) ?? asString(taskRaw.webhookPreset) ?? authPreset;
    const rawWebhookPath = asString(taskRaw.webhookPath) ?? asString(raw.webhookPath);
    const reportedWebhookUrl = asString(taskRaw.webhookUrl) ?? asString(raw.webhookUrl);
    const webhookUrl = resolveWebhookUrl(reportedWebhookUrl, rawWebhookPath);
    const webhookUrlUnavailableReason =
      asString(taskRaw.webhookUrlUnavailableReason) ?? asString(raw.webhookUrlUnavailableReason);
    const secretPreview =
      asString(taskRaw.webhookSecretPreview) ??
      asString(taskRaw.webhook_secret_preview) ??
      asString(raw.secretPreview) ??
      asString(raw.secret_preview);
    const secret =
      asString(taskRaw.webhookSecret) ??
      asString(taskRaw.webhook_secret) ??
      asString(raw.secret);
    const isUrlTokenAuth =
      taskRaw.webhookAuth === "url_token" ||
      (scheme === "BearerOrPathSecret" && !signatureSet);
    const extractedUrlToken = isUrlTokenAuth
      ? extractUrlTokenFromHookEndpoint(rawWebhookPath ?? webhookUrl)
      : null;
    const bearerToken =
      asString(taskRaw.webhookBearerToken) ??
      asString(taskRaw.webhook_bearer_token) ??
      asString(taskRaw.webhookToken) ??
      asString(taskRaw.webhook_token) ??
      asString(raw.bearerToken) ??
      asString(raw.bearer_token) ??
      extractedUrlToken;
    const maxDeliveryAgeMinutes =
      typeof raw.maxDeliveryAgeMinutes === "number" && Number.isFinite(raw.maxDeliveryAgeMinutes)
        ? raw.maxDeliveryAgeMinutes
        : undefined;
    const dedupe = parseWebhookDedupe(raw.dedupe);
    const allowChecksWithoutPullRequest =
      typeof raw.allowChecksWithoutPullRequest === "boolean"
        ? raw.allowChecksWithoutPullRequest
        : undefined;
    const filters = parseWebhookFilters(raw.filters);
    const captureModeRaw =
      raw.captureMode ?? raw.capture_mode ?? taskRaw.captureMode ?? taskRaw.capture_mode;
    const captureMode = typeof captureModeRaw === "boolean" ? captureModeRaw : undefined;
    const capturedSample = parseWebhookCapturedSample(
      raw.capturedSample ??
        raw.captured_sample ??
        taskRaw.capturedSample ??
        taskRaw.captured_sample ??
        taskRaw.lastCapturedPayload ??
        taskRaw.last_captured_payload,
    );
    const hasExtendedPresetSignal =
      rawPreset !== null ||
      scheme !== null ||
      signaturePrefix !== null ||
      signatureEncoding !== null ||
      timestampHeader !== null;
    const preset = hasExtendedPresetSignal
      ? inferWebhookPreset({
          preset: rawPreset,
          scheme,
          signatureSet,
          signatureHeader,
          signaturePrefix,
          signatureEncoding,
          timestampHeader,
        })
      : undefined;
    return {
      type: "webhook",
      signatureSet,
      ...(preset ? { preset } : {}),
      ...(scheme ? { scheme } : {}),
      ...(signatureRequired !== undefined ? { signatureRequired } : {}),
      ...(signatureSecretRef ? { signatureSecretRef } : {}),
      ...(signatureHeader ? { signatureHeader } : {}),
      ...(signaturePrefix ? { signaturePrefix } : {}),
      ...(signatureEncoding ? { signatureEncoding } : {}),
      ...(timestampHeader ? { timestampHeader } : {}),
      ...(webhookUrl ? { webhookUrl } : {}),
      ...(rawWebhookPath && !reportedWebhookUrl ? { webhookPath: rawWebhookPath } : {}),
      ...(webhookUrlUnavailableReason ? { webhookUrlUnavailableReason } : {}),
      ...(secretPreview ? { secretPreview } : {}),
      ...(secret ? { secret } : {}),
      ...(bearerToken ? { bearerToken } : {}),
      ...(maxDeliveryAgeMinutes !== undefined ? { maxDeliveryAgeMinutes } : {}),
      ...(dedupe ? { dedupe } : {}),
      ...(allowChecksWithoutPullRequest !== undefined ? { allowChecksWithoutPullRequest } : {}),
      ...(filters ? { filters } : {}),
      ...(captureMode !== undefined ? { captureMode } : {}),
      ...(capturedSample ? { capturedSample } : {}),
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
  if (schedule.type === "app_event") return schedule;
  return toWireWebhookSchedule(schedule);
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
    boundThreadId: asString(raw.boundThreadId)?.trim() ?? null,
    ...(asString(raw.startsAt) ? { startsAt: asString(raw.startsAt) } : {}),
    ...(asString(raw.expiresAt) ? { expiresAt: asString(raw.expiresAt) } : {}),
    gateScript: asString(raw.gateScript),
    gateTimeoutMs:
      typeof raw.gateTimeoutMs === "number" && Number.isFinite(raw.gateTimeoutMs)
        ? Math.round(raw.gateTimeoutMs)
        : null,
  };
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

async function fetchWebhookDeliveryDetail(
  client: HostClient,
  scheduledTaskId: string,
  deliveryId: string,
): Promise<{ readonly raw: ScheduledTaskWebhookDelivery; readonly parsed: WebhookDeliveryRecord } | null> {
  const detailResult = await sendRoutineCommand(client, {
    type: "list_webhook_deliveries",
    scheduledTaskId,
    deliveryId,
  });
  if (!detailResult.ok || !Array.isArray(detailResult.value?.webhookDeliveries)) return null;
  const rows = detailResult.value.webhookDeliveries;
  const matched = rows.find((row) => row.id === deliveryId && row.taskId === scheduledTaskId);
  if (!matched) return null;
  const parsed = parseWebhookDeliveryRecord(matched);
  return parsed ? { raw: matched, parsed } : null;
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
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const boundThreadId = asString(input.boundThreadId)?.trim() ?? null;
      const gateScript = asString(input.gateScript)?.trim() ?? null;
      const gateTimeoutMs =
        typeof input.gateTimeoutMs === "number" && Number.isFinite(input.gateTimeoutMs)
          ? Math.round(input.gateTimeoutMs)
          : undefined;
      const result = await sendRoutineCommand(client, {
        type: "create_scheduled_task",
        title: input.title,
        prompt: input.prompt,
        enabled: input.enabled,
        schedule: toWireSchedule(input.schedule),
        notificationPolicy: input.notificationPolicy,
        // A bot's routine posts every run into the bot's own chat and keeps its session (no freshSession sent).
        ...(boundThreadId ? { boundThreadId } : {}),
        ...(gateScript ? { gateScript } : {}),
        ...(gateScript && gateTimeoutMs !== undefined ? { gateTimeoutMs } : {}),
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
      const gateScript =
        input.gateScript === undefined ? undefined : (asString(input.gateScript)?.trim() ?? null);
      const gateTimeoutMs =
        input.gateTimeoutMs === undefined
          ? undefined
          : input.gateTimeoutMs === null
            ? null
            : Number.isFinite(input.gateTimeoutMs)
              ? Math.round(input.gateTimeoutMs)
              : undefined;
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        // Present-nullable on the wire: a thread id binds, null unbinds, absent keeps the stored binding.
        ...(boundThreadId !== undefined ? { boundThreadId } : {}),
        ...(input.notificationPolicy ? { notificationPolicy: input.notificationPolicy } : {}),
        ...(gateScript !== undefined ? { gateScript } : {}),
        ...(gateTimeoutMs !== undefined ? { gateTimeoutMs } : {}),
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

    async rotateWebhookSecret(
      id: string,
    ): Promise<RoutinesMutationResult<WebhookSecretRotateResult>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "rotate_webhook_token",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.rotateError"),
          code: mutationErrorCode(result),
        };
      }
      if (
        hasMismatchedWebhookTaskId(result.value, id) ||
        hasExplicitFailureSignal(result.value)
      ) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.rotateError"),
          code: "error",
        };
      }
      const view = result.value?.scheduledTask;
      if (view !== undefined) {
        const updated = parseRoutineEntry(view);
        if (!updated || updated.id !== id || updated.schedule.type !== "webhook") {
          return {
            ok: false,
            message: webT("settings.routines.webhook.rotateError"),
            code: "error",
          };
        }
        const rotated: WebhookSecretRotateResult = {
          secretPreview: updated.schedule.secretPreview ?? null,
          secret: updated.schedule.secret ?? null,
          bearerToken: updated.schedule.bearerToken ?? null,
          webhookUrl: updated.schedule.webhookUrl ?? null,
          rotatedAt: null,
        };
        const confirmed =
          rotated.webhookUrl !== null ||
          rotated.bearerToken !== null ||
          rotated.secret !== null ||
          rotated.secretPreview !== null;
        if (!confirmed) {
          return {
            ok: false,
            message: webT("settings.routines.webhook.rotateError"),
            code: "error",
          };
        }
        return { ok: true, routine: rotated };
      }
      const parsed = parseWebhookSecretRotatePayload(result.value);
      const confirmed =
        parsed.secret !== null ||
        parsed.secretPreview !== null ||
        parsed.bearerToken !== null ||
        parsed.webhookUrl !== null ||
        parsed.rotatedAt !== null;
      if (!confirmed) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.rotateError"),
          code: "error",
        };
      }
      return { ok: true, routine: parsed };
    },

    async replaceWebhookSigningSecret(
      id: string,
      secret: string,
      schedule: RoutineWebhookSchedule,
    ): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const built = buildReplacementSigningSecretSchedule(schedule, secret);
      if (!built.ok) {
        const message =
          built.reason === "required"
            ? webT("settings.routines.webhook.signingSecretRequiredError")
            : built.reason === "base64"
              ? webT("settings.routines.webhook.signingSecretBase64Error")
              : webT("settings.routines.webhook.replaceSecretError");
        return { ok: false, message, code: "invalid_request" };
      }
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        schedule: built.wireSchedule,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.replaceSecretError"),
          code: mutationErrorCode(result),
        };
      }
      const view = result.value?.scheduledTask;
      if (!view) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.replaceSecretError"),
          code: "error",
        };
      }
      const parsed = parseRoutineEntry(view);
      if (
        !parsed ||
        parsed.id !== id ||
        parsed.schedule.type !== "webhook" ||
        !parsed.schedule.signatureSet
      ) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.replaceSecretError"),
          code: "error",
        };
      }
      return { ok: true, routine: parsed };
    },

    async setWebhookCaptureMode(
      id: string,
      captureMode: boolean,
      schedule?: RoutineWebhookSchedule,
    ): Promise<RoutinesMutationResult<RoutineEntry>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "update_scheduled_task",
        scheduledTaskId: id,
        schedule: toWireSchedule({ ...(schedule ?? { type: "webhook" }), captureMode }),
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.captureModeError"),
          code: mutationErrorCode(result),
        };
      }
      const view = result.value?.scheduledTask;
      if (!view) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.captureModeError"),
          code: "error",
        };
      }
      const parsed = parseRoutineEntry(view);
      if (
        !parsed ||
        parsed.id !== id ||
        parsed.schedule.type !== "webhook" ||
        parsed.schedule.captureMode !== captureMode
      ) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.captureModeError"),
          code: "error",
        };
      }
      return { ok: true, routine: parsed };
    },

    async testGateScript(
      id: string,
      input: GateScriptTestInput,
    ): Promise<RoutinesMutationResult<GateScriptTest>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await client.command({
        type: "test_gate_script",
        scheduledTaskId: id,
        gateScript: input.gateScript,
        ...(input.gateTimeoutMs === null ? {} : { gateTimeoutMs: input.gateTimeoutMs }),
        // The host's own default, and room for its answer.
      }, undefined, { timeoutMs: (input.gateTimeoutMs ?? 15_000) + 10_000 });
      const tested = result.ok ? result.value?.gateScriptTest : undefined;
      return tested
        ? { ok: true, routine: tested }
        : {
            ok: false,
            message: result.error?.message ?? webT("settings.routines.gate.testError"),
            code: mutationErrorCode(result),
          };
    },

    async sendWebhookTestEvent(
      id: string,
    ): Promise<RoutinesMutationResult<WebhookTestEventResult>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "test_webhook_task",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.testEventError"),
          code: mutationErrorCode(result),
        };
      }
      if (
        hasMismatchedWebhookTaskId(result.value, id) ||
        hasExplicitFailureSignal(result.value)
      ) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.testEventError"),
          code: "error",
        };
      }
      const deliveryId = asString(result.value?.webhookDeliveryId);
      if (deliveryId) {
        const detail = await fetchWebhookDeliveryDetail(client, id, deliveryId);
        if (detail) {
          if (!detail.parsed.ok) {
            return {
              ok: false,
              message: detail.parsed.reason ?? webT("settings.routines.webhook.testEventError"),
              code: "error",
            };
          }
          const ownerNotice =
            detail.parsed.source && detail.parsed.source !== "external"
              ? webT("settings.routines.webhook.testEventOwnerSuccess")
              : null;
          return {
            ok: true,
            routine: {
              ok: true,
              delivery: detail.parsed,
              capturedSample: capturedSampleFromDelivery(detail.raw, detail.parsed),
              message: ownerNotice,
            },
          };
        }
        return {
          ok: true,
          routine: {
            ok: true,
            delivery: null,
            capturedSample: null,
            message: isOwnerWebhookDeliveryId(deliveryId)
              ? webT("settings.routines.webhook.testEventOwnerSuccess")
              : null,
          },
        };
      }
      const parsed = parseWebhookTestEventPayload(result.value);
      if (!parsed.ok) {
        return {
          ok: false,
          message: parsed.message ?? webT("settings.routines.webhook.testEventError"),
          code: "error",
        };
      }
      return { ok: true, routine: parsed };
    },

    async listWebhookDeliveries(
      id: string,
      limit = 20,
    ): Promise<WebhookDeliveriesListResult> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "list_webhook_deliveries",
        scheduledTaskId: id,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.deliveriesError"),
          code: mutationErrorCode(result),
        };
      }
      const rows = result.value?.webhookDeliveries;
      if (!Array.isArray(rows)) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.deliveriesError"),
          code: "error",
        };
      }
      const deliveries = parseWebhookDeliveriesPayload(rows.filter((row) => row.taskId === id));
      const capped = limit > 0 ? deliveries.slice(0, limit) : deliveries;
      return { ok: true, deliveries: capped };
    },

    async getWebhookDelivery(
      id: string,
      deliveryId: string,
    ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const detail = await fetchWebhookDeliveryDetail(client, id, deliveryId);
      if (!detail) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.deliveryLoadPayloadError"),
          code: "error",
        };
      }
      return { ok: true, routine: detail.parsed };
    },

    async replayWebhookDelivery(
      id: string,
      deliveryId: string,
    ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>> {
      if (!client || client.getSnapshot().connection !== "open") {
        return { ok: false, message: webT("settings.routines.error.notConnected"), code: "unavailable" };
      }
      const result = await sendRoutineCommand(client, {
        type: "replay_webhook_delivery",
        scheduledTaskId: id,
        deliveryId,
      });
      if (!result.ok) {
        return {
          ok: false,
          message: result.error?.message ?? webT("settings.routines.webhook.deliveryReplayError"),
          code: mutationErrorCode(result),
        };
      }
      if (
        hasMismatchedWebhookTaskId(result.value, id) ||
        hasExplicitFailureSignal(result.value)
      ) {
        return {
          ok: false,
          message: webT("settings.routines.webhook.deliveryReplayError"),
          code: "error",
        };
      }
      const queuedDeliveryId = asString(result.value?.webhookDeliveryId);
      if (queuedDeliveryId) {
        const detail = await fetchWebhookDeliveryDetail(client, id, queuedDeliveryId);
        if (detail) {
          if (!detail.parsed.ok) {
            return {
              ok: false,
              message: detail.parsed.reason ?? webT("settings.routines.webhook.deliveryReplayError"),
              code: "error",
            };
          }
          return { ok: true, routine: detail.parsed };
        }
        return { ok: true };
      }
      const parsed = parseWebhookReplayPayload(result.value);
      if (!parsed.ok) {
        return {
          ok: false,
          message: parsed.message ?? webT("settings.routines.webhook.deliveryReplayError"),
          code: "error",
        };
      }
      return parsed.delivery ? { ok: true, routine: parsed.delivery } : { ok: true };
    },
  };
}
