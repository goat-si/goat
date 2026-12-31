import type { AppEventCatalogItem } from "@goat2/contracts-rs";
import { buildAppEventSchedule, emptyAppEventTriggerValue, type AppEventTriggerValue } from "./AppEventTriggerForm.tsx";
import type { RoutinesCopy } from "./copy.ts";
import { loadRoutinesGlobalSettings } from "./globalSettings.ts";
import type { RoutineStarterTemplate } from "./starterTemplates.ts";
import { editableWebhookFilter, isSignedWebhookPreset, isValidStandardWebhooksSecret } from "./webhookHostCodec.ts";
import {
  getWebhookPreset, inferWebhookPreset, MAX_WEBHOOK_FILTER_ROWS, parseWebhookFilterDraftRows, webhookFilterDrafts,
  type WebhookFilterDraft, type WebhookPresetId, type WebhookSignatureEncoding,
} from "./webhookPresets.ts";
import {
  allowedNotificationPolicies, MIN_ROUTINE_INTERVAL_MS, normalizeWeekdays, validateTimeOfDay,
  type RoutineBotOption, type RoutineComputerStatus, type RoutineEntry, type RoutineNotificationPolicy, type RoutineSchedule,
  type RoutineScheduleType, type UpdateRoutineInput,
} from "./types.ts";

export interface RoutineFormComputer {
  readonly nodeId: string;
  readonly name: string;
  readonly isLocal: boolean;
  readonly bots: readonly RoutineBotOption[];
}

/** A policy the chosen owner can use: with no bot, Important updates (which posts into a chat) becomes every run. */
export function policyFor(policy: RoutineNotificationPolicy, boundThreadId: string | null): RoutineNotificationPolicy {
  return allowedNotificationPolicies(boundThreadId).includes(policy) ? policy : "all_runs";
}

/** Everything typed or chosen in the form except the signing secret. */
export interface RoutineForm {
  /** The computer the draft is for, kept with its name: a draft never moves to another computer by itself. */
  readonly computer: { readonly nodeId: string; readonly name: string; readonly isLocal: boolean } | null;
  readonly botThreadId: string | null;
  readonly title: string;
  readonly prompt: string;
  readonly scheduleType: RoutineScheduleType;
  readonly intervalMinutes: string;
  readonly timeOfDay: string;
  readonly weekdays: readonly number[];
  readonly webhookPreset: WebhookPresetId;
  readonly webhookHeader: string;
  readonly webhookPrefix: string;
  readonly webhookEncoding: WebhookSignatureEncoding;
  readonly webhookFilters: readonly WebhookFilterDraft[];
  readonly appEventValue: AppEventTriggerValue;
  readonly gateScript: string;
  readonly gateTimeoutSeconds: string;
  readonly notificationPolicy: RoutineNotificationPolicy;
}

export const draftComputer = (computer: RoutineFormComputer | undefined): RoutineForm["computer"] =>
  computer ? { nodeId: computer.nodeId, name: computer.name, isLocal: computer.isLocal } : null;

export function botsForRoutine(
  routine: RoutineEntry, computers: readonly RoutineComputerStatus[], localBots: readonly RoutineBotOption[],
): readonly RoutineBotOption[] {
  const owner = routine.computer;
  if (!owner || owner.isLocal) return localBots;
  return computers.find((item) => item.computer.nodeId === owner.nodeId)?.bots ?? [];
}

export function initialRoutineForm(
  computers: readonly RoutineFormComputer[], bot: string | null, template: RoutineStarterTemplate | null, editing?: RoutineEntry,
): RoutineForm {
  const defaults = loadRoutinesGlobalSettings();
  const schedule = editing?.schedule;
  const fixed = schedule?.type === "fixed_time" ? schedule : template;
  const hook = schedule?.type === "webhook" ? schedule : null;
  const event = schedule?.type === "app_event" ? schedule : null;
  return {
    computer: draftComputer(computers.find((item) => item.isLocal) ?? computers[0]),
    botThreadId: editing ? editing.boundThreadId : bot,
    title: editing?.title ?? template?.title ?? "",
    prompt: editing?.prompt ?? template?.prompt ?? "",
    scheduleType: schedule?.type ?? template?.scheduleType ?? defaults.defaultScheduleType,
    intervalMinutes: String(schedule?.type === "interval" ? schedule.everyMs / 60_000 : defaults.defaultIntervalMinutes),
    timeOfDay: fixed?.timeOfDay ?? defaults.defaultTimeOfDay,
    weekdays: fixed?.weekdays ?? [],
    webhookPreset: hook ? inferWebhookPreset(hook) : "simple_url",
    webhookHeader: hook?.signatureHeader ?? "X-Signature-256",
    webhookPrefix: hook ? hook.signaturePrefix ?? "" : "sha256=",
    webhookEncoding: hook?.signatureEncoding ?? "hex",
    webhookFilters: webhookFilterDrafts(hook?.filters?.filter(editableWebhookFilter)),
    appEventValue: event ? {
      provider: event.provider, connection: null, config: event.config, eventType: event.eventType,
      coalesceWindowSeconds: event.coalesceWindowSeconds ?? 0, sameConversation: event.sameConversation,
    } : emptyAppEventTriggerValue(),
    gateScript: editing?.gateScript ?? "",
    gateTimeoutSeconds: String((editing?.gateTimeoutMs ?? 15_000) / 1000),
    notificationPolicy: editing?.notificationPolicy ?? policyFor(template?.notificationPolicy ?? defaults.defaultNotificationPolicy, bot),
  };
}

