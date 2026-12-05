/**
 * Routing for Slack's agent and AI-app signals: `agent_session_stopped`, the Messages tab opening
 * (`app_home_opened`, `tab: "messages"`), legacy `assistant_thread_started`, and `block_actions`
 * clicks from Socket Mode `interactive` envelopes. Every id and timestamp is validated; anything
 * malformed is dropped.
 */
import type {
  SlackAgentSessionStoppedNotice,
  SlackInteractionNotice,
  SlackSurfaceOpenedNotice,
} from "./types.ts";

const SLACK_ID_PATTERN = /^[A-Z0-9]{2,32}$/;
const SLACK_TS_PATTERN = /^\d{1,12}\.\d{1,9}$/;

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function readString(record: Record<string, unknown>, key: string): string | undefined {
  const value = record[key];
  return typeof value === "string" ? value : undefined;
}

const MAX_ACTION_ID_CHARS = 255;
const MAX_ACTION_VALUE_CHARS = 2000;
const MAX_TRIGGER_ID_CHARS = 255;

function readTs(record: Record<string, unknown> | undefined, key: string): string | undefined {
  const value = record === undefined ? undefined : readString(record, key);
  return value !== undefined && SLACK_TS_PATTERN.test(value) ? value : undefined;
}

/** "invalid" when present but malformed, undefined when absent. */
function optionalTsField(
  record: Record<string, unknown>,
  key: string,
): string | undefined | "invalid" {
  const value = record[key];
  if (value === undefined || value === null || value === "") return undefined;
  return typeof value === "string" && SLACK_TS_PATTERN.test(value) ? value : "invalid";
}

/** `agent_session_stopped`: undefined when malformed. */
export function parseAgentSessionStopped(
  event: Record<string, unknown>,
  teamId: string,
  eventId: string,
): SlackAgentSessionStoppedNotice | undefined {
  const channelId = readString(event, "channel");
  if (channelId === undefined || !SLACK_ID_PATTERN.test(channelId)) return undefined;
  const threadTs = optionalTsField(event, "thread_ts");
  if (threadTs === "invalid") return undefined;
  const userId = readString(event, "user");
  if (userId !== undefined && !SLACK_ID_PATTERN.test(userId)) return undefined;
  const rawStreaming = Array.isArray(event.streaming_message_ts) ? event.streaming_message_ts : [];
  const streamingMessageTs = rawStreaming.filter(
    (value): value is string => typeof value === "string" && SLACK_TS_PATTERN.test(value),
  );
  return {
    teamId,
    channelId,
    ...(threadTs !== undefined ? { threadTs } : {}),
    ...(userId !== undefined ? { userId } : {}),
    eventId,
    streamingMessageTs,
  };
}

/** `app_home_opened` on the Messages tab: undefined when malformed. */
export function parseMessagesTabOpened(
  event: Record<string, unknown>,
  teamId: string,
  eventId: string,
): SlackSurfaceOpenedNotice | undefined {
  const channelId = readString(event, "channel");
  const userId = readString(event, "user");
  if (
    channelId === undefined ||
    !SLACK_ID_PATTERN.test(channelId) ||
    userId === undefined ||
    !SLACK_ID_PATTERN.test(userId)
  ) {
    return undefined;
  }
  return { surface: "agent_messages_tab", teamId, channelId, userId, eventId };
}

/** Legacy `assistant_thread_started`: undefined when malformed. */
export function parseAssistantThreadStarted(
  event: Record<string, unknown>,
  teamId: string,
  eventId: string,
): SlackSurfaceOpenedNotice | undefined {
  const thread = asRecord(event.assistant_thread);
  if (thread === undefined) return undefined;
  const channelId = readString(thread, "channel_id");
  const userId = readString(thread, "user_id");
  const threadTs = readTs(thread, "thread_ts");
  if (
    channelId === undefined ||
    !SLACK_ID_PATTERN.test(channelId) ||
    userId === undefined ||
    !SLACK_ID_PATTERN.test(userId) ||
    threadTs === undefined
  ) {
    return undefined;
  }
  const contextChannel = readString(asRecord(thread.context) ?? {}, "channel_id");
  return {
    surface: "assistant_thread",
    teamId,
    channelId,
    threadTs,
    userId,
    eventId,
    ...(contextChannel !== undefined && SLACK_ID_PATTERN.test(contextChannel)
      ? { contextChannelId: contextChannel }
      : {}),
  };
}

