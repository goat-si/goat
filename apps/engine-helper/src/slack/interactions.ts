/**
 * Normalization, sanitization, and routing guards for Slack Socket Mode
 * `interactive` (Block Kit actions, view submissions, shortcuts) and
 * `slash_commands` envelopes.
 */
import type { SlackRoutingConfig } from "./routing.ts";
import {
  redactSlackTokens,
  type SlackInteractiveEvent,
  type SlackSidecarEvent,
  type SlackSlashCommandEvent,
} from "./types.ts";
import { asRecord } from "./webApi.ts";

const REDACTED_PAYLOAD_KEYS: ReadonlySet<string> = new Set([
  "token",
  "verification_token",
  "app_token",
  "bot_token",
  "signing_secret",
  "authorization",
]);

const MAX_SANITIZE_DEPTH = 6;
const MAX_SANITIZE_KEYS = 40;
const MAX_SANITIZE_ARRAY = 20;
const MAX_STRING_CHARS = 2_000;

export interface SlackInteractionContext {
  readonly connectionId: string;
  readonly leaseSeq: number;
  readonly envelopeId: string;
  readonly receivedAt: string;
  readonly routingConfig: SlackRoutingConfig;
}

export type SlackInteractionParseResult<T> =
  | { readonly kind: "emit"; readonly event: T }
  | { readonly kind: "ignore"; readonly reason: string };