export function routineChanges(
  original: RoutineForm,
  fields: Required<Omit<UpdateRoutineInput, "schedule">>,
  schedule: RoutineSchedule | null,
): UpdateRoutineInput {
  const { title, prompt, boundThreadId, notificationPolicy, gateScript, gateTimeoutMs } = fields;
  const timeoutChanged = gateScript ? gateTimeoutMs !== Math.round(Number(original.gateTimeoutSeconds) * 1000) : !!original.gateScript;
  return {
    ...(title !== original.title ? { title } : {}),
    ...(prompt !== original.prompt ? { prompt } : {}),
    ...(boundThreadId !== original.botThreadId ? { boundThreadId } : {}),
    ...(notificationPolicy !== original.notificationPolicy ? { notificationPolicy } : {}),
    ...(gateScript !== (original.gateScript || null) ? { gateScript } : {}),
    ...(timeoutChanged ? { gateTimeoutMs } : {}),
    ...(schedule ? { schedule } : {}),
  };
}

function triggerChanged(form: RoutineForm, start: RoutineForm): boolean {
  if (form.scheduleType !== start.scheduleType) return true;
  switch (form.scheduleType) {
    case "interval": return form.intervalMinutes !== start.intervalMinutes;
    case "fixed_time": return form.timeOfDay !== start.timeOfDay ||
      normalizeWeekdays(form.weekdays)?.join() !== normalizeWeekdays(start.weekdays)?.join();
    case "app_event": return form.appEventValue !== start.appEventValue;
    case "webhook": return form.webhookPreset !== start.webhookPreset || form.webhookFilters !== start.webhookFilters ||
      form.webhookHeader !== start.webhookHeader || form.webhookPrefix !== start.webhookPrefix || form.webhookEncoding !== start.webhookEncoding;
  }
}

export function routineTrigger(
  form: RoutineForm, start: RoutineForm, previous: RoutineSchedule | undefined, webhookSecret: string,
  appEventCatalog: readonly AppEventCatalogItem[], copy: RoutinesCopy,
) {
  let schedule: RoutineSchedule | null = null;
  let nextScheduleError: string | null = null;
  const { scheduleType, intervalMinutes, timeOfDay, weekdays, appEventValue } = form;
  if (previous && !triggerChanged(form, start)) {
    return { schedule: null, nextScheduleError, nextSecretError: null, nextFilterError: null };
  }

  if (scheduleType === "interval") {
    const parsedMinutes = Number(intervalMinutes.trim());
    if (!Number.isSafeInteger(parsedMinutes) || !Number.isSafeInteger(parsedMinutes * 60_000) || parsedMinutes < 1) {
      nextScheduleError = copy.intervalInvalidError;
    } else {
      schedule = {
        type: "interval",
        everyMs: Math.max(MIN_ROUTINE_INTERVAL_MS, parsedMinutes * 60_000),
      };
    }
  } else if (scheduleType === "fixed_time") {
    const normalizedTime = validateTimeOfDay(timeOfDay);
    if (!normalizedTime) {
      nextScheduleError = copy.timeInvalidError;
    } else {
      const normalizedDays = normalizeWeekdays(weekdays);
      schedule = {
        type: "fixed_time",
        timeOfDay: normalizedTime,
        ...(normalizedDays ? { weekdays: normalizedDays } : {}),
      };
    }
  } else if (scheduleType === "app_event") {
    // Only a connection the host lists now: the kept one can be gone.
    const chosen = appEventValue.connection;
    const connection = appEventCatalog.find((item) => item.connectionId === chosen?.connectionId && item.provider === chosen.provider) ?? null;
    const result = buildAppEventSchedule({ ...appEventValue, connection }, previous?.type === "app_event" ? previous : undefined);
    if (result.ok) schedule = result.schedule;
    else nextScheduleError = copy.appEvent.errors[result.errorKey];
  } else {
    return webhookTrigger(form, start, previous, webhookSecret, copy);
  }
  return { schedule, nextScheduleError, nextSecretError: null, nextFilterError: null };
}

