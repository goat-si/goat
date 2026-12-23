import { isRecord, readStringField } from "./crypto.ts";
import type { NormalizedInboundEvent } from "./types.ts";

// The same shapes and limits as the host's own Slack connection
// (crates/goat2-host-channels/src/slack_native/{validate,agent_routing}.rs).
const SLACK_ID_RE = /^[A-Z0-9]{2,32}$/;
const SLACK_TS_RE = /^\d{1,12}\.\d{1,9}$/;
const MAX_SLACK_NAME_CHARS = 255;
const MAX_SLACK_VALUE_CHARS = 2_000;
// The bridge's own limit: the host's connection has none.
const MAX_STREAMING_MESSAGES = 50;

type EventFields = Partial<NormalizedInboundEvent>;

/** The value when it matches, undefined when Slack sent none, null when it is malformed. */
function optional(source: Record<string, unknown>, key: string, shape: RegExp): string | undefined | null {
  const value = source[key];
  if (value === undefined || value === null || value === "") return undefined;
  return typeof value === "string" && shape.test(value) ? value : null;
}

function name(source: Record<string, unknown>, key: string): string | undefined {
  const value = readStringField(source, key);
  return value !== undefined && value.length > 0 && value.length <= MAX_SLACK_NAME_CHARS ? value : undefined;
}

/**
 * Reads an `agent_session_stopped` event: the person pressed Stop on a running answer. Null when the channel, thread or
 * user is malformed, because a Stop that lost its thread could stop another conversation.
 */
export function parseSlackSessionStopped(event: Record<string, unknown>): EventFields | null {
  const channelId = optional(event, "channel", SLACK_ID_RE);
  const threadId = optional(event, "thread_ts", SLACK_TS_RE);
  const senderId = optional(event, "user", SLACK_ID_RE);
  if (!channelId || threadId === null || senderId === null) return null;
  const eventTs = optional(event, "event_ts", SLACK_TS_RE);
  const streams = Array.isArray(event["streaming_message_ts"]) ? event["streaming_message_ts"] : [];
  return {
    kind: "agent_session_stopped",
    eventType: "agent_session_stopped",
    channelId,
    ...(threadId !== undefined ? { threadId } : {}),
    ...(senderId !== undefined ? { senderId } : {}),
    ...(eventTs ? { eventTs } : {}),
    streamingMessageTs: streams
      .filter((ts): ts is string => typeof ts === "string" && SLACK_TS_RE.test(ts))
      .slice(0, MAX_STREAMING_MESSAGES),
  };
}

/**
 * Reads which button of which message was clicked in a `block_actions` payload. Null when a part the host needs is
 * missing or malformed. Never reads `response_url`, the message text or its blocks.
 */
export function parseSlackClick(payload: Record<string, unknown>): EventFields | null {
  if (payload["type"] !== "block_actions") return null;
  const { user, channel, message, actions } = payload;
  const action: unknown = Array.isArray(actions) ? actions[0] : undefined;
  if (!isRecord(user) || !isRecord(channel) || !isRecord(message) || !isRecord(action)) return null;
  const messageId = optional(message, "ts", SLACK_TS_RE);
  const threadId = optional(message, "thread_ts", SLACK_TS_RE);
  const senderTeamId = optional(user, "team_id", SLACK_ID_RE);
  const actionId = name(action, "action_id");
  const value = readStringField(action, "value");
  if (
    !optional(user, "id", SLACK_ID_RE) ||
    !optional(channel, "id", SLACK_ID_RE) ||
    name(payload, "trigger_id") === undefined ||
    !messageId ||
    threadId === null ||
    senderTeamId === null ||
    actionId === undefined ||
    value === undefined ||
    value.length > MAX_SLACK_VALUE_CHARS
  ) {
    return null;
  }
  const blockId = name(action, "block_id");
  const actionTs = optional(action, "action_ts", SLACK_TS_RE);
  return {
    eventType: "block_actions",
    messageId,
    ...(threadId !== undefined ? { threadId } : {}),
    ...(senderTeamId !== undefined ? { senderTeamId } : {}),
    action_id: actionId,
    value,
    ...(blockId !== undefined ? { blockId } : {}),
    ...(actionTs ? { actionTs } : {}),
  };
}
