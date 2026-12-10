/**
 * Wire protocol, bridge, and injected-transport types for the Slack Socket Mode sidecar.
 *
 * All errors and diagnostic text emitted by the sidecar pass through {@link redactSlackTokens}
 * so app (`xapp-`), bot/user (`xox*-`), and Bearer credentials never escape into host logs.
 */

export type SlackSocketEnvelopeType =
  | "hello"
  | "disconnect"
  | "events_api"
  | "interactive"
  | "slash_commands";

export interface SlackSocketHelloEnvelope {
  readonly type: "hello";
  readonly num_connections?: number;
  readonly debug_info?: Readonly<Record<string, unknown>>;
  readonly connection_info?: {
    readonly app_id?: string;
    readonly approximate_connection_time?: number;
  };
}

export interface SlackSocketDisconnectEnvelope {
  readonly type: "disconnect";
  readonly reason: "refresh_requested" | "warning" | "link_disabled" | (string & {});
  readonly debug_info?: Readonly<Record<string, unknown>>;
}

export interface SlackFileObject {
  readonly id: string;
  readonly name?: string;
  readonly title?: string;
  readonly mimetype?: string;
  readonly filetype?: string;
  readonly size?: number;
  readonly url_private?: string;
  readonly url_private_download?: string;
  readonly permalink?: string;
  readonly mode?: string;
}

export interface SlackMessageEvent {
  readonly type: "message";
  readonly channel?: string;
  readonly channel_type?: string;
  readonly user?: string;
  readonly bot_id?: string;
  readonly bot_profile?: unknown;
  readonly subtype?: string;
  readonly hidden?: boolean;
  readonly text?: string;
  readonly blocks?: unknown;
  readonly ts?: string;
  readonly thread_ts?: string;
  readonly client_msg_id?: string;
  readonly team?: string;
  readonly user_team?: string;
  readonly source_team?: string;
  readonly files?: ReadonlyArray<SlackFileObject>;
}

export interface SlackAppMentionEvent {
  readonly type: "app_mention";
  readonly channel?: string;
  readonly channel_type?: string;
  readonly user?: string;
  readonly bot_id?: string;
  readonly bot_profile?: unknown;
  readonly subtype?: string;
  readonly hidden?: boolean;
  readonly text?: string;
  readonly blocks?: unknown;
  readonly ts?: string;
  readonly thread_ts?: string;
  readonly client_msg_id?: string;
  readonly team?: string;
  readonly user_team?: string;
  readonly source_team?: string;
  readonly files?: ReadonlyArray<SlackFileObject>;
}

export interface SlackTokensRevokedEvent {
  readonly type: "tokens_revoked";
  readonly tokens?: {
    readonly bot?: ReadonlyArray<string>;
    readonly oauth?: ReadonlyArray<string>;
  };
}

export interface SlackAppUninstalledEvent {
  readonly type: "app_uninstalled";
}

export type SlackKnownEvent =
  | SlackMessageEvent
  | SlackAppMentionEvent
  | SlackTokensRevokedEvent
  | SlackAppUninstalledEvent;

export interface SlackEventCallback {
  readonly type: "event_callback";
  readonly team_id: string;
  readonly api_app_id?: string;
  readonly event_id: string;
  readonly event_time?: number;
  readonly event: SlackKnownEvent | Readonly<Record<string, unknown>>;
  readonly authorizations?: ReadonlyArray<Readonly<Record<string, unknown>>>;
}

export interface SlackSocketEventsApiEnvelope {
  readonly type: "events_api";
  readonly envelope_id: string;
  readonly payload: SlackEventCallback | Readonly<Record<string, unknown>>;
  readonly accepts_response_payload?: boolean;
  readonly retry_attempt?: number;
  readonly retry_reason?: string;
}

export interface SlackSocketInteractiveEnvelope {
  readonly type: "interactive";
  readonly envelope_id: string;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly accepts_response_payload?: boolean;
  readonly retry_attempt?: number;
  readonly retry_reason?: string;
}

export interface SlackSocketSlashCommandEnvelope {
  readonly type: "slash_commands";
  readonly envelope_id: string;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly accepts_response_payload?: boolean;
  readonly retry_attempt?: number;
  readonly retry_reason?: string;
}

export type SlackSocketEnvelope =
  | SlackSocketHelloEnvelope
  | SlackSocketDisconnectEnvelope
  | SlackSocketEventsApiEnvelope
  | SlackSocketInteractiveEnvelope
  | SlackSocketSlashCommandEnvelope;

