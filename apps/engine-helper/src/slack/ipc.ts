/**
 * Slack JSONL IPC for the host: one engine-helper process started by the Rust host for Slack runs
 * the Socket Mode sidecars and answers `slack/*` requests on the same stdio protocol as the engine
 * methods (`{id, method, params}` in, `{id, result}` / `{id, error}` and `{event}` out).
 *
 * Tokens arrive only in request params (never argv or env) and never leave in a response, an
 * event or a log line. An inbound Slack message is handed to the host as a `slack_inbound` event;
 * the sidecar ACKs Slack only after the host answers `slack/inbound_result` with `ok: true`, which
 * it sends after the message is committed to the bot log and the dedup store.
 */
import { randomUUID } from "node:crypto";
import { rename, rm, writeFile } from "node:fs/promises";
import { isAbsolute } from "node:path";

import {
  SlackHttp429Error,
  SlackRateLimitExceededError,
  SlackRateLimitQueue,
  SlackSidecarShutdownError,
} from "./rateLimiter.ts";
import { SlackSocketSidecar, type SlackSocketSidecarOptions } from "./socketBridge.ts";
import {
  buildSlackAppManifest,
  encodeSlackManifestDeepLink,
  renderSlackManifestYaml,
} from "./manifest.ts";
import { SlackStreamRegistry, type SlackStreamMode } from "./streams.ts";
import { SLACK_TOOL_METHODS, dispatchSlackTool } from "./toolsApi.ts";
import {
  createSlackLeaseFence,
  defaultSlackClock,
  redactSlackError,
  redactSlackTokens,
  type SlackClock,
  type SlackHttpFetch,
  type SlackInboundEnvelope,
  type SlackOutboundMessage,
  type SlackOutboundResult,
  type SlackReplyAddress,
  type SlackSidecarEvent,
  type SlackWebSocketFactory,
} from "./types.ts";
import {
  callSlackAgentSetStatus,
  callSlackAppendStream,
  callSlackAssistantSetStatus,
  callSlackRenameSession,
  callSlackSetSuggestedPrompts,
  callSlackStartStream,
  callSlackStopStream,
  type SlackAgentSessionStatus,
  type SlackStreamChunk,
  type SlackTaskDisplayMode,
} from "./agentApi.ts";
import { callSlackDownloadFile, SlackDownloadError } from "./fileDownload.ts";
import {
  callSlackAddReaction,
  callSlackListChannels,
  callSlackRemoveReaction,
  callSlackUpdateMessage,
} from "./messageApi.ts";
import {
  callSlackAuthTest,
  defaultFetchImpl,
  isSlackNativeUnavailableError,
  requestSlackSocketUrl,
  SlackApiError,
  SlackAuthError,
  slackCustomizeFields,
  SlackLeaseFenceError,
  SlackRequestValidationError,
  slackWebApiContextWithQueue,
  type SlackCustomizeOptions,
  type SlackWebApiContext,
} from "./webApi.ts";

const SLACK_API_BASE_URL = "https://slack.com/api";
/** How long a `slack_inbound` handoff waits for the host before the sidecar gives up (no ACK). */
export const SLACK_INBOUND_HANDOFF_MS = 2_500;
const AUTH_TEST_TIMEOUT_MS = 10_000;
/** Bound for a one-shot `slack/list_channels` with a token from the settings page. */
const LIST_CHANNELS_TIMEOUT_MS = 30_000;

/** Outcome of one `slack/post`: what the host's outbox records. */
export type SlackPostOutcome =
  | {
      readonly outcome: "delivered";
      readonly ts: string;
      readonly format?: "markdown_block" | "mrkdwn";
      readonly markdownFallback?: string;
    }
  | { readonly outcome: "retryable"; readonly message: string; readonly retryAfterMs?: number }
  | { readonly outcome: "permanent"; readonly code: string; readonly message: string }
  | { readonly outcome: "ambiguous"; readonly message: string };

/**
 * `slack_error`: Slack answered `ok: false` (or a 4xx / a refused download), with `slackError`;
 * `ratelimited`: retries ran out, with `retryAfterMs` when known.
 */
type IpcErrorCode =
  | "bad_request"
  | "unavailable"
  | "refused"
  | "transport"
  | "slack_error"
  | "ratelimited";

interface IpcErrorExtras {
  readonly slackError?: string;
  readonly retryAfterMs?: number;
}

