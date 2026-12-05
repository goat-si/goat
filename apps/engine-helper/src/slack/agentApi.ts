/**
 * Agent and Assistant surfaces of the Slack Web API: `agents.sessions.setStatus` / `.rename`
 * (with the legacy `assistant.threads.setTitle` fallback), `assistant.threads.setStatus` /
 * `.setSuggestedPrompts`, and native streaming (`chat.startStream` / `appendStream` /
 * `stopStream`). Requests are validated before they reach Slack.
 */
import {
  asRecord,
  callSlackWebApi,
  isSlackNativeUnavailableError,
  optionalSlackId,
  optionalTs,
  requireSlackId,
  requireText,
  requireTs,
  SLACK_GENERIC_ID_PATTERN,
  SLACK_TS_VALUE_PATTERN,
  SlackApiError,
  slackCustomizeFields,
  SlackRequestValidationError,
  type SlackCustomizeOptions,
  type SlackWebApiContext,
} from "./webApi.ts";

const MAX_SLACK_TITLE_CHARS = 200;
const MAX_ASSISTANT_STATUS_CHARS = 255;
const MAX_LOADING_MESSAGES = 10;
const MAX_LOADING_MESSAGE_CHARS = 200;
const MAX_SUGGESTED_PROMPTS = 4;
const MAX_STREAM_CHUNKS = 100;
/** A native Slack stream stays open at most 10 minutes. */
export const SLACK_STREAM_MAX_LIFETIME_MS = 10 * 60_000;

/** Agent session lifecycle values accepted by `agents.sessions.setStatus` / `chat.stopStream`. */
export const SLACK_AGENT_SESSION_STATUSES = ["processing", "active", "suspended", "closed"] as const;
export type SlackAgentSessionStatus = (typeof SLACK_AGENT_SESSION_STATUSES)[number];

export type SlackStreamChunk = Readonly<Record<string, unknown>>;

function validateChunks(field: string, chunks: ReadonlyArray<SlackStreamChunk>): SlackStreamChunk[] {
  if (!Array.isArray(chunks) || chunks.length === 0 || chunks.length > MAX_STREAM_CHUNKS) {
    throw new SlackRequestValidationError(`${field} must hold 1-${MAX_STREAM_CHUNKS} chunks`);
  }
  for (const chunk of chunks) {
    const record = asRecord(chunk);
    if (record === undefined || typeof record.type !== "string" || record.type.length === 0) {
      throw new SlackRequestValidationError(`every ${field} entry needs a string type`);
    }
  }
  return [...chunks];
}

/** Exactly one of `markdown_text` / `chunks` (or neither when `optional`). */
function streamContent(
  method: string,
  content: { readonly markdownText?: string; readonly chunks?: ReadonlyArray<SlackStreamChunk> },
  optional: boolean,
): Record<string, unknown> {
  const hasText = content.markdownText !== undefined;
  const hasChunks = content.chunks !== undefined;
  if (hasText && hasChunks) {
    throw new SlackRequestValidationError(`${method}: send markdownText or chunks, never both`);
  }
  if (!hasText && !hasChunks) {
    if (optional) return {};
    throw new SlackRequestValidationError(`${method}: markdownText or chunks is required`);
  }
  if (hasText) {
    return { markdown_text: requireText("markdownText", content.markdownText) };
  }
  return { chunks: validateChunks("chunks", content.chunks ?? []) };
}

// ---------------------------------------------------------------------------------------------
// Agent sessions, Assistant threads, suggested prompts, rename
// ---------------------------------------------------------------------------------------------

export interface SlackAgentSetStatusParams extends SlackCustomizeOptions {
  readonly channelId: string;
  readonly threadTs?: string;
  readonly status: SlackAgentSessionStatus;
  readonly title?: string;
  readonly initiatorUserId?: string;
}

/** `agents.sessions.setStatus`: sets (and creates when missing) an agent session's lifecycle status. */
export async function callSlackAgentSetStatus(
  ctx: SlackWebApiContext,
  params: SlackAgentSetStatusParams,
): Promise<void> {
  const channelId = requireSlackId("channelId", params.channelId);
  if (!(SLACK_AGENT_SESSION_STATUSES as ReadonlyArray<string>).includes(params.status)) {
    throw new SlackRequestValidationError(
      `status must be one of ${SLACK_AGENT_SESSION_STATUSES.join(", ")}`,
    );
  }
  await callSlackWebApi(
    ctx,
    "agents.sessions.setStatus",
    {
      channel_id: channelId,
      thread_ts: optionalTs("threadTs", params.threadTs),
      status: params.status,
      title:
        params.title !== undefined
          ? requireText("title", params.title, MAX_SLACK_TITLE_CHARS)
          : undefined,
      initiator_user_id: optionalSlackId("initiatorUserId", params.initiatorUserId),
      ...slackCustomizeFields(params),
    },
    { channelId },
  );
}

