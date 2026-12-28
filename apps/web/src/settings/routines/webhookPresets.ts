import {
  WEBHOOK_FILTER_OPS,
  emptyWebhookFilterDraft,
  removeWebhookFilterDraft,
  webhookFilterDrafts,
  type WebhookFilterDraft,
  type WebhookFilterOp,
  type WebhookFilterValue,
} from "@goat2/client/scheduled-task-webhook";
import { isRecord } from "~/lib/records.ts";

export { removeWebhookFilterDraft, webhookFilterDrafts };
export type { WebhookFilterDraft, WebhookFilterOp, WebhookFilterValue };

export type WebhookPresetId =
  | "simple_url"
  | "bearer_token"
  | "github"
  | "slack"
  | "standard_webhooks"
  | "custom_hmac";

export type WebhookVerificationScheme = "BearerOrPathSecret" | "StandardWebhooksSvix" | "HmacSha256";

export type WebhookSignatureEncoding = "hex" | "base64";

export interface WebhookPresetConfig {
  readonly id: WebhookPresetId;
  readonly scheme: WebhookVerificationScheme;
  readonly requiresSignature: boolean;
  readonly defaultHeader: string | null;
  readonly defaultPrefix: string | null;
  readonly defaultEncoding: WebhookSignatureEncoding | null;
  readonly timestampHeader: string | null;
  readonly editableSignatureFields: boolean;
}

export type WebhookDeliverySource = "external" | "owner_test" | "owner_replay";

export function classifyWebhookDeliverySource(
  deliveryId: string | null | undefined,
): WebhookDeliverySource {
  if (!deliveryId) return "external";
  if (deliveryId.startsWith("whtest-")) return "owner_test";
  if (deliveryId.startsWith("whreplay-")) return "owner_replay";
  return "external";
}

export function isOwnerWebhookDeliveryId(deliveryId: string | null | undefined): boolean {
  return classifyWebhookDeliverySource(deliveryId) !== "external";
}

export interface WebhookCapturedSample {
  readonly receivedAt: string;
  readonly verified: boolean;
  readonly source?: WebhookDeliverySource;
  readonly reason: string | null;
  readonly eventType: string | null;
  readonly headers: Readonly<Record<string, string>> | null;
  readonly payload: string;
}

export type WebhookDeliveryStatus = "verified" | "owner" | "failed" | "captured" | "filtered";

export interface WebhookDeliveryRecord {
  readonly deliveryId: string;
  readonly receivedAt: string;
  readonly status: WebhookDeliveryStatus;
  readonly ok: boolean;
  readonly source?: WebhookDeliverySource;
  readonly signatureVerified?: boolean;
  readonly reason: string | null;
  readonly payloadPreview: string | null;
  readonly bodyBytes?: number | null;
  readonly eventType: string | null;
  readonly replayedFromDeliveryId: string | null;
  readonly runThreadId: string | null;
}

export interface WebhookSecretRotateResult {
  readonly secretPreview: string | null;
  readonly secret: string | null;
  readonly bearerToken: string | null;
  readonly webhookUrl: string | null;
  readonly rotatedAt: string | null;
}

export interface WebhookTestEventResult {
  readonly ok: boolean;
  readonly delivery: WebhookDeliveryRecord | null;
  readonly capturedSample: WebhookCapturedSample | null;
  readonly message: string | null;
}

export const WEBHOOK_PRESETS: readonly WebhookPresetConfig[] = [
  {
    id: "simple_url",
    scheme: "BearerOrPathSecret",
    requiresSignature: false,
    defaultHeader: null,
    defaultPrefix: null,
    defaultEncoding: null,
    timestampHeader: null,
    editableSignatureFields: false,
  },
  {
    id: "bearer_token",
    scheme: "BearerOrPathSecret",
    requiresSignature: true,
    defaultHeader: "Authorization",
    defaultPrefix: "Bearer ",
    defaultEncoding: "hex",
    timestampHeader: null,
    editableSignatureFields: false,
  },
  {
    id: "github",
    scheme: "HmacSha256",
    requiresSignature: true,
    defaultHeader: "X-Hub-Signature-256",
    defaultPrefix: "sha256=",
    defaultEncoding: "hex",
    timestampHeader: null,
    editableSignatureFields: false,
  },
  {
    id: "slack",
    scheme: "HmacSha256",
    requiresSignature: true,
    defaultHeader: "X-Slack-Signature",
    defaultPrefix: "v0=",
    defaultEncoding: "hex",
    timestampHeader: "X-Slack-Request-Timestamp",
    editableSignatureFields: false,
  },
  {
    id: "standard_webhooks",
    scheme: "StandardWebhooksSvix",
    requiresSignature: true,
    defaultHeader: "webhook-signature",
    defaultPrefix: "v1,",
    defaultEncoding: "base64",
    timestampHeader: "webhook-timestamp",
    editableSignatureFields: false,
  },
  {
    id: "custom_hmac",
    scheme: "HmacSha256",
    requiresSignature: true,
    defaultHeader: "X-Signature-256",
    defaultPrefix: "sha256=",
    defaultEncoding: "hex",
    timestampHeader: null,
    editableSignatureFields: true,
  },
];