class SlackIpcError extends Error {
  readonly ipcCode: IpcErrorCode;
  readonly extras: IpcErrorExtras;
  constructor(code: IpcErrorCode, message: string, extras: IpcErrorExtras = {}) {
    super(redactSlackTokens(message));
    this.ipcCode = code;
    this.extras = {
      ...(extras.slackError !== undefined ? { slackError: redactSlackTokens(extras.slackError) } : {}),
      ...(extras.retryAfterMs !== undefined ? { retryAfterMs: extras.retryAfterMs } : {}),
    };
  }
}

export interface SlackIpcOptions {
  /** Writes one protocol frame (an object); the caller frames it as a JSON line. */
  readonly write: (frame: Record<string, unknown>) => void;
  readonly apiBaseUrl?: string;
  readonly fetchImpl?: SlackHttpFetch;
  readonly webSocketFactory?: SlackWebSocketFactory;
  readonly clock?: SlackClock;
  readonly handoffTimeoutMs?: number;
  /** Test seam: reconnect policy and other sidecar knobs. */
  readonly sidecarOverrides?: Partial<SlackSocketSidecarOptions>;
}

interface ConnectionEntry {
  readonly sidecar: SlackSocketSidecar;
  readonly tracked: Set<string>;
  readonly streams: SlackStreamRegistry;
  /** Posts run one at a time so a failure can tell whether this post's HTTP request started. */
  postChain: Promise<unknown>;
  postStarted: boolean;
}

interface PendingHandoff {
  readonly resolve: () => void;
  readonly reject: (error: Error) => void;
  readonly timer: unknown;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(params: Record<string, unknown>, key: string): string {
  const value = params[key];
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new SlackIpcError("bad_request", `${key} must be a non-empty string`);
  }
  return value.trim();
}

function optStr(params: Record<string, unknown>, key: string): string | undefined {
  const value = params[key];
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

function seq(params: Record<string, unknown>, key: string): number {
  const value = params[key];
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 1) {
    throw new SlackIpcError("bad_request", `${key} must be a positive safe integer`);
  }
  return value;
}

function optMs(params: Record<string, unknown>, key: string): number | undefined {
  const value = params[key];
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

function strings(params: Record<string, unknown>, key: string): string[] {
  const value = params[key];
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) {
    throw new SlackIpcError("bad_request", `${key} must be an array of strings`);
  }
  return value as string[];
}

function replyAddress(params: Record<string, unknown>): SlackReplyAddress {
  const raw = params["replyAddress"];
  if (!isRecord(raw)) throw new SlackIpcError("bad_request", "replyAddress must be an object");
  const channelId = str(raw, "channelId");
  const threadTs = optStr(raw, "threadTs");
  const teamId = optStr(raw, "teamId");
  return {
    channelId,
    ...(threadTs !== undefined ? { threadTs } : {}),
    ...(teamId !== undefined ? { teamId } : {}),
    ...(raw["replyBroadcast"] === true ? { replyBroadcast: true } : {}),
  };
}

/** A string kept exactly as sent (stream text keeps its whitespace); absent is undefined. */
function optRawText(params: Record<string, unknown>, key: string): string | undefined {
  const value = params[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string" || value.length === 0) {
    throw new SlackIpcError("bad_request", `${key} must be a non-empty string`);
  }
  return value;
}

function optRecords(
  params: Record<string, unknown>,
  key: string,
): ReadonlyArray<Readonly<Record<string, unknown>>> | undefined {
  const value = params[key];
  if (value === undefined || value === null) return undefined;
  if (!Array.isArray(value) || value.some((item) => !isRecord(item))) {
    throw new SlackIpcError("bad_request", `${key} must be an array of objects`);
  }
  return value as ReadonlyArray<Readonly<Record<string, unknown>>>;
}

function customize(params: Record<string, unknown>): SlackCustomizeOptions {
  const username = optStr(params, "username");
  const iconUrl = optStr(params, "iconUrl");
  const iconEmoji = optStr(params, "iconEmoji");
  const options: SlackCustomizeOptions = {
    ...(username !== undefined ? { username } : {}),
    ...(iconUrl !== undefined ? { iconUrl } : {}),
    ...(iconEmoji !== undefined ? { iconEmoji } : {}),
  };
  try {
    slackCustomizeFields(options);
  } catch (error: unknown) {
    throw new SlackIpcError("bad_request", redactSlackError(error));
  }
  return options;
}

/** Exactly one of markdownText / chunks when `required`; at most one otherwise. */
function streamContent(
  params: Record<string, unknown>,
  required: boolean,
): { markdownText?: string; chunks?: ReadonlyArray<SlackStreamChunk>; mode?: SlackStreamMode } {
  const markdownText = optRawText(params, "markdownText");
  const chunks = optRecords(params, "chunks");
  if (markdownText !== undefined && chunks !== undefined) {
    throw new SlackIpcError("bad_request", "send markdownText or chunks, never both");
  }
  if (markdownText !== undefined) return { markdownText, mode: "markdown" };
  if (chunks !== undefined) return { chunks, mode: "chunks" };
  if (required) throw new SlackIpcError("bad_request", "markdownText or chunks is required");
  return {};
}

