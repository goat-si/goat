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

import { SlackHttp429Error, SlackRateLimitExceededError } from "./rateLimiter.ts";
import { SlackSocketSidecar, type SlackSocketSidecarOptions } from "./socketBridge.ts";
import {
  createSlackLeaseFence,
  defaultSlackClock,
  redactSlackError,
  redactSlackTokens,
  type SlackClock,
  type SlackHttpFetch,
  type SlackInboundEnvelope,
  type SlackOutboundResult,
  type SlackReplyAddress,
  type SlackSidecarEvent,
  type SlackWebSocketFactory,
} from "./types.ts";
import {
  callSlackAuthTest,
  defaultFetchImpl,
  requestSlackSocketUrl,
  SlackApiError,
  SlackAuthError,
} from "./webApi.ts";

const SLACK_API_BASE_URL = "https://slack.com/api";
/** How long a `slack_inbound` handoff waits for the host before the sidecar gives up (no ACK). */
export const SLACK_INBOUND_HANDOFF_MS = 2_500;
const AUTH_TEST_TIMEOUT_MS = 10_000;

/** Outcome of one `slack/post`: what the host's outbox records. */
export type SlackPostOutcome =
  | { readonly outcome: "delivered"; readonly ts: string }
  | { readonly outcome: "retryable"; readonly message: string; readonly retryAfterMs?: number }
  | { readonly outcome: "permanent"; readonly code: string; readonly message: string }
  | { readonly outcome: "ambiguous"; readonly message: string };

type IpcErrorCode = "bad_request" | "unavailable" | "refused" | "transport";

class SlackIpcError extends Error {
  readonly ipcCode: IpcErrorCode;
  constructor(code: IpcErrorCode, message: string) {
    super(redactSlackTokens(message));
    this.ipcCode = code;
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
    return { outcome: "delivered", ts: result.firstTs };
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
        this.options.write({ id, error: { code, message: redactSlackError(error) } });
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
      default:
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
      await requestSlackSocketUrl(this.fetchImpl, this.apiBaseUrl, appToken);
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
    entry = { sidecar, tracked, postChain: Promise.resolve(), postStarted: false };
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
    const request = {
      leaseSeq: seq(params, "leaseSeq"),
      replyAddress: replyAddress(params),
      text: typeof params["text"] === "string" ? params["text"] : "",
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