export interface SlackAssistantSetStatusParams extends SlackCustomizeOptions {
  readonly channelId: string;
  readonly threadTs: string;
  /** Status line; an empty string clears it. */
  readonly status: string;
  /** 1-10 short lines Slack rotates while the status shows. */
  readonly loadingMessages?: ReadonlyArray<string>;
}

/**
 * `assistant.threads.setStatus`. Requires a non-empty `threadTs`: a status without a thread would
 * open a new Agent DM thread on the user's screen.
 */
export async function callSlackAssistantSetStatus(
  ctx: SlackWebApiContext,
  params: SlackAssistantSetStatusParams,
): Promise<void> {
  const channelId = requireSlackId("channelId", params.channelId);
  const threadTs = requireTs("threadTs", params.threadTs);
  if (typeof params.status !== "string" || params.status.length > MAX_ASSISTANT_STATUS_CHARS) {
    throw new SlackRequestValidationError(
      `status must be a string of at most ${MAX_ASSISTANT_STATUS_CHARS} characters`,
    );
  }
  let loadingMessages: string[] | undefined;
  if (params.loadingMessages !== undefined) {
    if (
      !Array.isArray(params.loadingMessages) ||
      params.loadingMessages.length < 1 ||
      params.loadingMessages.length > MAX_LOADING_MESSAGES
    ) {
      throw new SlackRequestValidationError(
        `loadingMessages must hold 1-${MAX_LOADING_MESSAGES} strings`,
      );
    }
    loadingMessages = params.loadingMessages.map((line) =>
      requireText("loadingMessages[]", line, MAX_LOADING_MESSAGE_CHARS),
    );
  }
  await callSlackWebApi(
    ctx,
    "assistant.threads.setStatus",
    {
      channel_id: channelId,
      thread_ts: threadTs,
      status: params.status,
      loading_messages: loadingMessages,
      ...slackCustomizeFields(params),
    },
    { channelId },
  );
}

export interface SlackSuggestedPrompt {
  readonly title: string;
  readonly message: string;
}

export interface SlackSetSuggestedPromptsParams {
  readonly channelId: string;
  readonly prompts: ReadonlyArray<SlackSuggestedPrompt>;
  readonly title?: string;
  /** Only for legacy Assistant threads; the Agent Messages tab takes prompts without a thread. */
  readonly threadTs?: string;
}

/** `assistant.threads.setSuggestedPrompts` with 1-4 prompts. */
export async function callSlackSetSuggestedPrompts(
  ctx: SlackWebApiContext,
  params: SlackSetSuggestedPromptsParams,
): Promise<void> {
  const channelId = requireSlackId("channelId", params.channelId);
  if (
    !Array.isArray(params.prompts) ||
    params.prompts.length < 1 ||
    params.prompts.length > MAX_SUGGESTED_PROMPTS
  ) {
    throw new SlackRequestValidationError(`prompts must hold 1-${MAX_SUGGESTED_PROMPTS} entries`);
  }
  const prompts = params.prompts.map((prompt) => {
    const record = asRecord(prompt);
    return {
      title: requireText("prompts[].title", record?.title),
      message: requireText("prompts[].message", record?.message),
    };
  });
  await callSlackWebApi(
    ctx,
    "assistant.threads.setSuggestedPrompts",
    {
      channel_id: channelId,
      prompts,
      title: params.title !== undefined ? requireText("title", params.title) : undefined,
      thread_ts: optionalTs("threadTs", params.threadTs),
    },
    { channelId },
  );
}

export interface SlackRenameSessionParams {
  readonly channelId: string;
  readonly threadTs?: string;
  readonly title: string;
}

export interface SlackRenameSessionResult {
  readonly via: "agents.sessions.rename" | "assistant.threads.setTitle";
}

/**
 * `agents.sessions.rename`; when Slack says the agent method is unavailable here and a thread is
 * known, retries once with legacy `assistant.threads.setTitle`.
 */
export async function callSlackRenameSession(
  ctx: SlackWebApiContext,
  params: SlackRenameSessionParams,
): Promise<SlackRenameSessionResult> {
  const channelId = requireSlackId("channelId", params.channelId);
  const threadTs = optionalTs("threadTs", params.threadTs);
  const title = requireText("title", params.title, MAX_SLACK_TITLE_CHARS);
  try {
    await callSlackWebApi(
      ctx,
      "agents.sessions.rename",
      { channel_id: channelId, thread_ts: threadTs, title },
      { channelId },
    );
    return { via: "agents.sessions.rename" };
  } catch (error: unknown) {
    if (!isSlackNativeUnavailableError(error) || threadTs === undefined) throw error;
  }
  await callSlackWebApi(
    ctx,
    "assistant.threads.setTitle",
    { channel_id: channelId, thread_ts: threadTs, title },
    { channelId },
  );
  return { via: "assistant.threads.setTitle" };
}

// ---------------------------------------------------------------------------------------------
// Native streaming
// ---------------------------------------------------------------------------------------------