/** Maps a Web API failure to the IPC error the host reads (code, redacted message, extras). */
function toIpcError(error: unknown): SlackIpcError {
  if (error instanceof SlackIpcError) return error;
  const message = redactSlackError(error);
  if (error instanceof SlackRequestValidationError) return new SlackIpcError("bad_request", message);
  if (error instanceof SlackLeaseFenceError) return new SlackIpcError("refused", message);
  if (error instanceof SlackSidecarShutdownError) return new SlackIpcError("unavailable", message);
  if (error instanceof SlackHttp429Error) {
    return new SlackIpcError(
      "ratelimited",
      message,
      error.retryAfterMs !== undefined ? { retryAfterMs: error.retryAfterMs } : {},
    );
  }
  if (error instanceof SlackRateLimitExceededError) {
    return new SlackIpcError("ratelimited", message, { retryAfterMs: error.retryAfterMs });
  }
  if (error instanceof SlackDownloadError) {
    return error.reason === "network_error"
      ? new SlackIpcError("transport", message)
      : new SlackIpcError("slack_error", message, { slackError: error.reason });
  }
  if (error instanceof SlackApiError && isSlackRejection(error)) {
    return new SlackIpcError("slack_error", message, { slackError: error.slackError });
  }
  return new SlackIpcError("transport", message);
}

/** Slack `ok: false` codes and 4xx answers: the message was not posted and a retry cannot help. */
function isSlackRejection(error: SlackApiError): boolean {
  const code = error.slackError;
  if (code === "network_error" || code === "invalid_json") return false;
  const status = error.httpStatus;
  if (status !== undefined) return status >= 400 && status < 500 && status !== 429;
  return true;
}

/**
 * Classifies a failed post. Only a failure known to have happened before Slack processed the
 * request is retryable; a failure after the request left (timeout, dropped connection, unreadable
 * or 5xx answer, a shutdown mid-flight) is ambiguous so the host never posts it twice.
 */
export function classifySlackPostFailure(error: unknown, requestStarted: boolean): SlackPostOutcome {
  const message = redactSlackError(error);
  if (error instanceof SlackHttp429Error) {
    return {
      outcome: "retryable",
      message,
      ...(error.retryAfterMs !== undefined ? { retryAfterMs: error.retryAfterMs } : {}),
    };
  }
  if (error instanceof SlackRateLimitExceededError) {
    return { outcome: "retryable", message, retryAfterMs: error.retryAfterMs };
  }
  if (!requestStarted) {
    return { outcome: "retryable", message };
  }
  if (error instanceof SlackApiError && isSlackRejection(error)) {
    return { outcome: "permanent", code: error.slackError, message };
  }
  return { outcome: "ambiguous", message };
}

function outcomeOfResult(result: SlackOutboundResult): SlackPostOutcome {
  if (result.ok) {
    // Plain posts answer exactly as before; the format shows only when a markdown block was asked for.
    const markdownAsked = result.format === "markdown_block" || result.markdownFallback !== undefined;
    return {
      outcome: "delivered",
      ts: result.firstTs,
      ...(markdownAsked && result.format !== undefined ? { format: result.format } : {}),
      ...(result.markdownFallback !== undefined ? { markdownFallback: result.markdownFallback } : {}),
    };
  }
  return {
    outcome: "ambiguous",
    message: `only ${result.chunksSent} of the message chunks reached Slack: ${result.error}`,
  };
}

export class SlackIpc {
  private readonly options: SlackIpcOptions;
  private readonly connections = new Map<string, ConnectionEntry>();
  private readonly handoffs = new Map<string, PendingHandoff>();
  private readonly fetchImpl: SlackHttpFetch;
  private readonly clock: SlackClock;
  private closed = false;

  constructor(options: SlackIpcOptions) {
    this.options = options;
    this.fetchImpl = options.fetchImpl ?? defaultFetchImpl;
    this.clock = options.clock ?? defaultSlackClock;
  }