export interface SlackSocketAck {
  readonly envelope_id: string;
  readonly payload?: Readonly<Record<string, unknown>>;
}

export type SlackLeaseKey = `slack.socket/${string}`;

export interface SlackLeaseFence {
  readonly connectionId: string;
  readonly leaseKey: SlackLeaseKey;
  readonly leaseSeq: number;
  readonly expiresAtMs?: number;
}

export function makeSlackLeaseKey(connectionId: string): SlackLeaseKey {
  return `slack.socket/${connectionId}`;
}

export function createSlackLeaseFence(
  connectionId: string,
  leaseSeq: number,
  expiresAtMs?: number,
): SlackLeaseFence {
  return {
    connectionId,
    leaseKey: makeSlackLeaseKey(connectionId),
    leaseSeq,
    ...(expiresAtMs !== undefined ? { expiresAtMs } : {}),
  };
}

export interface SlackReplyAddress {
  readonly channelId: string;
  readonly threadTs?: string;
  readonly teamId?: string;
  readonly replyBroadcast?: boolean;
}

export type SlackAttachmentRejectReason =
  | "disallowed_url"
  | "invalid_size"
  | "size_exceeded"
  | "blocked_type"
  | "disallowed_mime"
  | "count_exceeded"
  | "total_size_exceeded";

export interface SlackSanitizedAttachment {
  readonly id: string;
  readonly filename: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
  readonly downloadUrl: string;
  readonly title?: string;
}

export interface SlackRejectedAttachment {
  readonly id: string;
  readonly filename: string;
  readonly reason: SlackAttachmentRejectReason;
  readonly detail: string;
}

export interface SlackInboundDedupMetadata {
  readonly eventId: string;
  readonly clientMsgId?: string;
  readonly messageTs: string;
  readonly threadTs?: string;
  readonly channelId: string;
  readonly userId: string;
  readonly teamId: string;
  readonly messageKey: string;
  readonly dedupeKey: string;
  readonly conversationKey: string;
}

export type SlackInboundSurface = "dm" | "mention" | "thread";

export interface SlackInboundEnvelope {
  readonly connectionId: string;
  readonly leaseSeq: number;
  readonly envelopeId: string;
  readonly messageKey: string;
  readonly isDirectMessage: boolean;
  readonly surface: SlackInboundSurface;
  readonly text: string;
  readonly rawText: string;
  readonly replyAddress: SlackReplyAddress;
  readonly dedup: SlackInboundDedupMetadata;
  readonly attachments: ReadonlyArray<SlackSanitizedAttachment>;
  readonly rejectedAttachments: ReadonlyArray<SlackRejectedAttachment>;
  readonly receivedAt: string;
}

export interface SlackOutboundMessage {
  readonly leaseSeq: number;
  readonly replyAddress: SlackReplyAddress;
  readonly text: string;
  readonly mentionUserId?: string;
  readonly blocks?: ReadonlyArray<Readonly<Record<string, unknown>>>;
  readonly unfurlLinks?: boolean;
  readonly unfurlMedia?: boolean;
  readonly formatMrkdwn?: boolean;
  /**
   * Posts the reply as one Block Kit `markdown` block (with a plain `text` fallback) when it fits
   * Slack's 12,000-character markdown budget; falls back to classic chunked mrkdwn when it does
   * not fit or Slack rejects the block.
   */
  readonly useMarkdownBlock?: boolean;
  /** `chat:write.customize` overrides. */
  readonly username?: string;
  readonly iconUrl?: string;
  readonly iconEmoji?: string;
}

export type SlackDeliveryOutcome = "delivered" | "partial_unknown";

/** How a delivered reply was rendered: one markdown block, or classic mrkdwn text chunks. */
export type SlackMessageFormat = "markdown_block" | "mrkdwn";

export interface SlackOutboundDeliveredResult {
  readonly ok: true;
  readonly deliveryOutcome: "delivered";
  readonly retryable: false;
  readonly channelId: string;
  readonly threadTs?: string;
  readonly timestamps: ReadonlyArray<string>;
  readonly messageTsList: ReadonlyArray<string>;
  readonly firstTs: string;
  readonly chunksSent: number;
  readonly format?: SlackMessageFormat;
  /** Why a requested markdown block fell back to mrkdwn (a Slack error code or `markdown_too_long`). */
  readonly markdownFallback?: string;
}

