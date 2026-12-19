import type {
  ScheduledTaskSchedule,
  ScheduledTaskWebhookDelivery,
  ScheduledTaskWebhookScheme,
  ScheduledTaskWebhookSignature,
} from "@goat2/contracts-rs";
import type { RoutineWebhookDedupe, RoutineWebhookSchedule } from "./types.ts";
import {
  classifyWebhookDeliverySource,
  getWebhookPreset,
  inferWebhookPreset,
  type WebhookCapturedSample,
  type WebhookDeliveryRecord,
  type WebhookFilterValue,
  type WebhookPresetId,
  type WebhookSignatureEncoding,
  type WebhookVerificationScheme,
} from "./webhookPresets.ts";

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

export function parseWebhookFilters(raw: unknown): readonly WebhookFilterValue[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const parsed: WebhookFilterValue[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const path = asString(item.path);
    const op = item.op;
    if (!path || typeof op !== "string") continue;
    if (op === "exists") {
      parsed.push({ path, op: "exists" });
    } else if (op === "in" && Array.isArray(item.value)) {
      const values = item.value.filter(
        (entry): entry is string => typeof entry === "string" && entry.trim().length > 0,
      );
      if (values.length > 0) parsed.push({ path, op: "in", value: values });
    } else if (
      (op === "equals" || op === "notEquals" || op === "startsWith") &&
      typeof item.value === "string"
    ) {
      parsed.push({ path, op, value: item.value });
    }
  }
  return parsed.length > 0 ? parsed : undefined;
}

export function parseWebhookScheme(raw: unknown): WebhookVerificationScheme | null {
  if (raw === "BearerOrPathSecret" || raw === "url_token") return "BearerOrPathSecret";
  if (raw === "StandardWebhooksSvix" || raw === "standard_webhooks") return "StandardWebhooksSvix";
  if (raw === "HmacSha256" || raw === "hmac" || raw === "github" || raw === "slack") {
    return "HmacSha256";
  }
  return null;
}

export function presetFromWebhookAuth(raw: unknown): WebhookPresetId | null {
  if (raw === "url_token") return "simple_url";
  if (raw === "github") return "github";
  if (raw === "slack") return "slack";
  if (raw === "standard_webhooks") return "standard_webhooks";
  if (raw === "hmac") return "custom_hmac";
  return null;
}

export function toWireWebhookScheme(
  schedule: RoutineWebhookSchedule,
): ScheduledTaskWebhookScheme | undefined {
  if (schedule.preset === "github") return "github";
  if (schedule.preset === "slack") return "slack";
  if (schedule.preset === "standard_webhooks" || schedule.scheme === "StandardWebhooksSvix") {
    return "standard_webhooks";
  }
  if (
    schedule.scheme === "BearerOrPathSecret" ||
    schedule.preset === "simple_url" ||
    schedule.preset === "bearer_token"
  ) {
    return undefined;
  }
  if (schedule.preset === "custom_hmac" || schedule.scheme === "HmacSha256") {
    return "hmac";
  }
  return undefined;
}

export function resolveWebhookUrl(rawUrl: string | null, rawPath: string | null): string | null {
  if (rawUrl) return rawUrl;
  if (!rawPath) return null;
  if (
    rawPath.startsWith("/") &&
    typeof window !== "undefined" &&
    typeof window.location?.origin === "string" &&
    /^https?:\/\//.test(window.location.origin)
  ) {
    return `${window.location.origin}${rawPath}`;
  }
  return rawPath;
}

/**
 * Extracts the URL token from W1-A's `/v1/hooks/<taskId>/<token>` path or URL so token-mode
 * (`url_token`) routines can offer 1-click Copy `Authorization: Bearer <token>` without ever
 * exposing an HMAC signing secret as a Bearer credential.
 */
export function extractUrlTokenFromHookEndpoint(endpoint: string | null): string | null {
  if (!endpoint) return null;
  const trimmed = endpoint.trim();
  if (trimmed.length === 0) return null;
  let pathname = trimmed;
  try {
    pathname = new URL(trimmed).pathname;
  } catch {
    pathname = trimmed.split("?")[0] ?? trimmed;
  }
  const match = /^\/v1\/hooks\/[^/]+\/([^/]+)$/.exec(pathname);
  const token = match?.[1]?.trim() ?? "";
  return token.length > 0 ? token : null;
}

export function parseWebhookEncoding(raw: unknown): WebhookSignatureEncoding | null {
  if (raw === "hex" || raw === "base64") return raw;
  return null;
}

