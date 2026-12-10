/**
 * Shared fakes for the Slack agent/AI-app tests: a recording fetch, a fake Socket Mode socket,
 * a manual clock, and an IPC harness that answers apps.connections.open / auth.test itself.
 */
import assert from "node:assert/strict";

import {
  createSlackIpc,
  SLACK_WS_CLOSED,
  SLACK_WS_OPEN,
  type SlackClock,
  type SlackHttpFetch,
  type SlackHttpRequestInit,
  type SlackHttpResponse,
  type SlackWebSocketCloseEvent,
  type SlackWebSocketLike,
  type SlackWebSocketMessageEvent,
} from "../src/slack/index.ts";

export const APP_TOKEN = ["xapp", "1", "A01TEST", "9999999999999", "abcdef1234567890"].join("-");
export const BOT_TOKEN = ["xoxb", "111111111111", "222222222222", "SecretBotTokenValue123"].join("-");
export const API = "https://slack.com/api";

export interface RecordedRequest {
  readonly url: string;
  readonly method: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Record<string, unknown> | undefined;
  readonly redirect?: string;
}

export function jsonResponse(
  body: unknown,
  status = 200,
  headers: Record<string, string> = {},
): SlackHttpResponse {
  const lower = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), v]));
  return {
    status,
    ok: status >= 200 && status < 300,
    headers: { get: (name: string) => lower[name.toLowerCase()] ?? null },
    text: async () => JSON.stringify(body),
    json: async () => body,
  };
}

export function bytesResponse(
  bytes: Uint8Array,
  options: { status?: number; headers?: Record<string, string>; stream?: boolean } = {},
): SlackHttpResponse {
  const status = options.status ?? 200;
  const lower = Object.fromEntries(
    Object.entries(options.headers ?? {}).map(([k, v]) => [k.toLowerCase(), v]),
  );
  const copy = () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
  return {
    status,
    ok: status >= 200 && status < 300,
    headers: { get: (name: string) => lower[name.toLowerCase()] ?? null },
    text: async () => new TextDecoder().decode(bytes),
    json: async () => JSON.parse(new TextDecoder().decode(bytes)),
    arrayBuffer: async () => copy(),
    body:
      options.stream === false
        ? null
        : new ReadableStream<Uint8Array>({
            start(controller) {
              // Two pieces so the byte cap is checked while reading, not only at the end.
              const mid = Math.floor(bytes.byteLength / 2);
              controller.enqueue(bytes.slice(0, mid));
              controller.enqueue(bytes.slice(mid));
              controller.close();
            },
          }),
  };
}

export type Responder = (request: RecordedRequest) => SlackHttpResponse | Promise<SlackHttpResponse>;

/** A fetch that records every request and answers through `respond`. */
export function recordingFetch(respond: Responder): {
  readonly fetchImpl: SlackHttpFetch;
  readonly requests: RecordedRequest[];
  calls(method: string): RecordedRequest[];
} {
  const requests: RecordedRequest[] = [];
  const fetchImpl: SlackHttpFetch = async (url: string, init: SlackHttpRequestInit) => {
    let body: Record<string, unknown> | undefined;
    const form = (init.headers?.["Content-Type"] ?? "").startsWith("application/x-www-form-urlencoded");
    if (typeof init.body === "string" && init.body.length > 0) {
      body = form
        ? Object.fromEntries(new URLSearchParams(init.body).entries())
        : (JSON.parse(init.body) as Record<string, unknown>);
    }
    const request: RecordedRequest = {
      url,
      method: init.method,
      headers: { ...(init.headers ?? {}) },
      body,
      ...(init.redirect !== undefined ? { redirect: init.redirect } : {}),
    };
    requests.push(request);
    return respond(request);
  };
  return {
    fetchImpl,
    requests,
    calls: (method: string) =>
      requests.filter((r) => new URL(r.url).pathname === "/api/" + method),
  };
}