export interface SlackOutboundPartialResult {
  readonly ok: false;
  readonly deliveryOutcome: "partial_unknown";
  readonly retryable: false;
  readonly channelId: string;
  readonly threadTs?: string;
  readonly timestamps: ReadonlyArray<string>;
  readonly messageTsList: ReadonlyArray<string>;
  readonly firstTs: string;
  readonly chunksSent: number;
  readonly failedChunkIndex: number;
  readonly error: string;
}

export type SlackOutboundResult = SlackOutboundDeliveredResult | SlackOutboundPartialResult;

export type SlackSidecarState =
  | "idle"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "lease_lost"
  | "stopped"
  | "error";

export interface SlackSidecarStatus {
  readonly connectionId: string;
  readonly leaseKey: SlackLeaseKey;
  readonly leaseSeq: number;
  readonly state: SlackSidecarState;
  readonly approximateConnectionTime?: number;
  readonly reconnectAttempt: number;
  readonly lastError?: string;
  readonly lastConnectedAt?: string;
  readonly disconnectedReason?: string;
}

/**
 * The user pressed Stop on an agent session (or Slack ended a runaway one). Slack does not move
 * the session out of `processing` itself: the host cancels the work, then sets a status.
 */
export interface SlackAgentSessionStoppedNotice {
  readonly teamId: string;
  readonly channelId: string;
  readonly threadTs?: string;
  readonly userId?: string;
  readonly eventId: string;
  /** Streaming messages Slack stopped (may be empty). */
  readonly streamingMessageTs: ReadonlyArray<string>;
}

export type SlackSurfaceKind = "agent_messages_tab" | "assistant_thread";

/** A user opened the agent's Messages tab, or a legacy Assistant thread started. */
export interface SlackSurfaceOpenedNotice {
  readonly surface: SlackSurfaceKind;
  readonly teamId: string;
  readonly channelId: string;
  readonly threadTs?: string;
  readonly userId: string;
  readonly eventId: string;
  /** The channel the user was viewing when they opened an Assistant thread, when Slack says. */
  readonly contextChannelId?: string;
}

/**
 * One validated `block_actions` click. The host checks actor, workspace, channel, thread and
 * expiry against what it posted before acting on it.
 */
export interface SlackInteractionNotice {
  readonly kind: "block_actions";
  readonly teamId: string;
  readonly userId: string;
  readonly channelId: string;
  readonly messageTs: string;
  readonly threadTs?: string;
  readonly actionId: string;
  readonly value: string;
  readonly blockId?: string;
  readonly actionTs?: string;
  readonly triggerId: string;
}

interface SlackConnectionScoped {
  readonly connectionId: string;
  readonly leaseSeq: number;
}

export type SlackAgentSessionStoppedEvent = SlackConnectionScoped &
  SlackAgentSessionStoppedNotice & { readonly type: "agent_session_stopped" };

export type SlackSurfaceOpenedEvent = SlackConnectionScoped &
  SlackSurfaceOpenedNotice & { readonly type: "surface_opened" };

export type SlackInteractionEvent = SlackConnectionScoped &
  SlackInteractionNotice & { readonly type: "interaction"; readonly envelopeId: string };

export type SlackSidecarEvent =
  | { readonly type: "status"; readonly status: SlackSidecarStatus }
  | { readonly type: "inbound"; readonly envelope: SlackInboundEnvelope }
  | { readonly type: "ack"; readonly envelopeId: string; readonly duplicate: boolean }
  | SlackAgentSessionStoppedEvent
  | SlackSurfaceOpenedEvent
  | SlackInteractionEvent
  | {
      readonly type: "disconnect_notice";
      readonly connectionId: string;
      readonly reason: string;
      readonly reconnecting: boolean;
    }
  | {
      readonly type: "lease_updated";
      readonly previousSeq: number;
      readonly lease: SlackLeaseFence;
    }
  | {
      readonly type: "lease_lost";
      readonly connectionId: string;
      readonly leaseKey: SlackLeaseKey;
      readonly leaseSeq: number;
      readonly reason: string;
    }
  | {
      readonly type: "revocation";
      readonly connectionId: string;
      readonly kind: "tokens_revoked" | "app_uninstalled";
      readonly eventTime?: number;
    }
  | {
      readonly type: "error";
      readonly connectionId: string;
      readonly code: string;
      readonly message: string;
      readonly retryable: boolean;
    };

export const SLACK_WS_CONNECTING = 0;
export const SLACK_WS_OPEN = 1;
export const SLACK_WS_CLOSING = 2;
export const SLACK_WS_CLOSED = 3;