export function parseWebhookDedupe(raw: unknown): RoutineWebhookDedupe | null {
  if (!isRecord(raw)) return null;
  const replayKey = asString(raw.replayKey);
  const coalesceKey = asString(raw.coalesceKey);
  const coalesceWindowSeconds =
    typeof raw.coalesceWindowSeconds === "number" && Number.isFinite(raw.coalesceWindowSeconds)
      ? raw.coalesceWindowSeconds
      : undefined;
  if (!replayKey && !coalesceKey && coalesceWindowSeconds === undefined) return null;
  return {
    ...(replayKey ? { replayKey } : {}),
    ...(coalesceKey ? { coalesceKey } : {}),
    ...(coalesceWindowSeconds !== undefined ? { coalesceWindowSeconds } : {}),
  };
}

export function extractEventTypeFromJson(payload: string | null | undefined): string | null {
  if (typeof payload !== "string" || payload.trim().length === 0) return null;
  try {
    const parsed: unknown = JSON.parse(payload);
    if (!isRecord(parsed)) return null;
    return asString(parsed.event_type) ?? asString(parsed.eventType) ?? asString(parsed.type);
  } catch {
    return null;
  }
}

export function capturedSampleFromDelivery(
  row: ScheduledTaskWebhookDelivery,
  parsed: WebhookDeliveryRecord,
): WebhookCapturedSample | null {
  if (parsed.status !== "captured" && row.outcome !== "captured") return null;
  const payload = row.body ?? parsed.payloadPreview ?? "";
  const source = parsed.source ?? classifyWebhookDeliverySource(parsed.deliveryId);
  return {
    receivedAt: parsed.receivedAt,
    verified: row.signatureVerified,
    source,
    reason: parsed.reason,
    eventType: parsed.eventType ?? extractEventTypeFromJson(payload),
    headers: row.headers ?? null,
    payload,
  };
}

const TASK_ID_WRAPPER_KEYS: readonly string[] = [
  "webhookSecretRotation",
  "webhook_secret_rotation",
  "webhookRotation",
  "webhook_rotation",
  "result",
  "data",
  "rotation",
  "webhook",
  "delivery",
  "delivery_record",
  "deliveryRecord",
  "task",
  "scheduledTask",
  "scheduled_task",
];

const TASK_OBJECT_KEYS: readonly string[] = ["task", "scheduledTask", "scheduled_task"];
const EXPLICIT_TASK_ID_KEYS: readonly string[] = [
  "scheduledTaskId",
  "scheduled_task_id",
  "taskId",
  "task_id",
];

function collectTaskIdsFromRecord(
  record: Record<string, unknown>,
  includeGenericId: boolean,
  out: string[],
): void {
  const keys = includeGenericId ? [...EXPLICIT_TASK_ID_KEYS, "id"] : EXPLICIT_TASK_ID_KEYS;
  for (const key of keys) {
    if (!Object.prototype.hasOwnProperty.call(record, key)) continue;
    const value = record[key];
    if (typeof value === "string") {
      out.push(value.trim());
    }
  }
}

/**
 * Returns true if any top-level or nested task identifier in a webhook extension response
 * explicitly disagrees with the requested `expectedTaskId`.
 */
export function hasMismatchedWebhookTaskId(raw: unknown, expectedTaskId: string): boolean {
  if (!isRecord(raw)) return false;
  const found: string[] = [];
  collectTaskIdsFromRecord(raw, false, found);
  for (const wrapperKey of TASK_ID_WRAPPER_KEYS) {
    const nested = raw[wrapperKey];
    if (!isRecord(nested)) continue;
    const isTaskObj = TASK_OBJECT_KEYS.includes(wrapperKey);
    collectTaskIdsFromRecord(nested, isTaskObj, found);
    for (const innerTaskKey of TASK_OBJECT_KEYS) {
      const innerTask = nested[innerTaskKey];
      if (isRecord(innerTask)) {
        collectTaskIdsFromRecord(innerTask, true, found);
      }
    }
  }
  return found.some((taskId) => taskId !== expectedTaskId);
}

/**
 * Validates Standard Webhooks / Svix secrets matching W1-A's `decode_standard_webhooks_secret`:
 * standard base64 (optionally prefixed `whsec_`) decoding to at least 1 byte.
 */
export function isValidStandardWebhooksSecret(raw: string): boolean {
  const trimmed = raw.trim();
  const encoded = trimmed.startsWith("whsec_") ? trimmed.slice("whsec_".length) : trimmed;
  if (encoded.length === 0 || encoded.length % 4 !== 0) return false;
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded)) return false;
  try {
    return atob(encoded).length > 0;
  } catch {
    return false;
  }
}

/**
 * Generates a 256-bit cryptographically random write-only signing secret in browser/client memory.
 * For `standard_webhooks`, emits `whsec_<base64>` accepted by W1-A's decoder; for HMAC presets,
 * emits `whsec_<hex>`.
 */