const PRESET_ALIASES: Readonly<Record<string, WebhookPresetId>> = {
  simple_url: "simple_url",
  simpleurl: "simple_url",
  url: "simple_url",
  bearer_token: "bearer_token",
  bearertoken: "bearer_token",
  bearer: "bearer_token",
  github: "github",
  slack: "slack",
  standard_webhooks: "standard_webhooks",
  standardwebhooks: "standard_webhooks",
  standard_webhooks_svix: "standard_webhooks",
  svix: "standard_webhooks",
  standard: "standard_webhooks",
  custom_hmac: "custom_hmac",
  customhmac: "custom_hmac",
  custom: "custom_hmac",
};

interface WebhookPresetSignals {
  readonly scheme: WebhookVerificationScheme | null;
  readonly signatureSet: boolean | null;
  readonly header: string;
  readonly prefix: string;
  readonly encoding: WebhookSignatureEncoding | null;
  readonly timestamp: string;
}

function normalizeToken(value: string): string {
  return value.trim().toLowerCase().replace(/[\s-]+/g, "_");
}

function normalizeHeader(value: string | null | undefined): string {
  return typeof value === "string" ? value.trim().toLowerCase() : "";
}

function normalizePrefix(value: string | null | undefined): string {
  return typeof value === "string" ? value.trim().toLowerCase() : "";
}

function normalizeScheme(value: string | null | undefined): WebhookVerificationScheme | null {
  if (typeof value !== "string") return null;
  const key = value.trim().toLowerCase().replace(/[\s_-]+/g, "");
  if (key.length === 0) return null;
  if (key === "bearerorpathsecret" || key === "bearerorpath" || key === "urltoken" || key === "simpleurl") {
    return "BearerOrPathSecret";
  }
  if (key === "standardwebhookssvix" || key === "standardwebhooks" || key === "svix" || key === "standard") {
    return "StandardWebhooksSvix";
  }
  if (key === "hmacsha256" || key === "hmac") return "HmacSha256";
  return null;
}

function normalizeEncoding(value: string | null | undefined): WebhookSignatureEncoding | null {
  if (typeof value !== "string") return null;
  const key = value.trim().toLowerCase();
  if (key === "hex" || key === "base64") return key;
  return null;
}

function presetIdFromAlias(value: string): WebhookPresetId | null {
  return PRESET_ALIASES[normalizeToken(value)] ?? null;
}

function presetSignals(input: {
  readonly scheme?: string | null;
  readonly signatureSet?: boolean;
  readonly signatureHeader?: string | null;
  readonly signaturePrefix?: string | null;
  readonly signatureEncoding?: string | null;
  readonly timestampHeader?: string | null;
}): WebhookPresetSignals {
  return {
    scheme: normalizeScheme(input.scheme),
    signatureSet: typeof input.signatureSet === "boolean" ? input.signatureSet : null,
    header: normalizeHeader(input.signatureHeader),
    prefix: normalizePrefix(input.signaturePrefix),
    encoding: normalizeEncoding(input.signatureEncoding),
    timestamp: normalizeHeader(input.timestampHeader),
  };
}

function hasStrongPresetSignal(input: WebhookPresetSignals): boolean {
  return (
    input.header.length > 0 ||
    input.prefix.length > 0 ||
    input.encoding !== null ||
    input.timestamp.length > 0 ||
    input.scheme === "HmacSha256" ||
    input.scheme === "StandardWebhooksSvix"
  );
}

function presetMatches(preset: WebhookPresetConfig, input: WebhookPresetSignals): boolean {
  if (input.scheme && input.scheme !== preset.scheme) return false;
  if (input.header.length > 0 && input.header !== normalizeHeader(preset.defaultHeader)) return false;
  if (input.prefix.length > 0 && input.prefix !== normalizePrefix(preset.defaultPrefix)) return false;
  if (input.encoding && input.encoding !== preset.defaultEncoding) return false;
  if (input.timestamp.length > 0 && input.timestamp !== normalizeHeader(preset.timestampHeader)) return false;
  if (input.signatureSet === true && !preset.requiresSignature) return false;
  if (input.signatureSet === false && preset.requiresSignature && !hasStrongPresetSignal(input)) return false;
  return true;
}

