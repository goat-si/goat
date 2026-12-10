/**
 * Slack Web API helpers (`apps.connections.open`, `auth.test`, `chat.*` messages and streams,
 * agent/assistant session status, suggested prompts, reactions, `conversations.list`, file
 * download), error types, URL validation, and default fetch/WebSocket factories for the sidecar.
 *
 * Every call sends the bot token as a Bearer header only to the Slack API base URL (file
 * downloads only to Slack file hosts) and every error string passes through
 * {@link redactSlackTokens}.
 */
import {
  SlackHttp429Error,
  SlackSidecarShutdownError,
  type SlackRateLimitQueue,
} from "./rateLimiter.ts";
import {
  redactSlackError,
  redactSlackTokens,
  type SlackHttpFetch,
  type SlackHttpResponse,
  type SlackWebSocketFactory,
  type SlackWebSocketLike,
} from "./types.ts";

const VALID_DNS_HOSTNAME =
  /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/;
const SLACK_ID_PATTERN = /^[A-Z0-9]{2,32}$/;

export class SlackLeaseFenceError extends Error {
  readonly code = "SLACK_LEASE_FENCE_REJECTED";
  readonly expectedLeaseSeq: number;
  readonly receivedLeaseSeq: number;

  constructor(message: string, expectedLeaseSeq: number, receivedLeaseSeq: number) {
    super(redactSlackTokens(message));
    this.name = "SlackLeaseFenceError";
    this.expectedLeaseSeq = expectedLeaseSeq;
    this.receivedLeaseSeq = receivedLeaseSeq;
  }
}

export class SlackApiError extends Error {
  readonly code = "SLACK_API_ERROR";
  readonly method: string;
  readonly slackError: string;
  readonly httpStatus?: number;

  constructor(method: string, slackError: string, message: string, httpStatus?: number) {
    super(redactSlackTokens(message));
    this.name = "SlackApiError";
    this.method = method;
    this.slackError = redactSlackTokens(slackError);
    if (httpStatus !== undefined) {
      this.httpStatus = httpStatus;
    }
  }
}

export class SlackAuthError extends Error {
  readonly code = "SLACK_AUTH_ERROR";
  readonly slackError: string;
  readonly httpStatus?: number;

  constructor(slackError: string, message: string, httpStatus?: number) {
    super(redactSlackTokens(message));
    this.name = "SlackAuthError";
    this.slackError = redactSlackTokens(slackError);
    if (httpStatus !== undefined) {
      this.httpStatus = httpStatus;
    }
  }
}

export interface SlackAuthInfo {
  readonly teamId: string;
  readonly botUserId: string;
  readonly botId?: string;
  readonly team?: string;
  readonly user?: string;
  readonly url?: string;
}

/**
 * Validates that an `apps.connections.open` URL uses `wss://` on a Slack Socket Mode host
 * with no embedded userinfo.
 */
export function isValidSlackSocketUrl(rawUrl: string): boolean {
  if (typeof rawUrl !== "string" || rawUrl.trim().length === 0) return false;
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol !== "wss:") return false;
  if (parsed.username !== "" || parsed.password !== "") return false;
  const host = parsed.hostname.toLowerCase();
  if (!VALID_DNS_HOSTNAME.test(host)) return false;
  return (
    host === "slack.com" ||
    (host.endsWith(".slack.com") && host.length > ".slack.com".length) ||
    (host.endsWith(".slack-msgs.com") && host.length > ".slack-msgs.com".length)
  );
}

export function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

export function decodeWsMessageData(data: unknown): string | null {
  if (typeof data === "string") return data;
  if (data instanceof Uint8Array) return new TextDecoder().decode(data);
  if (data instanceof ArrayBuffer) return new TextDecoder().decode(new Uint8Array(data));
  return null;
}

