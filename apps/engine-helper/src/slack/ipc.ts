/**
 * NDJSON stdio IPC server for running `SlackSocketSidecar` inside `engine-helper --slack-sidecar`.
 *
 * Protocol:
 * - Requests (stdin): `{ "id": number, "method": "slack.start" | "slack.renew_lease" | "slack.send" | "slack.ping" | "slack.stop" | "shutdown", "params"?: { ... } }`
 * - Responses (stdout): `{ "id": number, "result": ... }` or `{ "id": number, "error": { "code": string, "message": string } }`
 * - Events (stdout): `{ "slackEvent": SlackSidecarEvent }`
 *
 * Credentials (`appToken`, `botToken`) are accepted ONLY over stdin JSON in `slack.start` / `slack.ping`
 * and NEVER via CLI arguments or environment variables; every error and emitted event is redacted.
 */
import {
  SlackHttp429Error,
  SlackRateLimitExceededError,
  SlackSidecarShutdownError,
} from "./rateLimiter.ts";
import {
  SlackApiError,
  SlackAuthError,
  SlackLeaseFenceError,
  SlackSocketSidecar,
  type SlackAuthInfo,
  type SlackSocketSidecarOptions,
} from "./socketBridge.ts";
import {
  createSlackLeaseFence,
  defaultSlackClock,
  redactSlackError,
  redactSlackTokens,
  type SlackClock,
  type SlackHttpFetch,
  type SlackOutboundMessage,
  type SlackReplyAddress,
  type SlackSidecarEvent,
  type SlackWebSocketFactory,
} from "./types.ts";
import { asRecord, callSlackAuthTest, defaultFetchImpl } from "./webApi.ts";

const DEFAULT_SLACK_API_BASE_URL = "https://slack.com/api";

const PERMANENT_SLACK_API_ERRORS: ReadonlySet<string> = new Set([
  "channel_not_found",
  "not_in_channel",
  "is_archived",
  "msg_too_long",
  "no_text",
  "invalid_blocks",
  "invalid_auth",
  "token_revoked",
  "account_inactive",
  "missing_scope",
  "cannot_reply_to_message",
  "thread_not_found",
  "restricted_action",
  "cant_update_message",
  "not_authed",
  "invalid_arguments",
]);

/**
 * Explicit Slack Web API JSON `{ ok: false, error }` codes that prove Slack rejected the call
 * without posting the message, making a subsequent outbox retry safe against duplicates.
 */
const RETRYABLE_SLACK_API_ERRORS: ReadonlySet<string> = new Set([
  "rate_limited",
  "ratelimited",
  "service_unavailable",
]);

/**
 * Cap inline rate-limiter waits in IPC mode so HTTP 429 `Retry-After` windows are handed back to
 * the host's durable SQLite outbox immediately instead of racing the host RPC timeout.
 */
const IPC_MAX_INLINE_RATE_LIMIT_WAIT_MS = 5_000;

export interface SlackIpcServerOptions {
  readonly write: (line: string, done?: () => void) => void;
  readonly exit: (code: number) => void;
  readonly fetchImpl?: SlackHttpFetch;
  readonly webSocketFactory?: SlackWebSocketFactory;
  readonly clock?: SlackClock;
  readonly apiBaseUrl?: string;
}

export interface SlackIpcServer {
  handleLine(line: string): void;
  close(): Promise<void>;
  fail(reason: string): void;
  log(level: "info" | "warn" | "error", message: string): void;
}

interface IpcRequestFrame {
  readonly id: number;
  readonly method: string;
  readonly params?: unknown;
}

class SlackIpcError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(redactSlackTokens(message));
    this.name = "SlackIpcError";
    this.code = code;
  }
}

function readString(record: Record<string, unknown>, key: string): string | undefined {
  const val = record[key];
  return typeof val === "string" ? val : undefined;
}

function readNumber(record: Record<string, unknown>, key: string): number | undefined {
  const val = record[key];
  return typeof val === "number" && Number.isFinite(val) ? val : undefined;
}

function readBoolean(record: Record<string, unknown>, key: string): boolean | undefined {
  const val = record[key];
  return typeof val === "boolean" ? val : undefined;
}