function presetScore(preset: WebhookPresetConfig, input: WebhookPresetSignals): number {
  let score = 0;
  if (input.scheme && input.scheme === preset.scheme) score += 10;
  if (input.header.length > 0 && preset.defaultHeader && input.header === normalizeHeader(preset.defaultHeader)) {
    score += 50;
  }
  if (input.prefix.length > 0 && preset.defaultPrefix && input.prefix === normalizePrefix(preset.defaultPrefix)) {
    score += 8;
  }
  if (input.encoding && preset.defaultEncoding && input.encoding === preset.defaultEncoding) score += 4;
  if (
    input.timestamp.length > 0 &&
    preset.timestampHeader &&
    input.timestamp === normalizeHeader(preset.timestampHeader)
  ) {
    score += 40;
  }
  if (input.signatureSet === false && !preset.requiresSignature) score += 6;
  if (input.signatureSet === true && preset.requiresSignature) score += 1;
  return score;
}

function chooseInferredPreset(
  ranked: readonly { readonly id: WebhookPresetId; readonly score: number }[],
  input: WebhookPresetSignals,
): WebhookPresetId | null {
  const top = ranked[0];
  if (!top) return null;
  const tied = ranked.filter((item) => item.score === top.score);
  const only = tied[0];
  if (tied.length === 1 && only) return only.id;
  if (tied.some((item) => item.id === "custom_hmac")) return "custom_hmac";
  const ids = new Set(tied.map((item) => item.id));
  if (ids.has("simple_url") && ids.has("bearer_token")) {
    return input.signatureSet === true ? "bearer_token" : "simple_url";
  }
  return "custom_hmac";
}

export function getWebhookPreset(id: WebhookPresetId): WebhookPresetConfig {
  for (const preset of WEBHOOK_PRESETS) {
    if (preset.id === id) return preset;
  }
  throw new Error("Unknown webhook preset: " + id);
}

export function inferWebhookPreset(input: {
  readonly preset?: string | null;
  readonly scheme?: string | null;
  readonly signatureSet?: boolean;
  readonly signatureHeader?: string | null;
  readonly signaturePrefix?: string | null;
  readonly signatureEncoding?: string | null;
  readonly timestampHeader?: string | null;
}): WebhookPresetId {
  if (typeof input.preset === "string") {
    const named = presetIdFromAlias(input.preset);
    if (named) return named;
  }
  const signals = presetSignals(input);
  const ranked = WEBHOOK_PRESETS.filter((preset) => presetMatches(preset, signals))
    .map((preset) => ({ id: preset.id, score: presetScore(preset, signals) }))
    .filter((item) => item.score > 0)
    .sort((left, right) => right.score - left.score);
  const chosen = chooseInferredPreset(ranked, signals);
  if (chosen) return chosen;
  if (
    signals.scheme === "HmacSha256" ||
    signals.header.length > 0 ||
    signals.prefix.length > 0 ||
    signals.encoding !== null ||
    signals.timestamp.length > 0 ||
    signals.signatureSet === true
  ) {
    return "custom_hmac";
  }
  return "simple_url";
}

/** Same cap as the server webhook filter list. */
export const MAX_WEBHOOK_FILTER_ROWS = 16;

export const EVENT_TYPE_FILTER_PATH = "body.event_type";

const FILTER_PATH_PATTERN = /^(body|headers|query)(\.|$)/;
const FILTER_LIST_ITEM_PATTERN = /^[^,\s](?:[^,]*[^,\s])?$/;

type WebhookFilterFailureReason = "limit" | "path" | "value" | "in_values";

function isFilterOp(value: string): value is WebhookFilterOp {
  for (const item of WEBHOOK_FILTER_OPS) {
    if (item.op === value) return true;
  }
  return false;
}

function invalidFilterRow(
  rowIndex: number,
  reason: WebhookFilterFailureReason,
): { readonly ok: false; readonly rowIndex: number; readonly reason: WebhookFilterFailureReason } {
  return { ok: false, rowIndex, reason };
}

export function createEventTypeFilterDraft(eventTypeValue: string): WebhookFilterDraft {
  const base = emptyWebhookFilterDraft();
  return {
    id: base.id,
    path: EVENT_TYPE_FILTER_PATH,
    op: "equals",
    value: eventTypeValue.trim(),
  };
}