export function toWireWebhookSchedule(schedule: RoutineWebhookSchedule): ScheduledTaskSchedule {
  const signatureHeader = asString(schedule.signatureHeader);
  const signaturePrefix =
    typeof schedule.signaturePrefix === "string" && schedule.signaturePrefix.length > 0
      ? schedule.signaturePrefix
      : null;
  const signatureEncoding = schedule.signatureEncoding ?? null;
  const signatureSecretRef = asString(schedule.signatureSecretRef);
  const wireSecret = asString(schedule.secret);
  const wireScheme = toWireWebhookScheme(schedule);
  const filters =
    schedule.filters && schedule.filters.length > 0
      ? schedule.filters.map((filter) =>
          filter.op === "exists"
            ? { path: filter.path, op: filter.op }
            : filter.op === "in"
              ? { path: filter.path, op: filter.op, value: [...filter.value] }
              : { path: filter.path, op: filter.op, value: filter.value },
        )
      : undefined;
  const signature: ScheduledTaskWebhookSignature | undefined =
    signatureHeader && schedule.scheme !== "BearerOrPathSecret"
      ? {
          header: signatureHeader,
          ...(signaturePrefix ? { prefix: signaturePrefix } : {}),
          ...(signatureEncoding ? { encoding: signatureEncoding } : {}),
          ...(typeof schedule.signatureRequired === "boolean"
            ? { required: schedule.signatureRequired }
            : {}),
          secretSet: Boolean(schedule.signatureSet || wireSecret),
          ...(signatureSecretRef ? { secretRef: signatureSecretRef } : {}),
          ...(wireScheme ? { scheme: wireScheme } : {}),
          ...(wireSecret ? { secret: wireSecret } : {}),
        }
      : undefined;
  return {
    type: "webhook",
    ...(signature ? { signature } : {}),
    ...(typeof schedule.maxDeliveryAgeMinutes === "number"
      ? { maxDeliveryAgeMinutes: schedule.maxDeliveryAgeMinutes }
      : {}),
    ...(schedule.dedupe ? { dedupe: schedule.dedupe } : {}),
    ...(filters ? { filters } : {}),
    ...(typeof schedule.allowChecksWithoutPullRequest === "boolean"
      ? { allowChecksWithoutPullRequest: schedule.allowChecksWithoutPullRequest }
      : {}),
    ...(typeof schedule.captureMode === "boolean" ? { captureMode: schedule.captureMode } : {}),
  };
}

export function isSignedWebhookPreset(preset: WebhookPresetId): boolean {
  return getWebhookPreset(preset).scheme !== "BearerOrPathSecret";
}

export function buildReplacementSigningSecretSchedule(
  schedule: RoutineWebhookSchedule,
  rawSecret: string,
): { readonly ok: true; readonly wireSchedule: ScheduledTaskSchedule } | { readonly ok: false; readonly reason: "required" | "base64" | "unsupported" } {
  const trimmedSecret = rawSecret.trim();
  if (trimmedSecret.length === 0) return { ok: false, reason: "required" };
  const inferredPreset = inferWebhookPreset({
    preset: schedule.preset ?? null,
    scheme: schedule.scheme ?? null,
    signatureSet: Boolean(schedule.signatureSet),
    signatureHeader: schedule.signatureHeader ?? null,
    signaturePrefix: schedule.signaturePrefix ?? null,
    signatureEncoding: schedule.signatureEncoding ?? null,
    timestampHeader: schedule.timestampHeader ?? null,
  });
  const presetConfig = getWebhookPreset(inferredPreset);
  if (!isSignedWebhookPreset(inferredPreset)) return { ok: false, reason: "unsupported" };
  if (inferredPreset === "standard_webhooks" && !isValidStandardWebhooksSecret(trimmedSecret)) {
    return { ok: false, reason: "base64" };
  }
  const { captureMode: _omitCaptureMode, ...restSchedule } = schedule;
  const effectiveHeader = schedule.signatureHeader ?? presetConfig.defaultHeader ?? undefined;
  const wireSchedule = toWireWebhookSchedule({
    ...restSchedule,
    preset: inferredPreset,
    scheme: presetConfig.scheme,
    signatureSet: true,
    ...(effectiveHeader ? { signatureHeader: effectiveHeader } : {}),
    secret: trimmedSecret,
  });
  if (wireSchedule.type !== "webhook" || !wireSchedule.signature?.secret) {
    return { ok: false, reason: "unsupported" };
  }
  return { ok: true, wireSchedule };
}

export function generateWebhookSigningSecret(preset: WebhookPresetId): string | null {
  const webCrypto = globalThis.crypto;
  if (typeof webCrypto === "undefined" || typeof webCrypto.getRandomValues !== "function") {
    return null;
  }
  const bytes = new Uint8Array(32);
  try {
    webCrypto.getRandomValues(bytes);
  } catch {
    return null;
  }
  if (preset === "standard_webhooks") {
    return `whsec_${btoa(String.fromCharCode(...bytes))}`;
  }
  return `whsec_${Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")}`;
}