export function apiMethod(request: RecordedRequest): string {
  return new URL(request.url).pathname.replace(/^\/api\//, "");
}

export class FakeWebSocket implements SlackWebSocketLike {
  readyState = SLACK_WS_OPEN;
  readonly sent: string[] = [];
  private readonly messageListeners = new Set<(event: SlackWebSocketMessageEvent) => void>();
  private readonly closeListeners = new Set<(event: SlackWebSocketCloseEvent) => void>();
  send(data: string): void {
    this.sent.push(data);
  }
  close(code?: number, reason?: string): void {
    if (this.readyState === SLACK_WS_CLOSED) return;
    this.readyState = SLACK_WS_CLOSED;
    for (const l of this.closeListeners) l({ code: code ?? 1000, reason: reason ?? "", wasClean: true });
  }
  emit(payload: unknown): void {
    for (const l of this.messageListeners) l({ data: JSON.stringify(payload) });
  }
  acks(): string[] {
    return this.sent.map((raw) => String((JSON.parse(raw) as Record<string, unknown>)["envelope_id"]));
  }
  addEventListener(type: string, listener: (event: never) => void): void {
    if (type === "message") this.messageListeners.add(listener as (e: SlackWebSocketMessageEvent) => void);
    if (type === "close") this.closeListeners.add(listener as (e: SlackWebSocketCloseEvent) => void);
  }
}

/** Manual clock: time moves only when a test sets it; timers never fire on their own. */
export class ManualClock implements SlackClock {
  currentMs = 1_780_000_000_000;
  now(): number {
    return this.currentMs;
  }
  setTimeout(): unknown {
    return 0;
  }
  clearTimeout(): void {}
}

export async function settle(rounds = 20): Promise<void> {
  for (let i = 0; i < rounds; i += 1) await new Promise((resolve) => setImmediate(resolve));
}

export interface IpcHarness {
  readonly frames: Array<Record<string, unknown>>;
  readonly sockets: FakeWebSocket[];
  readonly http: ReturnType<typeof recordingFetch>;
  call(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>>;
  start(extra?: Record<string, unknown>): Promise<Record<string, unknown>>;
  sidecarEvents(): Array<Record<string, unknown>>;
}

/**
 * IPC over fake Slack. `respond` answers every Web API call except apps.connections.open and
 * auth.test (answered here for team T01TEAM / bot U01BOT).
 */
export function ipcHarness(respond: Responder, options: { clock?: SlackClock } = {}): IpcHarness {
  const frames: Array<Record<string, unknown>> = [];
  const sockets: FakeWebSocket[] = [];
  const http = recordingFetch((request) => {
    const method = apiMethod(request);
    if (method === "apps.connections.open") {
      return jsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" });
    }
    if (method === "auth.test") {
      return jsonResponse({ ok: true, team_id: "T01TEAM", user_id: "U01BOT", team: "Acme" });
    }
    return respond(request);
  });
  const ipc = createSlackIpc({
    write: (frame) => frames.push(frame),
    fetchImpl: http.fetchImpl,
    webSocketFactory: () => {
      const ws = new FakeWebSocket();
      sockets.push(ws);
      return ws;
    },
    handoffTimeoutMs: 1_000,
    ...(options.clock !== undefined ? { clock: options.clock } : {}),
  });
  let nextId = 1;
  const call = async (method: string, params: Record<string, unknown>) => {
    const id = nextId++;
    assert.equal(ipc.handleLine(JSON.stringify({ id, method, params })), true);
    for (let i = 0; i < 400; i += 1) {
      const reply = frames.find((f) => f["id"] === id);
      if (reply !== undefined) return reply;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    throw new Error("no reply to " + method);
  };
  return {
    frames,
    sockets,
    http,
    call,
    start: (extra = {}) =>
      call("slack/start", {
        connectionId: "slack-main",
        appToken: APP_TOKEN,
        botToken: BOT_TOKEN,
        botUserId: "U01BOT",
        teamId: "T01TEAM",
        leaseSeq: 3,
        ...extra,
      }),
    sidecarEvents: () =>
      frames
        .map((f) => f["event"] as Record<string, unknown> | undefined)
        .filter((e): e is Record<string, unknown> => e?.["type"] === "slack_event")
        .map((e) => e["event"] as Record<string, unknown>),
  };
}

/** No frame the helper wrote may hold a token. */
export function assertNoTokens(frames: ReadonlyArray<unknown>): void {
  const all = JSON.stringify(frames);
  assert.equal(all.includes(BOT_TOKEN), false, "bot token leaked into a frame");
  assert.equal(all.includes(APP_TOKEN), false, "app token leaked into a frame");
}