  /** Handles a protocol line when it is a `slack/*` request; returns false for every other line. */
  handleLine(line: string): boolean {
    let frame: unknown;
    try {
      frame = JSON.parse(line);
    } catch {
      return false;
    }
    if (!isRecord(frame) || typeof frame["method"] !== "string") return false;
    const method = frame["method"];
    if (!method.startsWith("slack/")) return false;
    const id = frame["id"];
    const params = isRecord(frame["params"]) ? frame["params"] : {};
    void this.dispatch(method, params).then(
      (result) => {
        if (typeof id === "number") this.options.write({ id, result });
      },
      (error: unknown) => {
        if (typeof id !== "number") return;
        const code: IpcErrorCode = error instanceof SlackIpcError ? error.ipcCode : "transport";
        const extras = error instanceof SlackIpcError ? error.extras : {};
        this.options.write({ id, error: { code, message: redactSlackError(error), ...extras } });
      },
    );
    return true;
  }

  /** Stops every sidecar (stdin closed: the host is gone). */
  async close(): Promise<void> {
    this.closed = true;
    for (const [connectionId, entry] of this.connections) {
      entry.sidecar.shutdown("host closed the Slack helper");
      this.connections.delete(connectionId);
    }
    for (const [id, pending] of this.handoffs) {
      this.clock.clearTimeout(pending.timer);
      pending.reject(new Error("Slack helper closed"));
      this.handoffs.delete(id);
    }
  }

  private async dispatch(method: string, params: Record<string, unknown>): Promise<unknown> {
    if (this.closed) throw new SlackIpcError("unavailable", "Slack helper is closing");
    switch (method) {
      case "slack/auth_test":
        return this.authTest(params);
      case "slack/start":
        return this.start(params);
      case "slack/stop":
        return this.stop(params);
      case "slack/lease":
        return this.lease(params);
      case "slack/track":
        return this.track(params);
      case "slack/post":
        return this.post(params);
      case "slack/status":
        return this.entry(str(params, "connectionId")).sidecar.getStatus();
      case "slack/inbound_result":
        return this.inboundResult(params);
      case "slack/set_status":
        return this.setStatus(params);
      case "slack/set_suggested_prompts":
        return this.setSuggestedPrompts(params);
      case "slack/rename_session":
        return this.renameSession(params);
      case "slack/react":
        return this.react(params);
      case "slack/stream_start":
        return this.streamStart(params);
      case "slack/stream_append":
        return this.streamAppend(params);
      case "slack/stream_stop":
        return this.streamStop(params);
      case "slack/update_message":
        return this.updateMessage(params);
      case "slack/list_channels":
        return this.listChannels(params);
      case "slack/download_file":
        return this.downloadFile(params);
      case "slack/manifest":
        return this.manifest(params);
      default:
        if (SLACK_TOOL_METHODS.has(method)) return dispatchSlackTool(method, params, (p, run) => this.withLease(p, run));
        throw new SlackIpcError("bad_request", `unknown Slack method ${method}`);
    }
  }

  private get apiBaseUrl(): string {
    return (this.options.apiBaseUrl ?? SLACK_API_BASE_URL).replace(/\/+$/, "");
  }

  private entry(connectionId: string): ConnectionEntry {
    const entry = this.connections.get(connectionId);
    if (entry === undefined) {
      throw new SlackIpcError("unavailable", `Slack connection ${connectionId} is not running`);
    }
    return entry;
  }

  /** Verifies both tokens: `auth.test` for the bot token, `apps.connections.open` for the app token. */
  private async authTest(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const appToken = str(params, "appToken");
    const botToken = str(params, "botToken");
    const controller = new AbortController();
    const timer = this.clock.setTimeout(() => controller.abort(), AUTH_TEST_TIMEOUT_MS);
    try {
      const info = await callSlackAuthTest(
        this.fetchImpl,
        this.apiBaseUrl,
        botToken,
        controller.signal,
        () => false,
        () => undefined,
      );
      await requestSlackSocketUrl(this.fetchImpl, this.apiBaseUrl, appToken, controller.signal);
      return {
        teamId: info.teamId,
        botUserId: info.botUserId,
        ...(info.team !== undefined ? { teamName: info.team } : {}),
        ...(info.botId !== undefined ? { botId: info.botId } : {}),
      };
    } catch (error: unknown) {
      if (error instanceof SlackAuthError || error instanceof SlackApiError) {
        throw new SlackIpcError("refused", redactSlackError(error));
      }
      throw new SlackIpcError("transport", redactSlackError(error));
    } finally {
      this.clock.clearTimeout(timer);
    }
  }

