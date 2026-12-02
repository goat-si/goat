/**
 * Slack Web API helpers (`apps.connections.open`, `auth.test`, `chat.postMessage`),
 * error types, URL validation, and default fetch/WebSocket factories for the sidecar.
 */
import { SlackHttp429Error, SlackSidecarShutdownError } from "./rateLimiter.ts";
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
    ...(init.body !== undefined ? { body: init.body } : {}),
    ...(init.signal !== undefined ? { signal: init.signal } : {}),
  });
  return {
    status: response.status,
    ok: response.ok,
    headers: {
      get: (name: string) => response.headers.get(name),
    },
    text: () => response.text(),
    json: () => response.json(),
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

export async function requestSlackSocketUrl(
  fetchImpl: SlackHttpFetch,
  apiBaseUrl: string,
  appToken: string,
): Promise<string> {
  const endpoint = `${apiBaseUrl}/apps.connections.open`;
  let response: SlackHttpResponse;
  try {
    response = await fetchImpl(endpoint, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${appToken}`,
        "Content-Type": "application/x-www-form-urlencoded",
      },
      body: "",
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
  if (signal.aborted || isShutdown()) {
    throw new SlackSidecarShutdownError(shutdownReason() ?? "shutdown", false);
  }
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
    if (isShutdown() || signal.aborted) {
      throw new SlackSidecarShutdownError(shutdownReason() ?? "shutdown", true);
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