function readNonEmptyString(record: Record<string, unknown> | undefined, key: string): string | undefined {
  if (record === undefined) return undefined;
  const val = record[key];
  if (typeof val !== "string") return undefined;
  const trimmed = val.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function sanitizeValue(value: unknown, depth: number): unknown {
  if (value === null || value === undefined) return value;
  if (typeof value === "string") {
    const truncated = value.length > MAX_STRING_CHARS ? `${value.slice(0, MAX_STRING_CHARS)}…` : value;
    return redactSlackTokens(truncated);
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return value;
  }
  if (depth >= MAX_SANITIZE_DEPTH) {
    return "[truncated]";
  }
  if (Array.isArray(value)) {
    return value.slice(0, MAX_SANITIZE_ARRAY).map((item) => sanitizeValue(item, depth + 1));
  }
  const record = asRecord(value);
  if (record !== undefined) {
    const out: Record<string, unknown> = {};
    let count = 0;
    for (const [k, v] of Object.entries(record)) {
      if (count >= MAX_SANITIZE_KEYS) break;
      if (REDACTED_PAYLOAD_KEYS.has(k.toLowerCase())) continue;
      out[k] = sanitizeValue(v, depth + 1);
      count += 1;
    }
    return out;
  }
  return undefined;
}

function sanitizePayload(payload: Record<string, unknown>): Readonly<Record<string, unknown>> {
  const sanitized = sanitizeValue(payload, 0);
  return asRecord(sanitized) ?? {};
}

function isChannelAllowed(
  channelId: string | undefined,
  routingConfig: SlackRoutingConfig,
): boolean {
  if (channelId === undefined || channelId.startsWith("D")) {
    return true;
  }
  if (routingConfig.channelScope !== "listed") {
    return true;
  }
  return routingConfig.allowedChannelIds?.has(channelId) ?? false;
}

/**
 * Parses and guards a Slack Socket Mode `interactive` envelope payload.
 * Enforces workspace team match, bot self-loop exclusion, channel scope, and token stripping.
 */
export function parseSlackInteractivePayload(
  rawPayload: unknown,
  ctx: SlackInteractionContext,
): SlackInteractionParseResult<SlackInteractiveEvent> {
  const payload = asRecord(rawPayload);
  if (payload === undefined) {
    return { kind: "ignore", reason: "malformed_interactive_payload" };
  }

  const interactionType = readNonEmptyString(payload, "type") ?? "interactive";
  const teamObj = asRecord(payload.team);
  const userObj = asRecord(payload.user);
  const channelObj = asRecord(payload.channel);
  const containerObj = asRecord(payload.container);
  const messageObj = asRecord(payload.message);
  const viewObj = asRecord(payload.view);

  const teamId =
    readNonEmptyString(teamObj, "id") ??
    readNonEmptyString(payload, "team_id") ??
    readNonEmptyString(userObj, "team_id") ??
    "";
  const userId =
    readNonEmptyString(userObj, "id") ??
    readNonEmptyString(payload, "user_id") ??
    "";

  if (userId.length === 0) {
    return { kind: "ignore", reason: "missing_user" };
  }

  const expectedTeamId = ctx.routingConfig.teamId.trim();
  if (expectedTeamId.length > 0 && teamId.length > 0 && teamId !== expectedTeamId) {
    return { kind: "ignore", reason: "team_mismatch" };
  }
  if (expectedTeamId.length > 0 && teamId.length === 0) {
    return { kind: "ignore", reason: "missing_team_id" };
  }

  const botUserId = ctx.routingConfig.botUserId.trim();
  if (botUserId.length > 0 && userId.toUpperCase() === botUserId.toUpperCase()) {
    return { kind: "ignore", reason: "own_bot" };
  }

  const channelId =
    readNonEmptyString(channelObj, "id") ??
    readNonEmptyString(containerObj, "channel_id") ??
    readNonEmptyString(payload, "channel_id");

  if (!isChannelAllowed(channelId, ctx.routingConfig)) {
    return { kind: "ignore", reason: "channel_not_allowed" };
  }

  const messageTs =
    readNonEmptyString(messageObj, "ts") ??
    readNonEmptyString(containerObj, "message_ts") ??
    readNonEmptyString(payload, "message_ts");
  const threadTs =
    readNonEmptyString(messageObj, "thread_ts") ??
    readNonEmptyString(containerObj, "thread_ts") ??
    messageTs;

  const actions = Array.isArray(payload.actions) ? payload.actions : [];
  const firstAction = actions.length > 0 ? asRecord(actions[0]) : undefined;
  const actionId =
    readNonEmptyString(firstAction, "action_id") ??
    readNonEmptyString(payload, "action_id");
  const selectedOption = asRecord(firstAction?.selected_option);
  const actionValue =
    readNonEmptyString(firstAction, "value") ??
    readNonEmptyString(selectedOption, "value") ??
    readNonEmptyString(payload, "value");
  const callbackId =
    readNonEmptyString(payload, "callback_id") ??
    readNonEmptyString(viewObj, "callback_id");
  const responseUrl = readNonEmptyString(payload, "response_url");
  const triggerId = readNonEmptyString(payload, "trigger_id");

  const event: SlackInteractiveEvent = {
    connectionId: ctx.connectionId,
    leaseSeq: ctx.leaseSeq,
    envelopeId: ctx.envelopeId,
    interactionType,
    teamId: teamId || expectedTeamId,
    userId,
    rawPayload: sanitizePayload(payload),
    receivedAt: ctx.receivedAt,
    ...(channelId !== undefined ? { channelId } : {}),
    ...(threadTs !== undefined ? { threadTs } : {}),
    ...(messageTs !== undefined ? { messageTs } : {}),
    ...(actionId !== undefined ? { actionId } : {}),
    ...(actionValue !== undefined ? { actionValue: redactSlackTokens(actionValue) } : {}),
    ...(callbackId !== undefined ? { callbackId } : {}),
    ...(responseUrl !== undefined ? { responseUrl } : {}),
    ...(triggerId !== undefined ? { triggerId } : {}),
  };

  return { kind: "emit", event };
}

/**
 * Parses and guards a Slack Socket Mode `slash_commands` envelope payload.
 * Enforces workspace team match, bot self-loop exclusion, channel scope, and token stripping.
 */
export function parseSlackSlashCommandPayload(
  rawPayload: unknown,
  ctx: SlackInteractionContext,
): SlackInteractionParseResult<SlackSlashCommandEvent> {
  const payload = asRecord(rawPayload);
  if (payload === undefined) {
    return { kind: "ignore", reason: "malformed_slash_command_payload" };
  }

  const command = readNonEmptyString(payload, "command");
  const channelId = readNonEmptyString(payload, "channel_id");
  const userId = readNonEmptyString(payload, "user_id");
  const teamId = readNonEmptyString(payload, "team_id") ?? "";
  const text = typeof payload.text === "string" ? payload.text.trim() : "";

  if (command === undefined || channelId === undefined || userId === undefined) {
    return { kind: "ignore", reason: "malformed_slash_command_fields" };
  }

  const expectedTeamId = ctx.routingConfig.teamId.trim();
  if (expectedTeamId.length > 0 && teamId.length > 0 && teamId !== expectedTeamId) {
    return { kind: "ignore", reason: "team_mismatch" };
  }
  if (expectedTeamId.length > 0 && teamId.length === 0) {
    return { kind: "ignore", reason: "missing_team_id" };
  }

  const botUserId = ctx.routingConfig.botUserId.trim();
  if (botUserId.length > 0 && userId.toUpperCase() === botUserId.toUpperCase()) {
    return { kind: "ignore", reason: "own_bot" };
  }

  if (!isChannelAllowed(channelId, ctx.routingConfig)) {
    return { kind: "ignore", reason: "channel_not_allowed" };
  }

  const responseUrl = readNonEmptyString(payload, "response_url");
  const triggerId = readNonEmptyString(payload, "trigger_id");

  const event: SlackSlashCommandEvent = {
    connectionId: ctx.connectionId,
    leaseSeq: ctx.leaseSeq,
    envelopeId: ctx.envelopeId,
    teamId: teamId || expectedTeamId,
    channelId,
    userId,
    command,
    text,
    rawPayload: sanitizePayload(payload),
    receivedAt: ctx.receivedAt,
    ...(responseUrl !== undefined ? { responseUrl } : {}),
    ...(triggerId !== undefined ? { triggerId } : {}),
  };

  return { kind: "emit", event };
}

/**
 * Parses either an `interactive` or `slash_commands` envelope payload into a
 * normalized {@link SlackSidecarEvent}, or returns `undefined` if ignored.
 */
export function buildInteractionSidecarEvent(
  kind: "interactive" | "slash_commands",
  payload: unknown,
  ctx: SlackInteractionContext,
): Extract<SlackSidecarEvent, { readonly type: "interactive" | "slash_command" }> | undefined {
  if (kind === "interactive") {
    const parsed = parseSlackInteractivePayload(payload, ctx);
    return parsed.kind === "emit" ? { type: "interactive", event: parsed.event } : undefined;
  }
  const parsed = parseSlackSlashCommandPayload(payload, ctx);
  return parsed.kind === "emit" ? { type: "slash_command", event: parsed.event } : undefined;
}