  private async start(params: Record<string, unknown>): Promise<unknown> {
    const connectionId = str(params, "connectionId");
    const appToken = str(params, "appToken");
    const botToken = str(params, "botToken");
    const botUserId = str(params, "botUserId");
    const teamId = str(params, "teamId");
    const leaseSeq = seq(params, "leaseSeq");
    const leaseExpiresAtMs = optMs(params, "leaseExpiresAtMs");
    const scope = params["channelScope"] === "listed" ? "listed" : "all";
    const allowed = new Set(strings(params, "allowedChannelIds"));
    const tracked = new Set(strings(params, "trackedThreadKeys"));

    const previous = this.connections.get(connectionId);
    if (previous !== undefined) {
      previous.sidecar.shutdown("restarted by the host");
      this.connections.delete(connectionId);
    }

    let entry: ConnectionEntry | undefined;
    const countingFetch: SlackHttpFetch = (url, init) => {
      if (entry !== undefined && url.endsWith("/chat.postMessage")) entry.postStarted = true;
      return this.fetchImpl(url, init);
    };
    const sidecar = new SlackSocketSidecar({
      connectionId,
      appToken,
      botToken,
      botUserId,
      teamId,
      initialLeaseSeq: leaseSeq,
      ...(leaseExpiresAtMs !== undefined ? { initialLeaseExpiresAtMs: leaseExpiresAtMs } : {}),
      apiBaseUrl: this.apiBaseUrl,
      channelScope: scope,
      allowedChannelIds: allowed,
      trackedThreadKeys: tracked,
      // Off until the host handles agent stop / surface / button events (feature switch).
      emitAgentEvents: params["agentEvents"] === true,
      ackTimeoutMs: this.options.handoffTimeoutMs ?? SLACK_INBOUND_HANDOFF_MS,
      fetchImpl: countingFetch,
      ...(this.options.webSocketFactory !== undefined
        ? { webSocketFactory: this.options.webSocketFactory }
        : {}),
      clock: this.clock,
      onInbound: (envelope) => this.handOff(connectionId, envelope),
      onEvent: (event) => this.forward(connectionId, event),
      ...this.options.sidecarOverrides,
    });
    entry = {
      sidecar,
      tracked,
      streams: new SlackStreamRegistry(this.clock),
      postChain: Promise.resolve(),
      postStarted: false,
    };
    this.connections.set(connectionId, entry);
    try {
      await sidecar.start();
    } catch (error: unknown) {
      sidecar.shutdown("start failed");
      this.connections.delete(connectionId);
      throw new SlackIpcError("refused", redactSlackError(error));
    }
    return sidecar.getStatus();
  }

  private stop(params: Record<string, unknown>): Record<string, unknown> {
    const connectionId = str(params, "connectionId");
    const entry = this.connections.get(connectionId);
    if (entry !== undefined) {
      entry.sidecar.shutdown(optStr(params, "reason") ?? "stopped by the host");
      this.connections.delete(connectionId);
    }
    return { stopped: entry !== undefined };
  }

  private lease(params: Record<string, unknown>): Record<string, unknown> {
    const connectionId = str(params, "connectionId");
    const entry = this.entry(connectionId);
    const fence = createSlackLeaseFence(
      connectionId,
      seq(params, "leaseSeq"),
      optMs(params, "expiresAtMs"),
    );
    return { accepted: entry.sidecar.updateLease(fence) };
  }

  private track(params: Record<string, unknown>): Record<string, unknown> {
    const entry = this.entry(str(params, "connectionId"));
    for (const key of strings(params, "conversationKeys")) entry.tracked.add(key);
    return { tracked: entry.tracked.size };
  }

  private post(params: Record<string, unknown>): Promise<SlackPostOutcome> {
    const connectionId = str(params, "connectionId");
    const entry = this.entry(connectionId);
    const blocks = optRecords(params, "blocks");
    const request: SlackOutboundMessage = {
      leaseSeq: seq(params, "leaseSeq"),
      replyAddress: replyAddress(params),
      text: typeof params["text"] === "string" ? params["text"] : "",
      ...(blocks !== undefined ? { blocks } : {}),
      ...(params["useMarkdownBlock"] === true ? { useMarkdownBlock: true } : {}),
      ...customize(params),
    };
    if (request.text.trim().length === 0) {
      return Promise.reject(new SlackIpcError("bad_request", "text must be non-empty"));
    }
    const run = async (): Promise<SlackPostOutcome> => {
      entry.postStarted = false;
      try {
        return outcomeOfResult(await entry.sidecar.postMessage(request));
      } catch (error: unknown) {
        return classifySlackPostFailure(error, entry.postStarted);
      }
    };
    const next = entry.postChain.then(run, run);
    entry.postChain = next;
    return next;
  }