export const defaultFetchImpl: SlackHttpFetch = async (url, init): Promise<SlackHttpResponse> => {
  const response = await globalThis.fetch(url, {
    method: init.method,
    ...(init.headers !== undefined ? { headers: init.headers } : {}),
    ...(init.bodyBytes !== undefined
      ? { body: init.bodyBytes }
      : init.body !== undefined
        ? { body: init.body }
        : {}),
    ...(init.signal !== undefined ? { signal: init.signal } : {}),
    ...(init.redirect !== undefined ? { redirect: init.redirect } : {}),
  });
  return {
    status: response.status,
    ok: response.ok,
    headers: {
      get: (name: string) => response.headers.get(name),
    },
    text: () => response.text(),
    json: () => response.json(),
    arrayBuffer: () => response.arrayBuffer(),
    body: response.body,
  };
};

export const defaultWebSocketFactory: SlackWebSocketFactory = (
  url: string,
): SlackWebSocketLike => {
  const ws = new globalThis.WebSocket(url);
  return {
    get readyState() {
      return ws.readyState;
    },
    send: (data: string) => ws.send(data),
    close: (code?: number, reason?: string) => ws.close(code, reason),
    addEventListener: (
      type: "open" | "message" | "close" | "error",
      listener: (...args: never[]) => void,
    ) => {
      ws.addEventListener(type, listener as EventListener);
    },
    removeEventListener: (
      type: "open" | "message" | "close" | "error",
      listener: (...args: never[]) => void,
    ) => {
      ws.removeEventListener(type, listener as EventListener);
    },
  };
};

const DEFAULT_SOCKET_URL_TIMEOUT_MS = 15_000;

export function createTimedAbortScope(
  parent: AbortSignal,
  clock: { setTimeout(cb: () => void, ms: number): unknown; clearTimeout(handle: unknown): void },
  timeoutMs = DEFAULT_SOCKET_URL_TIMEOUT_MS,
): { readonly signal: AbortSignal; dispose(): void } {
  const controller = new AbortController();
  const onParentAbort = () => controller.abort(parent.reason);
  if (parent.aborted) {
    onParentAbort();
  } else {
    parent.addEventListener("abort", onParentAbort, { once: true });
  }
  const timer = clock.setTimeout(() => controller.abort("timeout"), timeoutMs);
  return {
    signal: controller.signal,
    dispose: () => {
      clock.clearTimeout(timer);
      parent.removeEventListener("abort", onParentAbort);
    },
  };
}