export function parseWebhookFilterDraftRows(
  drafts: readonly WebhookFilterDraft[],
):
  | { readonly ok: true; readonly filters: readonly WebhookFilterValue[] }
  | { readonly ok: false; readonly rowIndex: number; readonly reason: WebhookFilterFailureReason } {
  const filters: WebhookFilterValue[] = [];
  for (let index = 0; index < drafts.length; index += 1) {
    if (index >= MAX_WEBHOOK_FILTER_ROWS) return invalidFilterRow(index, "limit");
    const draft = drafts[index];
    if (!draft) return invalidFilterRow(index, "path");
    const path = typeof draft.path === "string" ? draft.path.trim() : "";
    if (path.length === 0 || /\s/.test(path) || !FILTER_PATH_PATTERN.test(path)) {
      return invalidFilterRow(index, "path");
    }
    const op = typeof draft.op === "string" ? draft.op : "";
    if (!isFilterOp(op)) return invalidFilterRow(index, "value");
    if (op === "exists") {
      filters.push({ path, op: "exists" });
      continue;
    }
    const rawValue = typeof draft.value === "string" ? draft.value : "";
    if (op === "in") {
      const items = rawValue
        .split(",")
        .map((item) => item.trim())
        .filter((item) => item.length > 0);
      if (items.length === 0 || items.some((item) => !FILTER_LIST_ITEM_PATTERN.test(item))) {
        return invalidFilterRow(index, "in_values");
      }
      filters.push({ path, op: "in", value: items });
      continue;
    }
    if (rawValue.length === 0) return invalidFilterRow(index, "value");
    filters.push({ path, op, value: rawValue });
  }
  return { ok: true, filters };
}

const SECRET_MASK_SHORT = "\u2022".repeat(12);
const SECRET_MASK_PREFIX = "\u2022".repeat(8);

export function maskWebhookSecret(secret: string | null | undefined): string {
  if (typeof secret !== "string" || secret.length < 8) return SECRET_MASK_SHORT;
  return SECRET_MASK_PREFIX + secret.slice(-4);
}

/**
 * Masks the private path token segment and sensitive query values of a webhook URL for
 * on-screen display while keeping the host and route prefix recognizable.
 */
export function maskWebhookUrl(url: string | null | undefined): string {
  if (typeof url !== "string" || url.trim().length === 0) return "";
  const trimmed = url.trim();
  try {
    const parsed = new URL(trimmed);
    const segments = parsed.pathname.split("/");
    let lastNonEmpty = -1;
    for (let i = segments.length - 1; i >= 0; i -= 1) {
      if ((segments[i] ?? "").length > 0) {
        lastNonEmpty = i;
        break;
      }
    }
    if (lastNonEmpty >= 0) {
      const tokenSeg = segments[lastNonEmpty] ?? "";
      segments[lastNonEmpty] =
        tokenSeg.length >= 8 ? `${SECRET_MASK_PREFIX}${tokenSeg.slice(-4)}` : SECRET_MASK_SHORT;
    }
    const maskedPath = segments.join("/");
    let maskedSearch = "";
    if (parsed.searchParams.toString().length > 0) {
      const maskedParams = new URLSearchParams();
      for (const [key, value] of parsed.searchParams.entries()) {
        const sensitive = /token|secret|key|auth|sig/i.test(key);
        maskedParams.append(key, sensitive ? maskWebhookSecret(value) : value);
      }
      maskedSearch = `?${maskedParams.toString()}`;
    }
    return `${parsed.origin}${maskedPath}${maskedSearch}`;
  } catch {
    const slash = trimmed.lastIndexOf("/");
    if (slash > 0 && slash < trimmed.length - 1) {
      return `${trimmed.slice(0, slash + 1)}${maskWebhookSecret(trimmed.slice(slash + 1))}`;
    }
    return maskWebhookSecret(trimmed);
  }
}

export function formatBearerAuthHeader(token: string | null | undefined, masked = false): string {
  if (typeof token !== "string" || token.trim().length === 0) return "Authorization: Bearer <token>";
  const shown = masked ? maskWebhookSecret(token) : token;
  return "Authorization: Bearer " + shown;
}

function hasOwnKey(record: Record<string, unknown>, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(record, key);
}

function readField(record: Record<string, unknown>, keys: readonly string[]): unknown {
  for (const key of keys) {
    if (hasOwnKey(record, key) && record[key] !== undefined) return record[key];
  }
  return undefined;
}