  /**
   * Runs Web API calls under the connection's active lease (`leaseSeq` must match), through its
   * rate limiter, and maps every failure to a typed IPC error.
   */
  private async withLease<T>(
    params: Record<string, unknown>,
    run: (ctx: SlackWebApiContext, entry: ConnectionEntry) => Promise<T>,
  ): Promise<T> {
    const entry = this.entry(str(params, "connectionId"));
    const leaseSeq = seq(params, "leaseSeq");
    try {
      return await entry.sidecar.callWebApi(leaseSeq, (ctx) => run(ctx, entry));
    } catch (error: unknown) {
      throw toIpcError(error);
    }
  }

  /**
   * `mode: "agent"` -> `agents.sessions.setStatus`; `mode: "assistant"` ->
   * `assistant.threads.setStatus` (needs `threadTs`). With `fallbackReaction: {timestamp, name?}`,
   * a workspace without the native method gets that reaction (default `eyes`) instead.
   */
  private setStatus(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const mode = params["mode"];
    if (mode !== "agent" && mode !== "assistant") {
      throw new SlackIpcError("bad_request", "mode must be agent or assistant");
    }
    const channelId = str(params, "channelId");
    const threadTs = optStr(params, "threadTs");
    const status = params["status"];
    if (typeof status !== "string") throw new SlackIpcError("bad_request", "status must be a string");
    const loadingMessages =
      params["loadingMessages"] !== undefined ? strings(params, "loadingMessages") : undefined;
    const title = optStr(params, "title");
    const initiatorUserId = optStr(params, "initiatorUserId");
    const rawFallback = params["fallbackReaction"];
    const fallback = isRecord(rawFallback)
      ? { timestamp: str(rawFallback, "timestamp"), name: optStr(rawFallback, "name") ?? "eyes" }
      : undefined;
    const looks = customize(params);
    return this.withLease(params, async (ctx) => {
      try {
        if (mode === "agent") {
          await callSlackAgentSetStatus(ctx, {
            channelId,
            ...(threadTs !== undefined ? { threadTs } : {}),
            status: status as SlackAgentSessionStatus,
            ...(title !== undefined ? { title } : {}),
            ...(initiatorUserId !== undefined ? { initiatorUserId } : {}),
            ...looks,
          });
          return { via: "agents.sessions.setStatus" };
        }
        if (threadTs === undefined) {
          throw new SlackIpcError(
            "bad_request",
            "assistant status needs threadTs (without one Slack would open a new thread)",
          );
        }
        await callSlackAssistantSetStatus(ctx, {
          channelId,
          threadTs,
          status,
          ...(loadingMessages !== undefined ? { loadingMessages } : {}),
          ...looks,
        });
        return { via: "assistant.threads.setStatus" };
      } catch (error: unknown) {
        if (fallback === undefined || !isSlackNativeUnavailableError(error)) throw error;
        const reacted = await callSlackAddReaction(ctx, {
          channel: channelId,
          timestamp: fallback.timestamp,
          name: fallback.name,
        });
        return { via: "reactions.add", changed: reacted.changed, nativeError: error.slackError };
      }
    });
  }

  private setSuggestedPrompts(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const prompts = optRecords(params, "prompts");
    if (prompts === undefined) throw new SlackIpcError("bad_request", "prompts is required");
    const title = optStr(params, "title");
    const threadTs = optStr(params, "threadTs");
    return this.withLease(params, async (ctx) => {
      await callSlackSetSuggestedPrompts(ctx, {
        channelId,
        prompts: prompts.map((prompt) => ({
          title: typeof prompt["title"] === "string" ? prompt["title"] : "",
          message: typeof prompt["message"] === "string" ? prompt["message"] : "",
        })),
        ...(title !== undefined ? { title } : {}),
        ...(threadTs !== undefined ? { threadTs } : {}),
      });
      return { ok: true };
    });
  }

  private renameSession(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const title = str(params, "title");
    const threadTs = optStr(params, "threadTs");
    return this.withLease(params, async (ctx) => ({
      ...(await callSlackRenameSession(ctx, {
        channelId,
        title,
        ...(threadTs !== undefined ? { threadTs } : {}),
      })),
    }));
  }

  private react(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const action = params["action"];
    if (action !== "add" && action !== "remove") {
      throw new SlackIpcError("bad_request", "action must be add or remove");
    }
    const reaction = {
      channel: str(params, "channelId"),
      timestamp: str(params, "timestamp"),
      name: str(params, "name"),
    };
    return this.withLease(params, async (ctx) => ({
      ...(action === "add"
        ? await callSlackAddReaction(ctx, reaction)
        : await callSlackRemoveReaction(ctx, reaction)),
    }));
  }