export interface SlackWebSocketCloseEvent {
  readonly code: number;
  readonly reason: string;
  readonly wasClean?: boolean;
}

export interface SlackWebSocketMessageEvent {
  readonly data: unknown;
}

export interface SlackWebSocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: SlackWebSocketMessageEvent) => void): void;
  addEventListener(type: "close", listener: (event: SlackWebSocketCloseEvent) => void): void;
  addEventListener(type: "error", listener: (event: unknown) => void): void;
  removeEventListener?(type: "open", listener: () => void): void;
  removeEventListener?(type: "message", listener: (event: SlackWebSocketMessageEvent) => void): void;
  removeEventListener?(type: "close", listener: (event: SlackWebSocketCloseEvent) => void): void;
  removeEventListener?(type: "error", listener: (event: unknown) => void): void;
}

export type SlackWebSocketFactory = (url: string) => SlackWebSocketLike | Promise<SlackWebSocketLike>;

export interface SlackHttpHeadersLike {
  get(name: string): string | null;
}

export interface SlackHttpResponse {
  readonly status: number;
  readonly ok: boolean;
  readonly headers: SlackHttpHeadersLike;
  text(): Promise<string>;
  json(): Promise<unknown>;
  /** Raw body bytes (file downloads). */
  arrayBuffer?(): Promise<ArrayBuffer>;
  /** Streaming body (file downloads read it with a byte cap). */
  readonly body?: ReadableStream<Uint8Array> | null;
}

export interface SlackHttpRequestInit {
  readonly method: string;
  readonly headers?: Readonly<Record<string, string>>;
  readonly body?: string;
  /** Raw request bytes (file uploads); sent instead of `body`. */
  readonly bodyBytes?: Uint8Array<ArrayBuffer>;
  readonly signal?: AbortSignal;
  /** File downloads pass `manual` so every redirect target is checked before it is followed. */
  readonly redirect?: "follow" | "manual" | "error";
}

export type SlackHttpFetch = (
  url: string,
  init: SlackHttpRequestInit,
) => Promise<SlackHttpResponse>;

export interface SlackClock {
  now(): number;
  setTimeout(callback: () => void, delayMs: number): unknown;
  clearTimeout(handle: unknown): void;
}

export const defaultSlackClock: SlackClock = {
  now: () => Date.now(),
  setTimeout: (callback, delayMs) => globalThis.setTimeout(callback, delayMs),
  clearTimeout: (handle) => {
    globalThis.clearTimeout(handle as ReturnType<typeof globalThis.setTimeout>);
  },
};

const SLACK_ROTATED_TOKEN_PATTERN = /\bxoxe\.xox[abprs]-[A-Za-z0-9-]+/g;
const SLACK_OAUTH_TOKEN_PATTERN = /\bxox[abprse]-[A-Za-z0-9-]+/g;
const SLACK_APP_TOKEN_PATTERN = /\bxapp-[A-Za-z0-9-]+/g;
const BEARER_HEADER_PATTERN = /\bBearer\s+[^\s"'`,;)}\]]+/gi;
const AUTHORIZATION_HEADER_PATTERN = /\b(Authorization\s*:\s*)[^\r\n"']+/gi;
const SLACK_TICKET_QUERY_PATTERN = /([?&]ticket=)[^&\s"']+/gi;

/**
 * Redacts Slack OAuth (`xox*-`), app-level (`xapp-`), Socket Mode ticket params,
 * and `Bearer` / `Authorization` header values from logs and error strings.
 */
export function redactSlackTokens(text: string): string {
  return text
    .replace(SLACK_ROTATED_TOKEN_PATTERN, "[redacted-slack-token]")
    .replace(SLACK_OAUTH_TOKEN_PATTERN, "[redacted-slack-token]")
    .replace(SLACK_APP_TOKEN_PATTERN, "[redacted-slack-app-token]")
    .replace(BEARER_HEADER_PATTERN, "Bearer [redacted]")
    .replace(AUTHORIZATION_HEADER_PATTERN, "$1[redacted]")
    .replace(SLACK_TICKET_QUERY_PATTERN, "$1[redacted]");
}

/** Converts an unknown error to a redacted diagnostic string. */
export function redactSlackError(error: unknown): string {
  if (error instanceof Error) {
    return redactSlackTokens(error.message || error.name);
  }
  return redactSlackTokens(String(error));
}