export type SlackTaskDisplayMode = "timeline" | "plan";

export interface SlackStartStreamParams extends SlackCustomizeOptions {
  readonly channel: string;
  readonly threadTs: string;
  /** Required (with `recipientUserId`) outside app DMs; dropped in DMs (`D…` channels). */
  readonly recipientTeamId?: string;
  readonly recipientUserId?: string;
  readonly markdownText?: string;
  readonly chunks?: ReadonlyArray<SlackStreamChunk>;
  readonly taskDisplayMode?: SlackTaskDisplayMode;
}

export interface SlackStreamHandle {
  readonly channel: string;
  readonly ts: string;
}

function isDirectMessageChannel(channelId: string): boolean {
  return channelId.startsWith("D");
}

/** `chat.startStream`: opens a streamed reply in a thread (DMs and channels). */
export async function callSlackStartStream(
  ctx: SlackWebApiContext,
  params: SlackStartStreamParams,
): Promise<SlackStreamHandle> {
  const channel = requireSlackId("channel", params.channel);
  const threadTs = requireTs("threadTs", params.threadTs);
  let recipients: Record<string, unknown> = {};
  if (!isDirectMessageChannel(channel)) {
    if (params.recipientTeamId === undefined || params.recipientUserId === undefined) {
      throw new SlackRequestValidationError(
        "chat.startStream outside a DM needs recipientTeamId and recipientUserId",
      );
    }
    recipients = {
      recipient_team_id: requireSlackId("recipientTeamId", params.recipientTeamId),
      recipient_user_id: requireSlackId("recipientUserId", params.recipientUserId),
    };
  }
  if (
    params.taskDisplayMode !== undefined &&
    params.taskDisplayMode !== "timeline" &&
    params.taskDisplayMode !== "plan"
  ) {
    throw new SlackRequestValidationError("taskDisplayMode must be timeline or plan");
  }
  const record = await callSlackWebApi(
    ctx,
    "chat.startStream",
    {
      channel,
      thread_ts: threadTs,
      ...recipients,
      ...streamContent("chat.startStream", params, true),
      task_display_mode: params.taskDisplayMode,
      ...slackCustomizeFields(params),
    },
    { channelId: channel },
  );
  const ts = typeof record.ts === "string" ? record.ts : "";
  if (!SLACK_TS_VALUE_PATTERN.test(ts)) {
    throw new SlackApiError("chat.startStream", "invalid_response", "chat.startStream returned no ts");
  }
  const answeredChannel =
    typeof record.channel === "string" && SLACK_GENERIC_ID_PATTERN.test(record.channel)
      ? record.channel
      : channel;
  return { channel: answeredChannel, ts };
}

export interface SlackAppendStreamParams {
  readonly channel: string;
  readonly ts: string;
  readonly markdownText?: string;
  readonly chunks?: ReadonlyArray<SlackStreamChunk>;
}

/** `chat.appendStream`: adds markdown text or chunks to an open stream. */
export async function callSlackAppendStream(
  ctx: SlackWebApiContext,
  params: SlackAppendStreamParams,
): Promise<void> {
  const channel = requireSlackId("channel", params.channel);
  await callSlackWebApi(ctx, "chat.appendStream", {
    channel,
    ts: requireTs("ts", params.ts),
    ...streamContent("chat.appendStream", params, false),
  });
}

export interface SlackStopStreamParams {
  readonly channel: string;
  readonly ts: string;
  readonly markdownText?: string;
  readonly chunks?: ReadonlyArray<SlackStreamChunk>;
  readonly blocks?: ReadonlyArray<Readonly<Record<string, unknown>>>;
  readonly metadata?: Readonly<Record<string, unknown>>;
  readonly sessionStatus?: SlackAgentSessionStatus;
}

/** `chat.stopStream`: finalizes a stream, optionally with last content, blocks and a session status. */
export async function callSlackStopStream(
  ctx: SlackWebApiContext,
  params: SlackStopStreamParams,
): Promise<void> {
  const channel = requireSlackId("channel", params.channel);
  if (
    params.sessionStatus !== undefined &&
    !(SLACK_AGENT_SESSION_STATUSES as ReadonlyArray<string>).includes(params.sessionStatus)
  ) {
    throw new SlackRequestValidationError(
      `sessionStatus must be one of ${SLACK_AGENT_SESSION_STATUSES.join(", ")}`,
    );
  }
  if (params.blocks !== undefined && !Array.isArray(params.blocks)) {
    throw new SlackRequestValidationError("blocks must be an array");
  }
  if (params.metadata !== undefined && asRecord(params.metadata) === undefined) {
    throw new SlackRequestValidationError("metadata must be an object");
  }
  await callSlackWebApi(ctx, "chat.stopStream", {
    channel,
    ts: requireTs("ts", params.ts),
    ...streamContent("chat.stopStream", params, true),
    blocks: params.blocks,
    metadata: params.metadata,
    session_status: params.sessionStatus,
  });
}