  private streamStart(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const threadTs = str(params, "threadTs");
    const recipientTeamId = optStr(params, "recipientTeamId");
    const recipientUserId = optStr(params, "recipientUserId");
    const content = streamContent(params, false);
    const taskDisplayMode = params["taskDisplayMode"];
    if (taskDisplayMode !== undefined && taskDisplayMode !== "timeline" && taskDisplayMode !== "plan") {
      throw new SlackIpcError("bad_request", "taskDisplayMode must be timeline or plan");
    }
    const looks = customize(params);
    return this.withLease(params, async (ctx, entry) => {
      const handle = await callSlackStartStream(ctx, {
        channel: channelId,
        threadTs,
        ...(recipientTeamId !== undefined ? { recipientTeamId } : {}),
        ...(recipientUserId !== undefined ? { recipientUserId } : {}),
        ...(content.markdownText !== undefined ? { markdownText: content.markdownText } : {}),
        ...(content.chunks !== undefined ? { chunks: content.chunks } : {}),
        ...(taskDisplayMode !== undefined
          ? { taskDisplayMode: taskDisplayMode as SlackTaskDisplayMode }
          : {}),
        ...looks,
      });
      const expiresAtMs = entry.streams.open(handle.channel, handle.ts, content.mode);
      return { channelId: handle.channel, ts: handle.ts, expiresAtMs };
    });
  }

  private streamAppend(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const ts = str(params, "ts");
    const content = streamContent(params, true);
    return this.withLease(params, async (ctx, entry) => {
      const check = entry.streams.check(channelId, ts, content.mode ?? "markdown");
      if (check.state === "expired") {
        throw new SlackIpcError(
          "slack_error",
          "the Slack stream passed its 10-minute limit; start a new message",
          { slackError: "stream_expired" },
        );
      }
      if (check.state === "mode_mismatch") {
        throw new SlackIpcError(
          "bad_request",
          `this stream carries ${check.mode === "markdown" ? "markdownText" : "chunks"} only`,
        );
      }
      await callSlackAppendStream(ctx, {
        channel: channelId,
        ts,
        ...(content.markdownText !== undefined ? { markdownText: content.markdownText } : {}),
        ...(content.chunks !== undefined ? { chunks: content.chunks } : {}),
      });
      // Only an append Slack accepted fixes the stream's mode; a refused one leaves it open.
      entry.streams.commitMode(channelId, ts, content.mode ?? "markdown");
      return check.state === "open" ? { ok: true, expiresAtMs: check.expiresAtMs } : { ok: true };
    });
  }

  private streamStop(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const ts = str(params, "ts");
    const content = streamContent(params, false);
    const blocks = optRecords(params, "blocks");
    const metadata = params["metadata"];
    if (metadata !== undefined && !isRecord(metadata)) {
      throw new SlackIpcError("bad_request", "metadata must be an object");
    }
    const sessionStatus = optStr(params, "sessionStatus");
    return this.withLease(params, async (ctx, entry) => {
      const expired = entry.streams.isExpired(channelId, ts);
      await callSlackStopStream(ctx, {
        channel: channelId,
        ts,
        ...(content.markdownText !== undefined ? { markdownText: content.markdownText } : {}),
        ...(content.chunks !== undefined ? { chunks: content.chunks } : {}),
        ...(blocks !== undefined ? { blocks } : {}),
        ...(metadata !== undefined ? { metadata } : {}),
        ...(sessionStatus !== undefined
          ? { sessionStatus: sessionStatus as SlackAgentSessionStatus }
          : {}),
      });
      // Forget the stream only after Slack stopped it: a failed stop keeps the expiry/mode checks.
      entry.streams.close(channelId, ts);
      return { ok: true, expired };
    });
  }

  private updateMessage(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const channelId = str(params, "channelId");
    const ts = str(params, "ts");
    const text = str(params, "text");
    const blocks = optRecords(params, "blocks");
    return this.withLease(params, async (ctx) => {
      const updated = await callSlackUpdateMessage(ctx, {
        channel: channelId,
        ts,
        text,
        ...(blocks !== undefined ? { blocks } : {}),
      });
      return { channelId: updated.channel, ts: updated.ts };
    });
  }

  /**
   * Lists channels for the channel picker: through a running connection (`connectionId` +
   * `leaseSeq`), or one-shot with a `botToken` from the settings page before any connection runs.
   */
  private async listChannels(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    if (params["botToken"] === undefined) {
      return this.withLease(params, async (ctx) => ({ ...(await callSlackListChannels(ctx)) }));
    }
    const botToken = str(params, "botToken");
    const controller = new AbortController();
    const timer = this.clock.setTimeout(() => controller.abort(), LIST_CHANNELS_TIMEOUT_MS);
    const queue = new SlackRateLimitQueue({ clock: this.clock });
    try {
      const ctx = slackWebApiContextWithQueue(
        {
          fetchImpl: this.fetchImpl,
          apiBaseUrl: this.apiBaseUrl,
          botToken,
          signal: controller.signal,
        },
        queue,
      );
      return { ...(await callSlackListChannels(ctx)) };
    } catch (error: unknown) {
      throw toIpcError(error);
    } finally {
      this.clock.clearTimeout(timer);
      queue.abortAll("list_channels finished");
    }
  }