export async function requestSlackSocketUrl(
  fetchImpl: SlackHttpFetch,
  apiBaseUrl: string,
  appToken: string,
  signal?: AbortSignal,
): Promise<string> {
  const endpoint = `${apiBaseUrl}/apps.connections.open`;
  let timeoutController: AbortController | undefined;
  let timer: ReturnType<typeof globalThis.setTimeout> | undefined;
  if (signal === undefined) {
    timeoutController = new AbortController();
    timer = globalThis.setTimeout(() => timeoutController?.abort(), DEFAULT_SOCKET_URL_TIMEOUT_MS);
    if (
      typeof timer === "object" &&
      timer !== null &&
      "unref" in timer &&
      typeof timer.unref === "function"
    ) {
      timer.unref();
    }
  }
  const effectiveSignal = signal ?? timeoutController?.signal;
  try {
    let response: SlackHttpResponse;
    try {
      response = await fetchImpl(endpoint, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${appToken}`,
          "Content-Type": "application/x-www-form-urlencoded",
        },
        body: "",
        ...(effectiveSignal !== undefined ? { signal: effectiveSignal } : {}),
      });
    } catch (error: unknown) {
      const safe = redactSlackError(error);
      throw new SlackApiError("apps.connections.open", "network_error", safe);
    }

    if (response.status === 429) {
      const retryAfter = response.headers.get("retry-after");
      throw new SlackHttp429Error({
        message: "apps.connections.open rate limited",
        retryAfterHeader: retryAfter,
      });
    }

    if (!response.ok) {
      let bodyText = "";
      try {
        bodyText = await response.text();
      } catch {
        bodyText = "";
      }
      throw new SlackApiError(
        "apps.connections.open",
        `http_${response.status}`,
        `apps.connections.open failed with HTTP ${response.status}${bodyText ? `: ${bodyText}` : ""}`,
        response.status,
      );
    }

    let payload: unknown;
    try {
      payload = await response.json();
    } catch (error: unknown) {
      throw new SlackApiError(
        "apps.connections.open",
        "invalid_json",
        `apps.connections.open returned invalid JSON: ${redactSlackError(error)}`,
      );
    }

    const record = asRecord(payload);
    if (record === undefined || record.ok !== true) {
      const slackError = typeof record?.error === "string" ? record.error : "unknown_error";
      if (slackError === "ratelimited") {
        throw new SlackHttp429Error({
          message: "apps.connections.open returned ratelimited",
          retryAfterHeader: response.headers.get("retry-after"),
        });
      }
      throw new SlackApiError(
        "apps.connections.open",
        slackError,
        `apps.connections.open rejected: ${slackError}`,
      );
    }

    const wssUrl = typeof record.url === "string" ? record.url : "";
    if (!isValidSlackSocketUrl(wssUrl)) {
      throw new SlackApiError(
        "apps.connections.open",
        "invalid_socket_url",
        `apps.connections.open returned disallowed Socket Mode URL: ${redactSlackTokens(wssUrl)}`,
      );
    }
    return wssUrl;
  } finally {
    if (timer !== undefined) {
      globalThis.clearTimeout(timer);
    }
  }
}

export async function callSlackAuthTest(
  fetchImpl: SlackHttpFetch,
  apiBaseUrl: string,
  botToken: string,
  signal: AbortSignal,
  isShutdown: () => boolean,
  shutdownReason: () => string | undefined,
): Promise<SlackAuthInfo> {
  const endpoint = `${apiBaseUrl}/auth.test`;
  let response: SlackHttpResponse;
  try {
    response = await fetchImpl(endpoint, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${botToken}`,
        "Content-Type": "application/x-www-form-urlencoded",
      },
      body: "",
      signal,
    });
  } catch (error: unknown) {
    if (isShutdown()) {
      throw new SlackSidecarShutdownError(shutdownReason() ?? "shutdown");
    }
    throw new SlackAuthError("network_error", redactSlackError(error));
  }

  if (response.status === 429) {
    throw new SlackHttp429Error({
      message: "auth.test rate limited (HTTP 429)",
      retryAfterHeader: response.headers.get("retry-after"),
    });
  }

  if (!response.ok) {
    let bodyText = "";
    try {
      bodyText = await response.text();
    } catch {
      bodyText = "";
    }
    throw new SlackAuthError(
      `http_${response.status}`,
      `auth.test failed with HTTP ${response.status}${bodyText ? `: ${bodyText}` : ""}`,
      response.status,
    );
  }

  let payload: unknown;
  try {
    payload = await response.json();
  } catch (error: unknown) {
    throw new SlackAuthError(
      "invalid_json",
      `auth.test returned invalid JSON: ${redactSlackError(error)}`,
    );
  }

  const record = asRecord(payload);
  if (record === undefined || record.ok !== true) {
    const slackError = typeof record?.error === "string" ? record.error : "unknown_error";
    if (slackError === "ratelimited") {
      throw new SlackHttp429Error({
        message: "auth.test returned ratelimited",
        retryAfterHeader: response.headers.get("retry-after"),
      });
    }
    throw new SlackAuthError(slackError, `auth.test failed: ${slackError}`);
  }

  const teamId = typeof record.team_id === "string" ? record.team_id.trim() : "";
  const botUserId = typeof record.user_id === "string" ? record.user_id.trim() : "";
  if (!SLACK_ID_PATTERN.test(teamId) || !SLACK_ID_PATTERN.test(botUserId)) {
    throw new SlackAuthError(
      "invalid_auth_response",
      "auth.test response missing valid team_id or user_id",
    );
  }

  const botId = typeof record.bot_id === "string" && record.bot_id.length > 0 ? record.bot_id : undefined;
  const team = typeof record.team === "string" && record.team.length > 0 ? record.team : undefined;
  const user = typeof record.user === "string" && record.user.length > 0 ? record.user : undefined;
  const url = typeof record.url === "string" && record.url.length > 0 ? record.url : undefined;

  return {
    teamId,
    botUserId,
    ...(botId !== undefined ? { botId } : {}),
    ...(team !== undefined ? { team } : {}),
    ...(user !== undefined ? { user } : {}),
    ...(url !== undefined ? { url } : {}),
  };
}