function readNonEmptyString(record: Record<string, unknown>, keys: readonly string[]): string | null {
  const value = readField(record, keys);
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function readBoolean(record: Record<string, unknown>, keys: readonly string[]): boolean | null {
  const value = readField(record, keys);
  return typeof value === "boolean" ? value : null;
}

/**
 * Reads a boolean across alias keys with fail-closed precedence: if ANY listed key is explicitly
 * `false`, returns `false` even when another alias is `true`. Returns `true` only if at least one
 * alias is `true` and none is `false`; otherwise returns `null`.
 */
function readStrictBoolean(record: Record<string, unknown>, keys: readonly string[]): boolean | null {
  let sawTrue = false;
  for (const key of keys) {
    if (!hasOwnKey(record, key)) continue;
    const value = record[key];
    if (value === false) return false;
    if (value === true) sawTrue = true;
  }
  return sawTrue ? true : null;
}

function readTimestamp(record: Record<string, unknown>, keys: readonly string[]): string | null {
  const value = readField(record, keys);
  if (typeof value === "string" && value.trim().length > 0) return value.trim();
  if (typeof value === "number" && Number.isFinite(value)) {
    const date = new Date(value);
    if (!Number.isNaN(date.getTime())) return date.toISOString();
  }
  return null;
}

function readJsonishString(value: unknown): string | null {
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return JSON.stringify(value);
  if (isRecord(value) || Array.isArray(value)) {
    try {
      const printed = JSON.stringify(value);
      return typeof printed === "string" ? printed : null;
    } catch {
      return null;
    }
  }
  return null;
}

function readHeaders(value: unknown): Readonly<Record<string, string>> | null {
  if (!isRecord(value)) return null;
  const headers: Record<string, string> = {};
  for (const [key, item] of Object.entries(value)) {
    if (typeof item === "string") headers[key] = item;
    else if (typeof item === "number" || typeof item === "boolean") headers[key] = String(item);
  }
  return headers;
}

function looksLikeCapturedSample(record: Record<string, unknown>): boolean {
  return readTimestamp(record, ["receivedAt", "received_at", "received_at_ms"]) !== null
    && readJsonishString(readField(record, ["payload", "body"])) !== null;
}

export function parseWebhookCapturedSample(raw: unknown): WebhookCapturedSample | null {
  if (!isRecord(raw)) return null;
  let record = raw;
  if (!looksLikeCapturedSample(record)) {
    const nested = readField(record, ["capturedSample", "captured_sample", "sample"]);
    if (!isRecord(nested) || !looksLikeCapturedSample(nested)) return null;
    record = nested;
  }
  const receivedAt = readTimestamp(record, ["receivedAt", "received_at", "received_at_ms"]);
  const payload = readJsonishString(readField(record, ["payload", "body"]));
  const verified = readStrictBoolean(record, ["verified", "signatureVerified", "signature_verified"]);
  if (!receivedAt || payload === null || verified === null) return null;
  const headersValue = readField(record, ["headers"]);
  return {
    receivedAt,
    verified,
    reason: readNonEmptyString(record, ["reason", "error"]),
    eventType: readNonEmptyString(record, ["eventType", "event_type"]),
    headers: headersValue === undefined || headersValue === null ? null : readHeaders(headersValue),
    payload,
  };
}

const DELIVERY_STATUSES: readonly WebhookDeliveryStatus[] = [
  "verified",
  "owner",
  "failed",
  "captured",
  "filtered",
];

const OUTCOME_TO_STATUS: Readonly<Record<string, WebhookDeliveryStatus>> = {
  verified: "verified",
  owner: "owner",
  accepted: "verified",
  duplicate: "verified",
  coalesced: "verified",
  dispatched: "verified",
  posted: "verified",
  pending: "verified",
  failed: "failed",
  failure: "failed",
  rejected_signature: "failed",
  dispatch_failed: "failed",
  disabled: "failed",
  rate_limited: "failed",
  expired: "failed",
  captured: "captured",
  capture: "captured",
  filtered: "filtered",
};

function isDeliveryStatus(value: string): value is WebhookDeliveryStatus {
  return DELIVERY_STATUSES.some((status) => status === value);
}

function statusFromLabel(value: string): WebhookDeliveryStatus | null {
  const key = value.trim().toLowerCase();
  if (isDeliveryStatus(key)) return key;
  return OUTCOME_TO_STATUS[key] ?? null;
}

function resolveDeliverySource(
  record: Record<string, unknown>,
  deliveryId?: string | null,
): WebhookDeliverySource {
  const explicitSource = readNonEmptyString(record, ["source", "deliverySource", "delivery_source"])
    ?.toLowerCase();
  if (explicitSource === "owner_test" || explicitSource === "test") return "owner_test";
  if (explicitSource === "owner_replay" || explicitSource === "replay") return "owner_replay";
  if (explicitSource === "owner") return "owner_test";
  const id =
    deliveryId ??
    readNonEmptyString(record, [
      "deliveryId",
      "delivery_id",
      "id",
      "webhookDeliveryId",
      "webhook_delivery_id",
    ]);
  return classifyWebhookDeliverySource(id);
}

function isOwnerFiringRefused(record: Record<string, unknown>): boolean {
  const outcome = readNonEmptyString(record, ["outcome"])?.toLowerCase();
  const firingAccepted = readStrictBoolean(record, ["firingAccepted", "firing_accepted"]);
  return outcome === "accepted" && firingAccepted === false;
}

/**
 * The host took this delivery. A URL-token routine has no signature to verify, so
 * signatureVerified: false alone is no failure then.
 */
function wasTakenByHost(record: Record<string, unknown>): boolean {
  const status = statusFromLabel(readNonEmptyString(record, ["outcome"]) ?? "");
  return status !== null && status !== "failed";
}

function readDeliveryStatus(
  record: Record<string, unknown>,
  source: WebhookDeliverySource,
): WebhookDeliveryStatus | null {
  const isOwner = source !== "external";
  const signatureVerified = readStrictBoolean(record, ["signatureVerified", "signature_verified"]);
  const verifiedFlag = readStrictBoolean(record, ["verified"]);
  if (!isOwner && verifiedFlag === false) return "failed";
  if (!isOwner && signatureVerified === false && !wasTakenByHost(record)) return "failed";
  if (isOwner && verifiedFlag === false) return "failed";
  if (isOwner && isOwnerFiringRefused(record)) return "failed";

  const explicit = readNonEmptyString(record, ["status"]);
  if (explicit) {
    const status = statusFromLabel(explicit);
    if (status) {
      if (isOwner && status === "verified" && signatureVerified !== true) return "owner";
      return status;
    }
  }
  const outcome = readNonEmptyString(record, ["outcome"]);
  if (outcome) {
    const status = statusFromLabel(outcome);
    if (status) {
      if (isOwner && status === "verified" && signatureVerified !== true) return "owner";
      return status;
    }
  }
  if (readBoolean(record, ["captureMode", "capture_mode"]) === true) return "captured";
  if (signatureVerified === true || verifiedFlag === true) return "verified";
  return null;
}

function readDeliveryOk(
  record: Record<string, unknown>,
  status: WebhookDeliveryStatus,
  source: WebhookDeliverySource,
): boolean {
  const isOwner = source !== "external";
  const signatureVerified = readStrictBoolean(record, ["signatureVerified", "signature_verified"]);
  const verifiedFlag = readStrictBoolean(record, ["verified"]);
  if (status === "failed" || status === "filtered") return false;
  if (!isOwner && verifiedFlag === false) return false;
  if (!isOwner && signatureVerified === false && !wasTakenByHost(record)) return false;
  if (isOwner && (verifiedFlag === false || isOwnerFiringRefused(record))) return false;
  const explicit = readStrictBoolean(record, ["ok", "success", "accepted", "queued", "replayed"]);
  if (explicit !== null) return explicit;
  return true;
}

function unwrapDelivery(raw: unknown): Record<string, unknown> | null {
  if (!isRecord(raw)) return null;
  if (readNonEmptyString(raw, ["deliveryId", "delivery_id", "id"])) return raw;
  const nested = readField(raw, ["delivery", "delivery_record", "deliveryRecord"]);
  if (isRecord(nested) && readNonEmptyString(nested, ["deliveryId", "delivery_id", "id"])) return nested;
  return null;
}

export function parseWebhookDeliveryRecord(raw: unknown): WebhookDeliveryRecord | null {
  const record = unwrapDelivery(raw);
  if (!record) return null;
  const deliveryId = readNonEmptyString(record, ["deliveryId", "delivery_id", "id"]);
  const receivedAt = readTimestamp(record, ["receivedAt", "received_at", "received_at_ms"]);
  const source = resolveDeliverySource(record, deliveryId);
  const status = readDeliveryStatus(record, source);
  if (!deliveryId || !receivedAt || !status) return null;
  const preview = readJsonishString(
    readField(record, ["payloadPreview", "payload_preview", "preview", "body", "payload"]),
  );
  const headers = isRecord(record.headers) ? readHeaders(record.headers) : null;
  const replayFromHeader = headers
    ? (headers["x-goat-replay-of"] ?? headers["X-Goat-Replay-Of"] ?? null)
    : null;
  const rawBodyBytes = readField(record, ["bodyBytes", "body_bytes"]);
  const bodyBytes =
    typeof rawBodyBytes === "number" && Number.isFinite(rawBodyBytes) && rawBodyBytes >= 0
      ? Math.floor(rawBodyBytes)
      : undefined;
  const sigVerified = readStrictBoolean(record, ["signatureVerified", "signature_verified", "verified"]);
  const ok = readDeliveryOk(record, status, source);
  return {
    deliveryId,
    receivedAt,
    status,
    ok,
    source,
    signatureVerified: sigVerified !== null ? sigVerified : source === "external" ? ok : false,
    reason: readNonEmptyString(record, ["reason", "error", "failureReason", "failure_reason"]),
    payloadPreview: preview,
    ...(bodyBytes !== undefined ? { bodyBytes } : {}),
    eventType: readNonEmptyString(record, ["eventType", "event_type"]),
    replayedFromDeliveryId:
      readNonEmptyString(record, [
        "replayedFromDeliveryId",
        "replayed_from_delivery_id",
        "replayedFrom",
        "replayed_from",
      ]) ?? (replayFromHeader && replayFromHeader.trim().length > 0 ? replayFromHeader.trim() : null),
    runThreadId: readNonEmptyString(record, ["runThreadId", "run_thread_id", "threadId", "thread_id"]),
  };
}

function readDeliveryList(raw: unknown): readonly unknown[] {
  if (Array.isArray(raw)) return raw;
  if (!isRecord(raw)) return [];
  const direct = readField(raw, ["deliveries", "webhookDeliveries", "webhook_deliveries", "items"]);
  if (Array.isArray(direct)) return direct;
  for (const key of ["data", "result"]) {
    const nested = raw[key];
    if (Array.isArray(nested)) return nested;
    if (!isRecord(nested)) continue;
    const inner = readField(nested, ["deliveries", "webhookDeliveries", "webhook_deliveries", "items"]);
    if (Array.isArray(inner)) return inner;
  }
  return [];
}

export function parseWebhookDeliveriesPayload(raw: unknown): readonly WebhookDeliveryRecord[] {
  const records: WebhookDeliveryRecord[] = [];
  for (const item of readDeliveryList(raw)) {
    const parsed = parseWebhookDeliveryRecord(item);
    if (parsed) records.push(parsed);
  }
  return records;
}

const ROTATE_KEYS: readonly string[] = [
  "secretPreview",
  "secret_preview",
  "webhookSecret",
  "webhook_secret",
  "secret",
  "bearerToken",
  "bearer_token",
  "token",
  "webhookUrl",
  "webhook_url",
  "url",
  "rotatedAt",
  "rotated_at",
];

function hasRotateField(record: Record<string, unknown>): boolean {
  return ROTATE_KEYS.some((key) => {
    if (!hasOwnKey(record, key) || record[key] === undefined) return false;
    // Ignore CommandValue.secret (ManagedSecretEntry object) unless it is a raw string secret.
    if (key === "secret" && typeof record[key] !== "string") return false;
    return true;
  });
}

function rotateSource(raw: Record<string, unknown>): Record<string, unknown> {
  if (hasRotateField(raw)) return raw;
  for (const key of [
    "webhookSecretRotation",
    "webhook_secret_rotation",
    "webhookRotation",
    "webhook_rotation",
    "result",
    "data",
    "rotation",
    "webhook",
    "task",
  ]) {
    const nested = raw[key];
    if (isRecord(nested) && hasRotateField(nested)) return nested;
  }
  return raw;
}

function emptyRotateResult(): WebhookSecretRotateResult {
  return {
    secretPreview: null,
    secret: null,
    bearerToken: null,
    webhookUrl: null,
    rotatedAt: null,
  };
}

export function parseWebhookSecretRotatePayload(raw: unknown): WebhookSecretRotateResult {
  if (!isRecord(raw)) return emptyRotateResult();
  const primary = rotateSource(raw);
  const task = isRecord(raw.task) ? raw.task : isRecord(primary.task) ? primary.task : null;
  const secret =
    readNonEmptyString(primary, ["webhookSecret", "webhook_secret", "secret"]) ??
    (task && task !== primary
      ? readNonEmptyString(task, ["webhookSecret", "webhook_secret", "secret"])
      : null);
  const providedPreview = readNonEmptyString(primary, [
    "secretPreview",
    "secret_preview",
    "webhookSecretPreview",
    "webhook_secret_preview",
  ]);
  const secretPreview = providedPreview && providedPreview !== secret
    ? providedPreview
    : secret
      ? maskWebhookSecret(secret)
      : null;
  const webhookFromTask = task && task !== primary
    ? readNonEmptyString(task, ["webhookUrl", "webhook_url", "url"])
    : null;
  return {
    secretPreview,
    secret,
    bearerToken: readNonEmptyString(primary, [
      "bearerToken",
      "bearer_token",
      "webhookBearerToken",
      "webhook_bearer_token",
      "token",
    ]),
    webhookUrl: readNonEmptyString(primary, ["webhookUrl", "webhook_url", "url"]) ?? webhookFromTask,
    rotatedAt: readTimestamp(primary, ["rotatedAt", "rotated_at"]),
  };
}

function readTestMessage(record: Record<string, unknown>): string | null {
  const direct = readNonEmptyString(record, ["message"]);
  if (direct) return direct;
  const error = readField(record, ["error", "reason"]);
  if (typeof error === "string" && error.trim().length > 0) return error.trim();
  if (isRecord(error)) return readNonEmptyString(error, ["message", "reason"]);
  return null;
}

/**
 * Checks raw top-level or nested delivery/sample objects for explicit failure or verification-rejection
 * signals even when display metadata (`id`, `receivedAt`, `payload`) is omitted or another alias is `true`.
 */
export function hasExplicitFailureSignal(raw: unknown): boolean {
  if (!isRecord(raw)) return false;
  if (readStrictBoolean(raw, ["ok", "success", "accepted", "queued", "replayed"]) === false) {
    return true;
  }
  const isOwner = resolveDeliverySource(raw) !== "external";
  if (isOwner) {
    if (readStrictBoolean(raw, ["verified"]) === false) return true;
    if (isOwnerFiringRefused(raw)) return true;
  } else if (
    readStrictBoolean(raw, ["verified", "signatureVerified", "signature_verified"]) === false
  ) {
    return true;
  }
  const statusLabel = readNonEmptyString(raw, ["status"]);
  if (statusLabel) {
    const mapped = statusFromLabel(statusLabel);
    if (mapped === "failed" || mapped === "filtered") return true;
  }
  const outcomeLabel = readNonEmptyString(raw, ["outcome"]);
  if (outcomeLabel) {
    const mapped = statusFromLabel(outcomeLabel);
    if (mapped === "failed" || mapped === "filtered") return true;
  }
  return false;
}

export interface WebhookReplayResult {
  readonly ok: boolean;
  readonly delivery: WebhookDeliveryRecord | null;
  readonly message: string | null;
}

export function parseWebhookReplayPayload(raw: unknown): WebhookReplayResult {
  if (!isRecord(raw)) {
    return { ok: false, delivery: null, message: null };
  }
  const rawDelivery = readField(raw, ["delivery", "delivery_record", "deliveryRecord"]);
  const delivery = parseWebhookDeliveryRecord(raw);
  const topLevelFailed = hasExplicitFailureSignal(raw);
  const deliveryFailed =
    (delivery !== null && !delivery.ok) || hasExplicitFailureSignal(rawDelivery);
  const explicitConfirmed = readStrictBoolean(raw, ["ok", "success", "queued", "accepted", "replayed"]);
  const deliveryId = readNonEmptyString(raw, ["webhookDeliveryId", "webhook_delivery_id"]);
  const ok =
    !topLevelFailed &&
    !deliveryFailed &&
    explicitConfirmed !== false &&
    (delivery !== null ? delivery.ok : explicitConfirmed === true || deliveryId !== null);
  const message =
    readTestMessage(raw) ??
    (!ok
      ? (delivery?.reason ??
        readNestedFailureReason(rawDelivery) ??
        readNestedFailureReason(raw) ??
        null)
      : null);
  return { ok, delivery, message };
}

function readNestedFailureReason(raw: unknown): string | null {
  if (!isRecord(raw)) return null;
  return readNonEmptyString(raw, ["reason", "error", "failureReason", "failure_reason", "message"]);
}

export function parseWebhookTestEventPayload(raw: unknown): WebhookTestEventResult {
  if (!isRecord(raw)) {
    return { ok: false, delivery: null, capturedSample: null, message: null };
  }
  const rawDelivery = readField(raw, ["delivery", "delivery_record", "deliveryRecord"]);
  const rawSample = readField(raw, ["capturedSample", "captured_sample", "sample"]);
  const delivery = parseWebhookDeliveryRecord(rawDelivery);
  const capturedSample = parseWebhookCapturedSample(rawSample ?? raw);
  const explicitOk = readStrictBoolean(raw, ["ok", "success"]);
  const topLevelFailed = hasExplicitFailureSignal(raw);
  const deliveryFailed =
    (delivery !== null && !delivery.ok) || hasExplicitFailureSignal(rawDelivery);
  const sampleIsOwner =
    capturedSample !== null &&
    capturedSample.source !== undefined &&
    capturedSample.source !== "external";
  const sampleUnverified =
    (capturedSample !== null && !capturedSample.verified && !sampleIsOwner) ||
    hasExplicitFailureSignal(rawSample);
  const ok =
    !topLevelFailed &&
    !deliveryFailed &&
    !sampleUnverified &&
    (explicitOk !== null
      ? explicitOk
      : delivery
        ? delivery.ok
        : capturedSample
          ? capturedSample.verified
          : false);
  const message =
    readTestMessage(raw) ??
    (!ok
      ? (delivery?.reason ??
        readNestedFailureReason(rawDelivery) ??
        capturedSample?.reason ??
        readNestedFailureReason(rawSample) ??
        readNestedFailureReason(raw) ??
        null)
      : null);
  return {
    ok,
    delivery,
    capturedSample,
    message,
  };
}

export function formatJsonPreview(raw: unknown): string {
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (trimmed.length === 0) return raw;
    try {
      return JSON.stringify(JSON.parse(trimmed), null, 2);
    } catch {
      return raw;
    }
  }
  if (raw === undefined) return "";
  try {
    const printed = JSON.stringify(raw, null, 2);
    return typeof printed === "string" ? printed : "";
  } catch {
    return "";
  }
}