  /**
   * Downloads a Slack file (Slack file hosts only, token never sent across origins, size-capped)
   * and writes it to the host-chosen absolute `destPath` (temp file, then rename).
   */
  private downloadFile(params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const url = str(params, "url");
    const destPath = str(params, "destPath");
    if (!isAbsolute(destPath)) throw new SlackIpcError("bad_request", "destPath must be absolute");
    const maxBytes = optMs(params, "maxBytes");
    const leaseSeq = seq(params, "leaseSeq");
    return this.withLease(params, async (ctx, entry) => {
      const file = await callSlackDownloadFile(ctx, {
        url,
        ...(maxBytes !== undefined ? { maxBytes } : {}),
      });
      const partial = `${destPath}.part-${randomUUID()}`;
      try {
        await writeFile(partial, file.bytes, { mode: 0o600 });
        // The lease may have been lost while the body streamed: publish nothing then.
        entry.sidecar.assertLease(leaseSeq);
        await rename(partial, destPath);
      } catch (error: unknown) {
        await rm(partial, { force: true });
        if (error instanceof SlackLeaseFenceError || error instanceof SlackSidecarShutdownError) {
          throw error;
        }
        throw new SlackIpcError("transport", `could not write the file: ${redactSlackError(error)}`);
      }
      return { path: destPath, sizeBytes: file.sizeBytes, contentType: file.contentType };
    });
  }

  /** The app manifest for the setup screen: JSON, YAML and the create-app deep link. */
  private manifest(params: Record<string, unknown>): Record<string, unknown> {
    const profile = params["profile"] === "minimal" ? "minimal" : "recommended";
    const description = optStr(params, "description");
    const botDisplayName = optStr(params, "botDisplayName");
    const agentDescription = optStr(params, "agentDescription");
    let manifest;
    try {
      manifest = buildSlackAppManifest({
        appName: str(params, "appName"),
        profile,
        ...(description !== undefined ? { description } : {}),
        ...(botDisplayName !== undefined ? { botDisplayName } : {}),
        ...(agentDescription !== undefined ? { agentDescription } : {}),
      });
    } catch (error: unknown) {
      throw new SlackIpcError("bad_request", redactSlackError(error));
    }
    return {
      manifest,
      yaml: renderSlackManifestYaml(manifest),
      deepLink: encodeSlackManifestDeepLink(manifest),
    };
  }

  private inboundResult(params: Record<string, unknown>): Record<string, unknown> {
    const handoffId = str(params, "handoffId");
    const pending = this.handoffs.get(handoffId);
    if (pending === undefined) return { settled: false };
    this.handoffs.delete(handoffId);
    this.clock.clearTimeout(pending.timer);
    if (params["ok"] === true) {
      pending.resolve();
    } else {
      const reason = optStr(params, "reason") ?? "refused";
      pending.reject(new Error(`host did not commit the Slack message: ${reason}`));
    }
    return { settled: true };
  }

  /** Sends an inbound message to the host and waits for its commit answer. */
  private handOff(connectionId: string, envelope: SlackInboundEnvelope): Promise<void> {
    const handoffId = randomUUID();
    return new Promise<void>((resolve, reject) => {
      // The sidecar gives up after the same window; this timer only drops the stale entry.
      const timer = this.clock.setTimeout(
        () => {
          if (this.handoffs.delete(handoffId)) reject(new Error("Slack inbound handoff expired"));
        },
        (this.options.handoffTimeoutMs ?? SLACK_INBOUND_HANDOFF_MS) + 1_000,
      );
      this.handoffs.set(handoffId, { resolve, reject, timer });
      this.options.write({ event: { type: "slack_inbound", connectionId, handoffId, envelope } });
    });
  }

  /** Status, lease and revocation events reach the host; inbound and ACK events stay local. */
  private forward(connectionId: string, event: SlackSidecarEvent): void {
    if (event.type === "inbound" || event.type === "ack") return;
    this.options.write({ event: { type: "slack_event", connectionId, event } });
  }
}

export function createSlackIpc(options: SlackIpcOptions): SlackIpc {
  return new SlackIpc(options);
}