function readStringArray(record: Record<string, unknown>, key: string): ReadonlyArray<string> {
  const val = record[key];
  if (!Array.isArray(val)) return [];
  return val.filter((item): item is string => typeof item === "string" && item.trim().length > 0);
}

function redactWithSecrets(text: string, secrets: ReadonlyArray<string>): string {
  let out = redactSlackTokens(text);
  for (const secret of secrets) {
    if (secret.length >= 6 && out.includes(secret)) {
      out = out.split(secret).join("[redacted-slack-token]");
    }
  }
  return out;
}

export function createSlackIpcServer(options: SlackIpcServerOptions): SlackIpcServer {
  const clock = options.clock ?? defaultSlackClock;
  const fetchImpl = options.fetchImpl ?? defaultFetchImpl;
  const defaultApiBaseUrl = (options.apiBaseUrl ?? DEFAULT_SLACK_API_BASE_URL).replace(/\/+$/, "");

  let sidecar: SlackSocketSidecar | null = null;
  let activeConnectionId: string | null = null;
  let activeApiBaseUrl = defaultApiBaseUrl;
  let activeSecrets: string[] = [];
  let activeAuthInfo: SlackAuthInfo | null = null;
  const activeTrackedThreads = new Set<string>();
  let ended = false;

  const sanitize = (raw: string): string => redactWithSecrets(raw, activeSecrets);

  const send = (frame: unknown, done?: () => void) => {
    if (ended && done === undefined) return;
    options.write(JSON.stringify(frame), done);
  };

  const log = (level: "info" | "warn" | "error", message: string) => {
    if (!ended) {
      send({ log: { level, message: sanitize(message) } });
    }
  };

  const emitSlackEvent = (event: SlackSidecarEvent) => {
    if (ended) return;
    if (event.type === "inbound" && !event.envelope.isDirectMessage) {
      const rootTs =
        event.envelope.replyAddress.threadTs ??
        event.envelope.dedup.threadTs ??
        event.envelope.dedup.messageTs;
      if (rootTs.length > 0) {
        activeTrackedThreads.add(`${event.envelope.dedup.channelId}:${rootTs}`);
      }
    }
    send({ slackEvent: event });
  };

  const stopActiveSidecar = (reason: string) => {
    if (sidecar !== null) {
      sidecar.shutdown(reason);
      sidecar = null;
    }
    activeConnectionId = null;
    activeAuthInfo = null;
    activeSecrets = [];
    activeTrackedThreads.clear();
  };

  const fail = (reason: string) => {
    if (ended) return;
    const safe = sanitize(reason);
    stopActiveSidecar("fatal");
    ended = true;
    send(
      {
        slackEvent: {
          type: "error",
          connectionId: activeConnectionId ?? "default",
          code: "sidecar_fatal",
          message: safe,
          retryable: false,
        },
      },
      () => options.exit(1),
    );
  };

  const handleStart = async (params: Record<string, unknown>): Promise<unknown> => {
    const connectionId = readString(params, "connectionId")?.trim();
    const appToken = readString(params, "appToken")?.trim();
    const botToken = readString(params, "botToken")?.trim();
    const initialLeaseSeq = readNumber(params, "initialLeaseSeq") ?? readNumber(params, "leaseSeq");
    const initialLeaseExpiresAtMs =
      readNumber(params, "initialLeaseExpiresAtMs") ?? readNumber(params, "expiresAtMs");

    if (!connectionId) throw new SlackIpcError("bad_request", "missing connectionId");
    if (!appToken || !botToken) {
      throw new SlackIpcError("bad_request", "missing appToken or botToken");
    }
    if (initialLeaseSeq === undefined || !Number.isSafeInteger(initialLeaseSeq) || initialLeaseSeq < 1) {
      throw new SlackIpcError("bad_request", "initialLeaseSeq must be a positive safe integer");
    }

    stopActiveSidecar("restarted");
    activeSecrets = [appToken, botToken];
    activeConnectionId = connectionId;
    activeApiBaseUrl = (readString(params, "apiBaseUrl") ?? defaultApiBaseUrl).replace(/\/+$/, "");

    const botUserId = readString(params, "botUserId")?.trim() ?? "";
    const teamId = readString(params, "teamId")?.trim();
    const channelScopeRaw = readString(params, "channelScope");
    const channelScope = channelScopeRaw === "listed" ? "listed" : "all";
    const allowedChannels = readStringArray(params, "allowedChannelIds");
    const trackedThreadKeys = readStringArray(params, "trackedThreadKeys");
    for (const key of trackedThreadKeys) {
      activeTrackedThreads.add(key.trim());
    }
    const verifyCredentials = readBoolean(params, "verifyCredentials") ?? true;

    const sidecarOpts: SlackSocketSidecarOptions = {
      connectionId,
      appToken,
      botToken,
      botUserId,
      initialLeaseSeq,
      ...(initialLeaseExpiresAtMs !== undefined ? { initialLeaseExpiresAtMs } : {}),
      ...(teamId !== undefined && teamId.length > 0 ? { teamId } : {}),
      apiBaseUrl: activeApiBaseUrl,
      channelScope,
      ...(allowedChannels.length > 0 ? { allowedChannelIds: new Set(allowedChannels) } : {}),
      isTrackedThread: (channelId, threadTs) =>
        activeTrackedThreads.has(`${channelId}:${threadTs}`),
      rateLimitOptions: {
        maxRetries: 0,
        maxInlineWaitMs: IPC_MAX_INLINE_RATE_LIMIT_WAIT_MS,
      },
      fetchImpl,
      ...(options.webSocketFactory !== undefined ? { webSocketFactory: options.webSocketFactory } : {}),
      clock,
      onEvent: (event) => {
        emitSlackEvent(event);
      },
    };

    const next = new SlackSocketSidecar(sidecarOpts);
    sidecar = next;

    let authInfo: SlackAuthInfo | undefined;
    if (verifyCredentials) {
      try {
        authInfo = await next.verifyCredentials();
        activeAuthInfo = authInfo;
      } catch (err: unknown) {
        stopActiveSidecar("verify_failed");
        throw new SlackIpcError("auth_failed", sanitize(redactSlackError(err)));
      }
    }

    try {
      await next.start();
    } catch (err: unknown) {
      stopActiveSidecar("start_failed");
      throw new SlackIpcError("start_failed", sanitize(redactSlackError(err)));
    }

    return {
      ok: true,
      connectionId,
      status: next.getStatus(),
      ...(authInfo !== undefined
        ? {
            authInfo: {
              teamId: authInfo.teamId,
              botUserId: authInfo.botUserId,
              ...(authInfo.team !== undefined ? { teamName: authInfo.team } : {}),
            },
          }
        : {}),
    };
  };

  const handleRenewLease = (params: Record<string, unknown>): unknown => {
    if (sidecar === null) {
      throw new SlackIpcError("not_started", "Slack sidecar is not running");
    }
    const connectionId =
      readString(params, "connectionId")?.trim() ?? activeConnectionId ?? "";
    const leaseSeq = readNumber(params, "leaseSeq");
    const expiresAtMs = readNumber(params, "expiresAtMs");
    if (!connectionId || leaseSeq === undefined || !Number.isSafeInteger(leaseSeq) || leaseSeq < 1) {
      throw new SlackIpcError("bad_request", "invalid connectionId or leaseSeq");
    }
    const updated = sidecar.updateLease(createSlackLeaseFence(connectionId, leaseSeq, expiresAtMs));
    return {
      updated,
      lease: sidecar.getLease(),
      status: sidecar.getStatus(),
    };
  };

  const handleSend = async (params: Record<string, unknown>): Promise<unknown> => {
    if (sidecar === null) {
      throw new SlackIpcError("not_started", "Slack sidecar is not running");
    }
    const leaseSeq = readNumber(params, "leaseSeq");
    const text = readString(params, "text");
    const replyRaw = asRecord(params.replyAddress);
    const channelId = replyRaw !== undefined ? readString(replyRaw, "channelId")?.trim() : undefined;
    if (leaseSeq === undefined || !Number.isSafeInteger(leaseSeq) || leaseSeq < 1) {
      throw new SlackIpcError("bad_request", "missing or invalid leaseSeq");
    }
    if (text === undefined || !channelId) {
      throw new SlackIpcError("bad_request", "missing text or replyAddress.channelId");
    }
    const threadTs = replyRaw !== undefined ? readString(replyRaw, "threadTs") : undefined;
    const teamId = replyRaw !== undefined ? readString(replyRaw, "teamId") : undefined;
    const replyBroadcast = replyRaw !== undefined ? readBoolean(replyRaw, "replyBroadcast") : undefined;
    const replyAddress: SlackReplyAddress = {
      channelId,
      ...(threadTs !== undefined && threadTs.length > 0 ? { threadTs } : {}),
      ...(teamId !== undefined && teamId.length > 0 ? { teamId } : {}),
      ...(replyBroadcast !== undefined ? { replyBroadcast } : {}),
    };

    const mentionUserId = readString(params, "mentionUserId");
    const unfurlLinks = readBoolean(params, "unfurlLinks");
    const unfurlMedia = readBoolean(params, "unfurlMedia");
    const formatMrkdwn = readBoolean(params, "formatMrkdwn");
    const blocks = Array.isArray(params.blocks)
      ? params.blocks.filter((b): b is Record<string, unknown> => asRecord(b) !== undefined)
      : undefined;

    const outbound: SlackOutboundMessage = {
      leaseSeq,
      replyAddress,
      text,
      ...(mentionUserId !== undefined ? { mentionUserId } : {}),
      ...(unfurlLinks !== undefined ? { unfurlLinks } : {}),
      ...(unfurlMedia !== undefined ? { unfurlMedia } : {}),
      ...(formatMrkdwn !== undefined ? { formatMrkdwn } : {}),
      ...(blocks !== undefined && blocks.length > 0 ? { blocks } : {}),
    };

    try {
      const result = await sidecar.postMessage(outbound);
      if (result.ok) {
        return {
          outcome: "delivered",
          slackMessageTs: result.firstTs,
          timestamps: result.timestamps,
          chunksSent: result.chunksSent,
        };
      }
      return {
        outcome: "ambiguous",
        code: "partial_unknown",
        message: sanitize(result.error),
        deliveredTimestamps: result.timestamps,
        chunksSent: result.chunksSent,
      };
    } catch (error: unknown) {
      if (error instanceof SlackHttp429Error || error instanceof SlackRateLimitExceededError) {
        return {
          outcome: "retryable",
          code: "rate_limited",
          message: sanitize(redactSlackError(error)),
          retryAfterMs: error.retryAfterMs,
        };
      }
      if (error instanceof SlackSidecarShutdownError && error.inFlight) {
        return {
          outcome: "ambiguous",
          code: "aborted_in_flight",
          message: sanitize(redactSlackError(error)),
          deliveredTimestamps: [],
        };
      }
      if (error instanceof SlackLeaseFenceError || error instanceof SlackSidecarShutdownError) {
        return {
          outcome: "retryable",
          code: "lease_lost",
          message: sanitize(redactSlackError(error)),
        };
      }
      if (error instanceof SlackApiError) {
        const message = sanitize(redactSlackError(error));
        if (PERMANENT_SLACK_API_ERRORS.has(error.slackError)) {
          return { outcome: "permanent", code: error.slackError, message };
        }
        if (RETRYABLE_SLACK_API_ERRORS.has(error.slackError)) {
          return { outcome: "retryable", code: error.slackError, message };
        }
        // Network errors, HTTP 5xx/transport failures, invalid JSON, or unknown post-send
        // errors may have already been accepted by Slack; never auto-retry to prevent duplicates.
        return {
          outcome: "ambiguous",
          code: error.slackError === "network_error" ? "network_unknown" : "partial_unknown",
          message,
          deliveredTimestamps: [],
        };
      }
      return {
        outcome: "ambiguous",
        code: "partial_unknown",
        message: sanitize(redactSlackError(error)),
        deliveredTimestamps: [],
      };
    }
  };

  const handlePing = async (params: Record<string, unknown>): Promise<unknown> => {
    const startedAt = clock.now();
    const standaloneToken = readString(params, "botToken")?.trim();
    const apiBaseUrl = (readString(params, "apiBaseUrl") ?? activeApiBaseUrl).replace(/\/+$/, "");

    try {
      let info: SlackAuthInfo;
      if (sidecar !== null && sidecar.isLeaseActive() && standaloneToken === undefined) {
        info = await sidecar.verifyCredentials();
        activeAuthInfo = info;
      } else if (standaloneToken !== undefined && standaloneToken.length > 0) {
        const controller = new AbortController();
        info = await callSlackAuthTest(
          fetchImpl,
          apiBaseUrl,
          standaloneToken,
          controller.signal,
          () => ended,
          () => "shutdown",
        );
      } else {
        return {
          ok: false,
          ready: false,
          latencyMs: Math.max(0, clock.now() - startedAt),
          ...(sidecar !== null ? { status: sidecar.getStatus() } : {}),
          message: "Slack sidecar is not running and no botToken provided",
        };
      }

      const status = sidecar?.getStatus();
      const ready = status !== undefined ? status.state === "connected" : true;
      return {
        ok: true,
        ready,
        latencyMs: Math.max(0, clock.now() - startedAt),
        teamId: info.teamId,
        botUserId: info.botUserId,
        ...(info.team !== undefined ? { teamName: info.team } : {}),
        ...(status !== undefined ? { status } : {}),
        message: ready ? "ready" : `connected (${status?.state ?? "idle"})`,
      };
    } catch (error: unknown) {
      const secrets = standaloneToken ? [...activeSecrets, standaloneToken] : activeSecrets;
      const message = redactWithSecrets(redactSlackError(error), secrets);
      return {
        ok: false,
        ready: false,
        latencyMs: Math.max(0, clock.now() - startedAt),
        ...(activeAuthInfo !== null
          ? {
              teamId: activeAuthInfo.teamId,
              botUserId: activeAuthInfo.botUserId,
              ...(activeAuthInfo.team !== undefined ? { teamName: activeAuthInfo.team } : {}),
            }
          : {}),
        ...(sidecar !== null ? { status: sidecar.getStatus() } : {}),
        message,
      };
    }
  };

  const handleTrackThread = (params: Record<string, unknown>): unknown => {
    const channelId = readString(params, "channelId")?.trim();
    const threadTs = readString(params, "threadTs")?.trim();
    if (!channelId || !threadTs) {
      throw new SlackIpcError("bad_request", "missing channelId or threadTs");
    }
    activeTrackedThreads.add(`${channelId}:${threadTs}`);
    return { ok: true, tracked: true };
  };

  const handleStop = (params: Record<string, unknown>): unknown => {
    const reason = readString(params, "reason") ?? "stopped";
    stopActiveSidecar(reason);
    return { ok: true };
  };

  const dispatch = async (frame: IpcRequestFrame): Promise<unknown> => {
    const params = asRecord(frame.params) ?? {};
    switch (frame.method) {
      case "slack.start":
        return handleStart(params);
      case "slack.renew_lease":
        return handleRenewLease(params);
      case "slack.send":
        return handleSend(params);
      case "slack.ping":
        return handlePing(params);
      case "slack.track_thread":
        return handleTrackThread(params);
      case "slack.stop":
        return handleStop(params);
      case "shutdown":
        stopActiveSidecar("shutdown");
        return { ok: true };
      default:
        throw new SlackIpcError("bad_request", `unknown slack IPC method ${frame.method}`);
    }
  };

  const handleLine = (raw: string) => {
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    if (line.trim() === "" || ended) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(line);
    } catch {
      log("warn", `dropping non-JSON line (${line.length} chars)`);
      return;
    }
    const record = asRecord(parsed);
    if (record === undefined || typeof record.id !== "number" || typeof record.method !== "string") {
      log("warn", `dropping frame without id/method (${line.length} chars)`);
      return;
    }
    const request: IpcRequestFrame = {
      id: record.id,
      method: record.method,
      params: record.params,
    };
    dispatch(request).then(
      (result) => {
        if (request.method === "shutdown") {
          if (ended) return;
          ended = true;
          send({ id: request.id, result }, () => options.exit(0));
          return;
        }
        if (!ended) send({ id: request.id, result });
      },
      (cause: unknown) => {
        const code =
          cause instanceof SlackIpcError
            ? cause.code
            : cause instanceof SlackAuthError
              ? "auth_failed"
              : "internal";
        const message = sanitize(redactSlackError(cause));
        if (!ended) send({ id: request.id, error: { code, message } });
      },
    );
  };

  const close = async () => {
    if (ended) return;
    stopActiveSidecar("stdin_closed");
    ended = true;
    options.exit(0);
  };

  return { handleLine, close, fail, log };
}