export type SlackInteractionIgnoreReason =
  | "missing_expected_team"
  | "unsupported_interaction"
  | "malformed"
  | "team_mismatch"
  | "external_user";

export type SlackInteractionDecision =
  | { readonly kind: "interaction"; readonly interaction: SlackInteractionNotice }
  | { readonly kind: "ignore"; readonly reason: SlackInteractionIgnoreReason };

/**
 * Validates a Socket Mode interactive payload. Only well-formed `block_actions` clicks on a
 * message in the expected workspace pass; the first action is reported. The host still checks
 * actor, channel, thread and expiry against what it posted.
 */
export function routeSlackInteraction(
  payload: unknown,
  config: { readonly teamId: string; readonly allowExternalUsers?: boolean },
): SlackInteractionDecision {
  const ignore = (reason: SlackInteractionIgnoreReason): SlackInteractionDecision => ({
    kind: "ignore",
    reason,
  });
  const expectedTeamId = typeof config.teamId === "string" ? config.teamId.trim() : "";
  if (!SLACK_ID_PATTERN.test(expectedTeamId)) return ignore("missing_expected_team");

  const record = asRecord(payload);
  if (record === undefined || record.type !== "block_actions") {
    return ignore("unsupported_interaction");
  }
  const team = asRecord(record.team);
  const user = asRecord(record.user);
  const channel = asRecord(record.channel);
  const message = asRecord(record.message);
  const actions = Array.isArray(record.actions) ? record.actions : [];
  const action = asRecord(actions[0]);
  const teamId = team === undefined ? undefined : readString(team, "id");
  const userId = user === undefined ? undefined : readString(user, "id");
  const channelId = channel === undefined ? undefined : readString(channel, "id");
  const messageTs = readTs(message, "ts");
  const threadTs = message === undefined ? "invalid" : optionalTsField(message, "thread_ts");
  const actionId = action === undefined ? undefined : readString(action, "action_id");
  const value = action === undefined ? undefined : readString(action, "value");
  const triggerId = readString(record, "trigger_id");

  if (
    teamId === undefined ||
    !SLACK_ID_PATTERN.test(teamId) ||
    userId === undefined ||
    !SLACK_ID_PATTERN.test(userId) ||
    channelId === undefined ||
    !SLACK_ID_PATTERN.test(channelId) ||
    messageTs === undefined ||
    threadTs === "invalid" ||
    actionId === undefined ||
    actionId.length === 0 ||
    actionId.length > MAX_ACTION_ID_CHARS ||
    value === undefined ||
    value.length > MAX_ACTION_VALUE_CHARS ||
    triggerId === undefined ||
    triggerId.length === 0 ||
    triggerId.length > MAX_TRIGGER_ID_CHARS
  ) {
    return ignore("malformed");
  }
  if (teamId !== expectedTeamId) return ignore("team_mismatch");
  const userTeam = user === undefined ? undefined : readString(user, "team_id");
  if (!config.allowExternalUsers && userTeam !== undefined && userTeam !== teamId) {
    return ignore("external_user");
  }

  const blockId = action === undefined ? undefined : readString(action, "block_id");
  const actionTs = action === undefined ? undefined : readString(action, "action_ts");
  return {
    kind: "interaction",
    interaction: {
      kind: "block_actions",
      teamId,
      userId,
      channelId,
      messageTs,
      ...(threadTs !== undefined ? { threadTs } : {}),
      actionId,
      value,
      ...(blockId !== undefined && blockId.length > 0 && blockId.length <= MAX_ACTION_ID_CHARS
        ? { blockId }
        : {}),
      ...(actionTs !== undefined && SLACK_TS_PATTERN.test(actionTs) ? { actionTs } : {}),
      triggerId,
    },
  };
}