export async function callSlackChatPostMessage(
  fetchImpl: SlackHttpFetch,
  apiBaseUrl: string,
  botToken: string,
  bodyPayload: Record<string, unknown>,
  signal: AbortSignal,
  isShutdown: () => boolean,
  shutdownReason: () => string | undefined,
): Promise<string> {
  const endpoint = `${apiBaseUrl}/chat.postMessage`;
  let response: SlackHttpResponse;
  try {
    response = await fetchImpl(endpoint, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${botToken}`,
        "Content-Type": "application/json; charset=utf-8",
      },
      body: JSON.stringify(bodyPayload),
      signal,
    });
  } catch (error: unknown) {
    if (isShutdown()) {
      throw new SlackSidecarShutdownError(shutdownReason() ?? "shutdown");
    }
    throw new SlackApiError("chat.postMessage", "network_error", redactSlackError(error));
  }

  if (response.status === 429) {
    throw new SlackHttp429Error({
      message: "chat.postMessage rate limited (HTTP 429)",
      retryAfterHeader: response.headers.get("retry-after"),
    });
  }

  if (!response.ok) {
    let bodyText = "";
    try {
      bodyText = await response.text();
    } catch {
      bodyText = "";
    }
    throw new SlackApiError(
      "chat.postMessage",
      `http_${response.status}`,
      `chat.postMessage failed with HTTP ${response.status}${bodyText ? `: ${bodyText}` : ""}`,
      response.status,
    );
  }

  let payload: unknown;
  try {
    payload = await response.json();
  } catch (error: unknown) {
    throw new SlackApiError(
      "chat.postMessage",
      "invalid_json",
      `chat.postMessage returned invalid JSON: ${redactSlackError(error)}`,
    );
  }

  const record = asRecord(payload);
  if (record === undefined || record.ok !== true) {
    const slackError = typeof record?.error === "string" ? record.error : "unknown_error";
    if (slackError === "ratelimited") {
      throw new SlackHttp429Error({
        message: "chat.postMessage returned ratelimited",
        retryAfterHeader: response.headers.get("retry-after"),
      });
    }
    throw new SlackApiError("chat.postMessage", slackError, `chat.postMessage failed: ${slackError}`);
  }

  return typeof record.ts === "string" ? record.ts : "";
}


// ---------------------------------------------------------------------------------------------
// Generic Web API call (rate-limited when a scheduler is supplied)
// ---------------------------------------------------------------------------------------------

export const SLACK_GENERIC_ID_PATTERN = /^[A-Z0-9]{2,32}$/;
export const SLACK_TS_VALUE_PATTERN = /^\d{1,12}\.\d{1,9}$/;
const SLACK_ICON_EMOJI_PATTERN = /^:[a-z0-9_+'-]{1,100}:$/;
const MAX_SLACK_USERNAME_CHARS = 80;


/**
 * Slack answers that mean "this workspace or app cannot use the native agent method": the caller
 * switches to the legacy Assistant method (rename) or a reaction (status).
 */
export const SLACK_NATIVE_UNAVAILABLE_ERRORS: ReadonlySet<string> = new Set([
  "unknown_method",
  "method_not_supported",
  "not_allowed",
  "missing_scope",
  "feature_not_enabled",
]);


/** A request the helper refuses before it reaches Slack (bad ids, both text kinds, ...). */
export class SlackRequestValidationError extends Error {
  readonly code = "SLACK_REQUEST_INVALID";

  constructor(message: string) {
    super(redactSlackTokens(message));
    this.name = "SlackRequestValidationError";
  }
}

export interface SlackWebApiTask {
  readonly method: string;
  readonly channelId?: string;
}

/** Runs one HTTP attempt; a scheduler adds tier buckets, 429 Retry-After retries and fencing. */
export type SlackWebApiScheduler = <T>(
  task: SlackWebApiTask,
  run: (signal: AbortSignal | undefined) => Promise<T>,
) => Promise<T>;

export interface SlackWebApiContext {
  readonly fetchImpl: SlackHttpFetch;
  readonly apiBaseUrl: string;
  readonly botToken: string;
  readonly signal?: AbortSignal;
  readonly schedule?: SlackWebApiScheduler;
  readonly isShutdown?: () => boolean;
  readonly shutdownReason?: () => string | undefined;
}

/**
 * Builds a context whose calls go through `queue` (per-method tier buckets, per-channel lanes,
 * HTTP 429 Retry-After pauses and retries). `beforeAttempt` runs before every attempt (lease
 * fencing) and may throw to refuse it.
 */
export function slackWebApiContextWithQueue(
  base: Omit<SlackWebApiContext, "schedule">,
  queue: SlackRateLimitQueue,
  beforeAttempt?: () => void,
): SlackWebApiContext {
  const schedule: SlackWebApiScheduler = (task, run) =>
    queue.enqueue(
      { method: task.method, ...(task.channelId !== undefined ? { channelId: task.channelId } : {}) },
      ({ signal }) => {
        beforeAttempt?.();
        return run(signal);
      },
    );
  return { ...base, schedule };
}

function combineSignals(
  first: AbortSignal | undefined,
  second: AbortSignal | undefined,
): AbortSignal | undefined {
  if (first === undefined) return second;
  if (second === undefined) return first;
  return AbortSignal.any([first, second]);
}

function compactBody(body: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(body)) {
    if (value !== undefined) out[key] = value;
  }
  return out;
}

async function readErrorBody(response: SlackHttpResponse): Promise<string> {
  try {
    return await response.text();
  } catch {
    return "";
  }
}

/** GET: query string; POST: JSON body; FORM: POST with a form-encoded body (methods without JSON support). */
export type SlackHttpMethod = "GET" | "POST" | "FORM";

async function sendSlackWebApiRequest(
  ctx: SlackWebApiContext,
  method: string,
  body: Record<string, unknown>,
  httpMethod: SlackHttpMethod,
  signal: AbortSignal | undefined,
): Promise<Record<string, unknown>> {
  const compact = compactBody(body);
  let endpoint = `${ctx.apiBaseUrl}/${method}`;
  const headers: Record<string, string> = { Authorization: `Bearer ${ctx.botToken}` };
  let requestBody: string | undefined;
  if (httpMethod === "GET" || httpMethod === "FORM") {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(compact)) {
      query.set(key, typeof value === "string" ? value : JSON.stringify(value));
    }
    const qs = query.toString();
    if (httpMethod === "FORM") {
      headers["Content-Type"] = "application/x-www-form-urlencoded";
      requestBody = qs;
    } else if (qs.length > 0) {
      endpoint = `${endpoint}?${qs}`;
    }
  } else {
    headers["Content-Type"] = "application/json; charset=utf-8";
    requestBody = JSON.stringify(compact);
  }

  let response: SlackHttpResponse;
  try {
    response = await ctx.fetchImpl(endpoint, {
      method: httpMethod === "FORM" ? "POST" : httpMethod,
      headers,
      ...(requestBody !== undefined ? { body: requestBody } : {}),
      ...(signal !== undefined ? { signal } : {}),
    });
  } catch (error: unknown) {
    if (ctx.isShutdown?.() === true) {
      throw new SlackSidecarShutdownError(ctx.shutdownReason?.() ?? "shutdown");
    }
    throw new SlackApiError(method, "network_error", redactSlackError(error));
  }

  if (response.status === 429) {
    throw new SlackHttp429Error({
      message: `${method} rate limited (HTTP 429)`,
      retryAfterHeader: response.headers.get("retry-after"),
    });
  }
  if (!response.ok) {
    const bodyText = await readErrorBody(response);
    throw new SlackApiError(
      method,
      `http_${response.status}`,
      `${method} failed with HTTP ${response.status}${bodyText ? `: ${bodyText}` : ""}`,
      response.status,
    );
  }

  let payload: unknown;
  try {
    payload = await response.json();
  } catch (error: unknown) {
    throw new SlackApiError(
      method,
      "invalid_json",
      `${method} returned invalid JSON: ${redactSlackError(error)}`,
    );
  }
  const record = asRecord(payload);
  if (record === undefined || record.ok !== true) {
    const slackError = typeof record?.error === "string" ? record.error : "unknown_error";
    if (slackError === "ratelimited") {
      throw new SlackHttp429Error({
        message: `${method} returned ratelimited`,
        retryAfterHeader: response.headers.get("retry-after"),
      });
    }
    throw new SlackApiError(method, slackError, `${method} failed: ${slackError}`);
  }
  return record;
}

/**
 * Calls one Slack Web API method with the bot token. JSON body for POST, query string for GET;
 * `undefined` fields are dropped. Throws {@link SlackApiError} (`ok: false`, HTTP error, network,
 * bad JSON), {@link SlackHttp429Error} (HTTP 429 or `ratelimited`) or a shutdown error.
 */
export async function callSlackWebApi(
  ctx: SlackWebApiContext,
  method: string,
  body: Record<string, unknown>,
  options: { readonly httpMethod?: SlackHttpMethod; readonly channelId?: string } = {},
): Promise<Record<string, unknown>> {
  const httpMethod = options.httpMethod ?? "POST";
  const exec = (queueSignal: AbortSignal | undefined) =>
    sendSlackWebApiRequest(ctx, method, body, httpMethod, combineSignals(ctx.signal, queueSignal));
  if (ctx.schedule === undefined) return exec(undefined);
  return ctx.schedule(
    { method, ...(options.channelId !== undefined ? { channelId: options.channelId } : {}) },
    exec,
  );
}

// ---------------------------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------------------------

export function requireSlackId(field: string, value: unknown): string {
  if (typeof value !== "string" || !SLACK_GENERIC_ID_PATTERN.test(value)) {
    throw new SlackRequestValidationError(`${field} must be a Slack id`);
  }
  return value;
}

export function optionalSlackId(field: string, value: unknown): string | undefined {
  if (value === undefined) return undefined;
  return requireSlackId(field, value);
}

export function requireTs(field: string, value: unknown): string {
  if (typeof value !== "string" || !SLACK_TS_VALUE_PATTERN.test(value)) {
    throw new SlackRequestValidationError(`${field} must be a Slack message timestamp`);
  }
  return value;
}

export function optionalTs(field: string, value: unknown): string | undefined {
  if (value === undefined) return undefined;
  return requireTs(field, value);
}

export function requireText(field: string, value: unknown, maxChars?: number): string {
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new SlackRequestValidationError(`${field} must be a non-empty string`);
  }
  if (maxChars !== undefined && value.length > maxChars) {
    throw new SlackRequestValidationError(`${field} must be at most ${maxChars} characters`);
  }
  return value;
}

/** `chat:write.customize` overrides: display name, an https icon URL, or an `:emoji:` icon. */
export interface SlackCustomizeOptions {
  readonly username?: string;
  readonly iconUrl?: string;
  readonly iconEmoji?: string;
}

export function slackCustomizeFields(options: SlackCustomizeOptions): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (options.username !== undefined) {
    out.username = requireText("username", options.username, MAX_SLACK_USERNAME_CHARS);
  }
  if (options.iconUrl !== undefined) {
    let parsed: URL | undefined;
    try {
      parsed = new URL(options.iconUrl);
    } catch {
      parsed = undefined;
    }
    if (parsed === undefined || parsed.protocol !== "https:" || parsed.username !== "") {
      throw new SlackRequestValidationError("iconUrl must be an https URL");
    }
    out.icon_url = options.iconUrl;
  }
  if (options.iconEmoji !== undefined) {
    if (!SLACK_ICON_EMOJI_PATTERN.test(options.iconEmoji)) {
      throw new SlackRequestValidationError("iconEmoji must look like :name:");
    }
    out.icon_emoji = options.iconEmoji;
  }
  if (out.icon_url !== undefined && out.icon_emoji !== undefined) {
    throw new SlackRequestValidationError("pass iconUrl or iconEmoji, not both");
  }
  return out;
}


export function isSlackApiErrorWith(error: unknown, codes: ReadonlySet<string>): error is SlackApiError {
  return error instanceof SlackApiError && codes.has(error.slackError);
}

/** True when a native agent method is unavailable here (unknown method, scope, feature off). */
export function isSlackNativeUnavailableError(error: unknown): error is SlackApiError {
  return isSlackApiErrorWith(error, SLACK_NATIVE_UNAVAILABLE_ERRORS);
}