function webhookTrigger(
  form: RoutineForm, start: RoutineForm, previous: RoutineSchedule | undefined, webhookSecret: string, copy: RoutinesCopy,
) {
  const { webhookPreset: preset, webhookHeader, webhookPrefix, webhookEncoding, webhookFilters } = form;
  const original = previous?.type === "webhook" ? previous : null;
  const keepSignature = original && preset === start.webhookPreset;
  const config = getWebhookPreset(preset);
  const secret = webhookSecret.trim();
  let nextSecretError: string | null = null;
  let nextFilterError: string | null = null;
  if (!keepSignature && isSignedWebhookPreset(preset)) {
    if (!secret) nextSecretError = copy.webhook.signingSecretRequiredError;
    else if (preset === "standard_webhooks" && !isValidStandardWebhooksSecret(secret)) {
      nextSecretError = copy.webhook.signingSecretBase64Error;
    }
  }
  const parsed = parseWebhookFilterDraftRows(webhookFilters);
  if (!parsed.ok) {
    switch (parsed.reason) {
      case "limit": nextFilterError = copy.webhook.filterErrorLimit(MAX_WEBHOOK_FILTER_ROWS); break;
      case "path": nextFilterError = copy.webhook.filterErrorPath(parsed.rowIndex + 1); break;
      case "in_values": nextFilterError = copy.webhook.filterErrorInValues(parsed.rowIndex + 1); break;
      case "value": nextFilterError = copy.webhook.filterErrorValue(parsed.rowIndex + 1); break;
    }
  }
  const custom = preset === "custom_hmac";
  const header = custom ? webhookHeader.trim() : config.defaultHeader;
  const prefix = custom ? webhookPrefix : config.defaultPrefix;
  const encoding = custom ? webhookEncoding : config.defaultEncoding;
  const nextScheduleError = custom && !header ? copy.webhook.customHeaderRequiredError : null;
  let schedule: RoutineSchedule | null = null;
  if (parsed.ok && !nextSecretError && !nextScheduleError) {
    const preserved = original?.filters?.filter((filter) => !editableWebhookFilter(filter)) ?? [];
    const filters = [...preserved, ...parsed.filters];
    if (filters.length > MAX_WEBHOOK_FILTER_ROWS) {
      return { schedule, nextScheduleError, nextSecretError, nextFilterError: copy.webhook.filterErrorLimit(MAX_WEBHOOK_FILTER_ROWS) };
    }
    const signature = keepSignature ? {
      signatureSet: Boolean(original.signatureSet),
      ...(original.signatureRequired !== undefined ? { signatureRequired: original.signatureRequired } : {}),
      signatureHeader: custom ? header : original.signatureHeader ?? header,
      signaturePrefix: custom ? prefix : original.signaturePrefix ?? null,
      signatureEncoding: custom ? encoding : original.signatureEncoding ?? null,
    } : {
      signatureSet: config.requiresSignature,
      ...(header ? { signatureHeader: header } : {}),
      ...(prefix ? { signaturePrefix: prefix } : {}),
      ...(encoding ? { signatureEncoding: encoding } : {}),
      ...(config.timestampHeader ? { timestampHeader: config.timestampHeader } : {}),
      ...(isSignedWebhookPreset(preset) ? { secret } : {}),
    };
    // Never put a previously revealed token, URL or signing key back on the wire.
    schedule = {
      type: "webhook", preset, scheme: config.scheme, ...signature,
      ...(original?.maxDeliveryAgeMinutes != null ? { maxDeliveryAgeMinutes: original.maxDeliveryAgeMinutes } : {}),
      ...(original?.allowChecksWithoutPullRequest != null ? { allowChecksWithoutPullRequest: original.allowChecksWithoutPullRequest } : {}),
      ...(filters.length || original?.filters?.length ? { filters } : {}),
    };
  }
  return { schedule, nextScheduleError, nextSecretError, nextFilterError };
}
