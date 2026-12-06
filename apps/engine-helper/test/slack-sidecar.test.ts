import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  createSlackLeaseFence,
  isValidSlackSocketUrl,
  parseRetryAfterMs,
  redactSlackTokens,
  resolveSlackMethodPolicy,
  SLACK_WS_CLOSED,
  SLACK_WS_OPEN,
  SlackApiError,
  SlackHttp429Error,
  SlackLeaseFenceError,
  SlackRateLimitExceededError,
  SlackRateLimitQueue,
  SlackSidecarShutdownError,
  SlackSocketSidecar,
  type SlackClock,
  type SlackHttpFetch,
  type SlackHttpRequestInit,
  type SlackHttpResponse,
  type SlackSidecarEvent,
  type SlackWebSocketCloseEvent,
  type SlackWebSocketLike,
  type SlackWebSocketMessageEvent,
} from "../src/slack/index.ts";

class FakeClock implements SlackClock {
  currentMs: number;
  private nextId = 1;
  private readonly timers = new Map<number, { readonly dueAt: number; readonly cb: () => void }>();

  constructor(startMs = 1_764_640_000_000) {
    this.currentMs = startMs;
  }

  now(): number {
    return this.currentMs;
  }

  setTimeout(callback: () => void, delayMs: number): unknown {
    const id = this.nextId++;
    this.timers.set(id, { dueAt: this.currentMs + Math.max(0, delayMs), cb: callback });
    return id;
  }

  clearTimeout(handle: unknown): void {
    if (typeof handle === "number") {
      this.timers.delete(handle);
    }
  }

  pendingCount(): number {
    return this.timers.size;
  }

  async advanceBy(ms: number): Promise<void> {
    const target = this.currentMs + Math.max(0, ms);
    for (;;) {
      let nextEntry: [number, { readonly dueAt: number; readonly cb: () => void }] | undefined;
      for (const entry of this.timers.entries()) {
        if (entry[1].dueAt <= target) {
          if (nextEntry === undefined || entry[1].dueAt < nextEntry[1].dueAt) {
            nextEntry = entry;
          }
        }
      }
      if (nextEntry === undefined) break;
      const [id, timer] = nextEntry;
      this.timers.delete(id);
      this.currentMs = timer.dueAt;
      timer.cb();
      await flushMicrotasks();
    }
    this.currentMs = target;
    await flushMicrotasks();
  }
}

async function flushMicrotasks(rounds = 6): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await Promise.resolve();
  }
}

class FakeWebSocket implements SlackWebSocketLike {
  readyState = SLACK_WS_OPEN;
  readonly url: string;
  readonly sent: string[] = [];
  readonly closeCalls: Array<{ readonly code?: number; readonly reason?: string }> = [];
  private readonly openListeners = new Set<() => void>();
  private readonly messageListeners = new Set<(event: SlackWebSocketMessageEvent) => void>();
  private readonly closeListeners = new Set<(event: SlackWebSocketCloseEvent) => void>();
  private readonly errorListeners = new Set<(event: unknown) => void>();

  constructor(url: string) {
    this.url = url;
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(code?: number, reason?: string): void {
    this.closeCalls.push({
      ...(code !== undefined ? { code } : {}),
      ...(reason !== undefined ? { reason } : {}),
    });
    if (this.readyState === SLACK_WS_CLOSED) return;
    this.readyState = SLACK_WS_CLOSED;
    const event: SlackWebSocketCloseEvent = {
      code: code ?? 1000,
      reason: reason ?? "",
      wasClean: true,
    };
    for (const listener of this.closeListeners) {
      listener(event);
    }
  }

  emitMessage(payload: unknown): void {
    const data = typeof payload === "string" ? payload : JSON.stringify(payload);
    for (const listener of this.messageListeners) {
      listener({ data });
    }
  }

  emitUnexpectedClose(code = 1006, reason = "abnormal_closure"): void {
    this.readyState = SLACK_WS_CLOSED;
    const event: SlackWebSocketCloseEvent = { code, reason, wasClean: false };
    for (const listener of this.closeListeners) {
      listener(event);
    }
  }

  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: SlackWebSocketMessageEvent) => void): void;
  addEventListener(type: "close", listener: (event: SlackWebSocketCloseEvent) => void): void;
  addEventListener(type: "error", listener: (event: unknown) => void): void;
  addEventListener(
    type: "open" | "message" | "close" | "error",
    listener:
      | (() => void)
      | ((event: SlackWebSocketMessageEvent) => void)
      | ((event: SlackWebSocketCloseEvent) => void)
      | ((event: unknown) => void),
  ): void {
    if (type === "open") this.openListeners.add(listener as () => void);
    if (type === "message") {
      this.messageListeners.add(listener as (event: SlackWebSocketMessageEvent) => void);
    }
    if (type === "close") {
      this.closeListeners.add(listener as (event: SlackWebSocketCloseEvent) => void);
    }
    if (type === "error") this.errorListeners.add(listener as (event: unknown) => void);
  }
}

function makeJsonResponse(
  body: unknown,
  status = 200,
  headers: Readonly<Record<string, string>> = {},
): SlackHttpResponse {
  const normalized = new Map<string, string>();
  for (const [key, value] of Object.entries(headers)) {
    normalized.set(key.toLowerCase(), value);
  }
  const serialized = typeof body === "string" ? body : JSON.stringify(body);
  return {
    status,
    ok: status >= 200 && status < 300,
    headers: {
      get: (name: string) => normalized.get(name.toLowerCase()) ?? null,
    },
    text: async () => serialized,
    json: async () => (typeof body === "string" ? JSON.parse(body) : body),
  };
}

describe("Slack tier rate limiter & HTTP 429 Retry-After queue", () => {
  test("maps built-in Slack API methods to tiers and enforces per-channel pacing", async () => {
    assert.equal(resolveSlackMethodPolicy("chat.postMessage").tier, "tier3");
    assert.equal(resolveSlackMethodPolicy("chat.postMessage").perChannelMinIntervalMs, 1_000);
    assert.equal(resolveSlackMethodPolicy("apps.connections.open").tier, "tier1");
    assert.equal(resolveSlackMethodPolicy("auth.test").tier, "tier2");
    assert.equal(resolveSlackMethodPolicy("conversations.info").tier, "tier3");
    assert.equal(resolveSlackMethodPolicy("users.info").tier, "tier4");
    assert.equal(resolveSlackMethodPolicy("files.info").tier, "tier4");

    const clock = new FakeClock(10_000);
    const queue = new SlackRateLimitQueue({ clock });
    const timeline: Array<{ readonly tag: string; readonly at: number }> = [];

    const p1 = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      timeline.push({ tag: "C1-first", at: clock.now() });
      return "1";
    });
    const p2 = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      timeline.push({ tag: "C1-second", at: clock.now() });
      return "2";
    });
    const p3 = queue.enqueue({ method: "chat.postMessage", channelId: "C2" }, async () => {
      timeline.push({ tag: "C2-first", at: clock.now() });
      return "3";
    });

    await flushMicrotasks();
    // C1-first and C2-first execute immediately; C1-second waits 1000ms for per-channel slot.
    assert.deepEqual(
      timeline.map((e) => e.tag),
      ["C1-first", "C2-first"],
    );

    await clock.advanceBy(1_000);
    assert.deepEqual(await Promise.all([p1, p2, p3]), ["1", "2", "3"]);
    assert.deepEqual(timeline, [
      { tag: "C1-first", at: 10_000 },
      { tag: "C2-first", at: 10_000 },
      { tag: "C1-second", at: 11_000 },
    ]);
  });

  test("handles HTTP 429 Retry-After (seconds and HTTP-date) in FIFO order and exhausts maxRetries", async () => {
    const baseMs = Date.parse("2026-12-02T05:00:00.000Z");
    assert.equal(parseRetryAfterMs("3", baseMs), 3_000);
    assert.equal(parseRetryAfterMs("Wed, 02 Dec 2026 05:00:07 GMT", baseMs), 7_000);

    const clock = new FakeClock(baseMs);
    const queue = new SlackRateLimitQueue({ clock, maxRetries: 2 });
    const order: string[] = [];
    let firstAttempts = 0;

    const first = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      firstAttempts += 1;
      order.push(`first#${firstAttempts}@${clock.now() - baseMs}`);
      if (firstAttempts === 1) {
        throw new SlackHttp429Error({ retryAfterHeader: "3" });
      }
      return "ok-1";
    });
    const second = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      order.push(`second@${clock.now() - baseMs}`);
      return "ok-2";
    });

    await flushMicrotasks();
    assert.deepEqual(order, ["first#1@0"]);

    await clock.advanceBy(2_999);
    assert.deepEqual(order, ["first#1@0"]);

    await clock.advanceBy(1);
    assert.equal(await first, "ok-1");
    assert.deepEqual(order, ["first#1@0", "first#2@3000"]);

    await clock.advanceBy(1_000);
    assert.equal(await second, "ok-2");
    assert.deepEqual(order, ["first#1@0", "first#2@3000", "second@4000"]);

    // Exhaust maxRetries
    const doomed = queue.enqueue({ method: "files.info", maxRetries: 1 }, async () => {
      throw new SlackHttp429Error({ retryAfterHeader: "2" });
    });
    await flushMicrotasks();
    await clock.advanceBy(2_000);
    await assert.rejects(doomed, (err: unknown) => {
      assert.ok(err instanceof SlackRateLimitExceededError);
      assert.equal(err.attempts, 2);
      assert.equal(err.retryAfterMs, 2_000);
      return true;
    });
  });

  test("abortAll rejects sleeping and queued requests immediately", async () => {
    const clock = new FakeClock(50_000);
    const queue = new SlackRateLimitQueue({ clock });

    const first = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      throw new SlackHttp429Error({ retryAfterHeader: "30" });
    });
    const second = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => "never");

    await flushMicrotasks();
    queue.abortAll("lease_lost");

    await assert.rejects(first, SlackSidecarShutdownError);
    await assert.rejects(second, SlackSidecarShutdownError);
    assert.equal(clock.pendingCount(), 0);
  });

  test("respects global 429 backoff across separate channel lanes", async () => {
    const clock = new FakeClock(20_000);
    const queue = new SlackRateLimitQueue({ clock });
    const ran: Array<{ readonly lane: string; readonly at: number }> = [];
    let c1Attempt = 0;

    const p1 = queue.enqueue({ method: "chat.postMessage", channelId: "C1" }, async () => {
      c1Attempt += 1;
      ran.push({ lane: `C1#${c1Attempt}`, at: clock.now() });
      if (c1Attempt === 1) {
        throw new SlackHttp429Error({ retryAfterHeader: "5", isGlobal: true });
      }
      return "c1-ok";
    });
    await flushMicrotasks();

    const p2 = queue.enqueue({ method: "chat.postMessage", channelId: "C2" }, async () => {
      ran.push({ lane: "C2", at: clock.now() });
      return "c2-ok";
    });
    await flushMicrotasks();
    // C2 must wait because C1 triggered a 5s global backoff.
    assert.deepEqual(ran, [{ lane: "C1#1", at: 20_000 }]);

    await clock.advanceBy(5_000);
    assert.deepEqual(await Promise.all([p1, p2]), ["c1-ok", "c2-ok"]);
    assert.equal(ran.length, 3);
    assert.equal(ran[1]?.at, 25_000);
    assert.equal(ran[2]?.at, 25_000);
  });
});

describe("SlackSocketSidecar end-to-end deterministic tests", () => {
  const APP_TOKEN = ["xapp", "1", "A01TEST", "9999999999999", "abcdef1234567890"].join("-");
  const BOT_TOKEN = ["xoxb", "111111111111", "222222222222", "SecretBotTokenValue123"].join("-");

  function createHarness(options?: {
    readonly fetchImpl?: SlackHttpFetch;
    readonly maxChunkChars?: number;
  }) {
    const clock = new FakeClock(1_764_640_000_000);
    const sockets: FakeWebSocket[] = [];
    const events: SlackSidecarEvent[] = [];
    const fetchCalls: Array<{ readonly url: string; readonly init: SlackHttpRequestInit }> = [];
    let postCounter = 0;

    const defaultFetch: SlackHttpFetch = async (url, init) => {
      fetchCalls.push({ url, init });
      if (url.endsWith("/apps.connections.open")) {
        return makeJsonResponse({
          ok: true,
          url: `wss://wss-primary.slack.com/link/?ticket=secret-ticket-${sockets.length + 1}&app_id=A01`,
        });
      }
      if (url.endsWith("/chat.postMessage")) {
        postCounter += 1;
        return makeJsonResponse({ ok: true, ts: `1700000100.00000${postCounter}` });
      }
      return makeJsonResponse({ ok: false, error: "unknown_method" }, 404);
    };

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-1",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      ...(options?.maxChunkChars !== undefined ? { maxChunkChars: options.maxChunkChars } : {}),
      clock,
      reconnect: {
        initialDelayMs: 1_000,
        maxDelayMs: 4_000,
        multiplier: 2,
        jitterRatio: 0,
      },
      fetchImpl: options?.fetchImpl ?? defaultFetch,
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
      onEvent: (event) => {
        events.push(event);
      },
    });

    return { clock, sockets, events, fetchCalls, sidecar };
  }

  test("connects via apps.connections.open, processes hello, acks after handoff & deduplicates envelopes", async () => {
    const h = createHarness();
    let ackSeenDuringInbound = false;

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-ack",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock: h.clock,
      fetchImpl: async (url, init) => {
        h.fetchCalls.push({ url, init });
        return makeJsonResponse({
          ok: true,
          url: "wss://wss-primary.slack.com/link/?ticket=tok123",
        });
      },
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        h.sockets.push(ws);
        return ws;
      },
      onEvent: (event) => {
        h.events.push(event);
        if (event.type === "inbound") {
          ackSeenDuringInbound =
            h.sockets[0]?.sent.includes(JSON.stringify({ envelope_id: "env-1" })) ?? false;
        }
      },
    });

    await sidecar.start();
    assert.equal(h.fetchCalls[0]?.init.headers?.Authorization, `Bearer ${APP_TOKEN}`);
    assert.equal(h.sockets.length, 1);

    const ws = h.sockets[0];
    assert.ok(ws);
    ws.emitMessage({
      type: "hello",
      connection_info: { approximate_connection_time: 18060 },
    });
    assert.equal(sidecar.getStatus().state, "connected");
    assert.equal(sidecar.getStatus().approximateConnectionTime, 18060);

    const envelope = {
      type: "events_api",
      envelope_id: "env-1",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01HELLO",
        event: {
          type: "app_mention",
          channel: "C01CHAN",
          user: "U02USER",
          text: "<@U01BOT> status check",
          ts: "1700000200.000100",
        },
      },
    };

    ws.emitMessage(envelope);
    await flushMicrotasks();
    // P2-5: ACK is sent ONLY after host handoff completes, never before.
    assert.equal(ackSeenDuringInbound, false);
    assert.equal(ws.sent.includes(JSON.stringify({ envelope_id: "env-1" })), true);

    // Duplicate envelope_id is acked again on the wire but NOT re-dispatched as inbound.
    ws.emitMessage(envelope);
    await flushMicrotasks();
    assert.equal(ws.sent.length, 2);
    const inbounds = h.events.filter((e) => e.type === "inbound");
    assert.equal(inbounds.length, 1);
    const acks = h.events.filter((e) => e.type === "ack");
    assert.deepEqual(acks, [
      { type: "ack", envelopeId: "env-1", duplicate: false },
      { type: "ack", envelopeId: "env-1", duplicate: true },
    ]);

    sidecar.shutdown();
  });

  test("handles disconnect refresh_requested, link_disabled, and exponential backoff reconnect", async () => {
    const h = createHarness();
    await h.sidecar.start();
    assert.equal(h.sockets.length, 1);
    h.sockets[0]?.emitMessage({ type: "hello" });

    // refresh_requested closes old socket cleanly (1000) and reconnects immediately
    h.sockets[0]?.emitMessage({ type: "disconnect", reason: "refresh_requested" });
    await flushMicrotasks();
    assert.equal(h.sockets[0]?.closeCalls[0]?.code, 1000);
    assert.equal(h.sockets.length, 2);
    h.sockets[1]?.emitMessage({ type: "hello" });
    assert.equal(h.sidecar.getStatus().state, "connected");

    // Unexpected close triggers exponential backoff: 1000ms -> reconnect
    h.sockets[1]?.emitUnexpectedClose(1006, "network_drop");
    assert.equal(h.sidecar.getStatus().state, "reconnecting");
    assert.equal(h.sidecar.getStatus().reconnectAttempt, 1);

    await h.clock.advanceBy(999);
    assert.equal(h.sockets.length, 2);
    await h.clock.advanceBy(1);
    assert.equal(h.sockets.length, 3);

    // Second unexpected close before hello backs off to 2000ms
    h.sockets[2]?.emitUnexpectedClose(1006, "drop_2");
    assert.equal(h.sidecar.getStatus().reconnectAttempt, 2);
    await h.clock.advanceBy(1_999);
    assert.equal(h.sockets.length, 3);
    await h.clock.advanceBy(1);
    assert.equal(h.sockets.length, 4);

    // link_disabled halts reconnect permanently
    h.sockets[3]?.emitMessage({ type: "disconnect", reason: "link_disabled" });
    await flushMicrotasks();
    assert.equal(h.sidecar.getStatus().state, "error");
    assert.equal(h.sidecar.getStatus().lastError, "link_disabled");
    assert.equal(h.clock.pendingCount(), 0);
    await h.clock.advanceBy(10_000);
    assert.equal(h.sockets.length, 4);
  });

  test("posts multi-chunk replies with HTTP 429 Retry-After retry", async () => {
    const postedBodies: Array<Record<string, unknown>> = [];
    let attemptCount = 0;

    const h = createHarness({
      maxChunkChars: 40,
      fetchImpl: async (url, init) => {
        if (url.endsWith("/apps.connections.open")) {
          return makeJsonResponse({
            ok: true,
            url: "wss://wss-primary.slack.com/link/?ticket=ok",
          });
        }
        attemptCount += 1;
        if (attemptCount === 2) {
          return makeJsonResponse({ ok: false, error: "ratelimited" }, 429, {
            "Retry-After": "4",
          });
        }
        postedBodies.push(JSON.parse(init.body ?? "{}") as Record<string, unknown>);
        return makeJsonResponse({ ok: true, ts: `1700000500.00000${postedBodies.length}` });
      },
    });

    await h.sidecar.start();
    const postPromise = h.sidecar.postMessage({
      leaseSeq: 1,
      replyAddress: { channelId: "C01CHAN", threadTs: "1700000100.000100" },
      text: "First paragraph line here.\n\nSecond paragraph line that splits.",
      blocks: [{ type: "section", text: { type: "mrkdwn", text: "done" } }],
    });

    await flushMicrotasks();
    // Chunk 1 sent at t=0, chunk 2 waits 1s per-channel then hits 429 Retry-After: 4s
    await h.clock.advanceBy(1_000);
    assert.equal(postedBodies.length, 1);

    await h.clock.advanceBy(4_000);
    const result = await postPromise;
    assert.equal(result.chunksSent, 2);
    assert.equal(result.firstTs, "1700000500.000001");
    assert.equal(postedBodies.length, 2);
    assert.equal(postedBodies[0]?.thread_ts, "1700000100.000100");
    assert.equal(postedBodies[0]?.blocks, undefined);
    assert.ok(Array.isArray(postedBodies[1]?.blocks));

    h.sidecar.shutdown();
  });

  test("enforces monotonic leaseSeq fencing and graceful shutdown on revokeLease", async () => {
    let chatCalls = 0;
    const h = createHarness({
      fetchImpl: async (url) => {
        if (url.endsWith("/apps.connections.open")) {
          return makeJsonResponse({
            ok: true,
            url: "wss://wss-primary.slack.com/link/?ticket=lease",
          });
        }
        chatCalls += 1;
        if (chatCalls === 1) {
          return makeJsonResponse({ ok: false, error: "ratelimited" }, 429, {
            "Retry-After": "10",
          });
        }
        return makeJsonResponse({ ok: true, ts: "1700000900.000001" });
      },
    });

    await h.sidecar.start();
    h.sockets[0]?.emitMessage({ type: "hello" });

    // Stale/equal lease updates rejected; strictly greater accepted
    assert.equal(h.sidecar.updateLease(createSlackLeaseFence("conn-1", 1)), false);
    assert.equal(h.sidecar.updateLease(createSlackLeaseFence("conn-other", 2)), false);
    assert.equal(h.sidecar.updateLease(createSlackLeaseFence("conn-1", 2)), true);
    assert.equal(h.sidecar.getLease().leaseSeq, 2);

    // Stale leaseSeq on postMessage rejected before any HTTP call
    await assert.rejects(
      h.sidecar.postMessage({
        leaseSeq: 1,
        replyAddress: { channelId: "C01CHAN" },
        text: "stale",
      }),
      SlackLeaseFenceError,
    );
    assert.equal(chatCalls, 0);

    // Stale revokeLease for seq 1 is ignored
    assert.equal(h.sidecar.revokeLease("stale_revoke", 1), false);
    assert.equal(h.sidecar.isLeaseActive(), true);

    // Start an outbound request that gets rate-limited and sleeps in the queue
    const pendingPost = h.sidecar.postMessage({
      leaseSeq: 2,
      replyAddress: { channelId: "C01CHAN" },
      text: "queued outbound",
    });
    await flushMicrotasks();
    assert.equal(chatCalls, 1);

    // Revoke active lease -> closes WS with 1000, aborts queued post, blocks reconnects & new calls
    assert.equal(h.sidecar.revokeLease("host_failover", 2), true);
    assert.equal(h.sidecar.revokeLease("duplicate_revoke", 2), false);
    assert.equal(h.sidecar.getStatus().state, "lease_lost");
    assert.equal(h.sockets[0]?.closeCalls[0]?.code, 1000);
    assert.equal(h.sockets[0]?.closeCalls[0]?.reason, "lease_lost");

    await assert.rejects(pendingPost, SlackSidecarShutdownError);
    await assert.rejects(
      h.sidecar.postMessage({
        leaseSeq: 2,
        replyAddress: { channelId: "C01CHAN" },
        text: "after revoke",
      }),
      SlackLeaseFenceError,
    );
    await assert.rejects(h.sidecar.start(), SlackLeaseFenceError);
    assert.equal(h.sidecar.updateLease(createSlackLeaseFence("conn-1", 3)), false);
    assert.equal(h.clock.pendingCount(), 0);
  });

  test("redacts xapp-, xoxb-, Bearer headers, and tickets from all error strings", async () => {
    const userToken = ["xoxp", "123", "456"].join("-");
    const raw = `Auth failed Authorization: Bearer ${BOT_TOKEN} app=${APP_TOKEN} user=${userToken} wss://wss.slack.com/link/?ticket=secret99`;
    const redacted = redactSlackTokens(raw);
    assert.equal(redacted.includes(APP_TOKEN), false);
    assert.equal(redacted.includes(BOT_TOKEN), false);
    assert.equal(redacted.includes(userToken), false);
    assert.equal(redacted.includes("secret99"), false);

    assert.equal(isValidSlackSocketUrl("wss://wss-primary.slack.com/link/?ticket=abc"), true);
    assert.equal(isValidSlackSocketUrl("ws://wss-primary.slack.com/link/"), false);
    assert.equal(isValidSlackSocketUrl("wss://evil.example.com/link/"), false);

    // Ensure failed API calls echoing credentials still produce redacted errors
    const h = createHarness({
      fetchImpl: async (url) => {
        if (url.endsWith("/apps.connections.open")) {
          return makeJsonResponse(`rejected ${APP_TOKEN} Bearer ${BOT_TOKEN}`, 500);
        }
        return makeJsonResponse(`failed ${BOT_TOKEN}`, 500);
      },
    });

    await assert.rejects(h.sidecar.start(), (err: unknown) => {
      assert.ok(err instanceof SlackApiError);
      assert.equal(err.message.includes(APP_TOKEN), false);
      assert.equal(err.message.includes(BOT_TOKEN), false);
      return true;
    });

    const h2 = createHarness({
      fetchImpl: async (url) => {
        if (url.endsWith("/apps.connections.open")) {
          return makeJsonResponse({
            ok: true,
            url: "wss://wss-primary.slack.com/link/?ticket=t1",
          });
        }
        return makeJsonResponse({ ok: false, error: `invalid_auth for ${BOT_TOKEN}` }, 200);
      },
    });
    await h2.sidecar.start();
    await assert.rejects(
      h2.sidecar.postMessage({
        leaseSeq: 1,
        replyAddress: { channelId: "C01CHAN" },
        text: "hi",
      }),
      (err: unknown) => {
        assert.ok(err instanceof SlackApiError);
        assert.equal(err.message.includes(BOT_TOKEN), false);
        assert.equal(err.slackError.includes(BOT_TOKEN), false);
        return true;
      },
    );
    h2.sidecar.shutdown();
  });

  test("P2-6: requestSlackSocketUrl sets default timeout signal and sidecar aborts openConnection on shutdown/revokeLease", async () => {
    const { requestSlackSocketUrl } = await import("../src/slack/webApi.ts");

    // 1) requestSlackSocketUrl without caller signal still supplies a default AbortSignal
    let defaultSignal: AbortSignal | undefined;
    const url = await requestSlackSocketUrl(
      async (_endpoint, init) => {
        defaultSignal = init.signal;
        return makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=ok" });
      },
      "https://slack.com/api",
      APP_TOKEN,
    );
    assert.equal(url, "wss://wss-primary.slack.com/link/?ticket=ok");
    assert.ok(defaultSignal instanceof AbortSignal, "default timeout AbortSignal must be passed to fetchImpl");

    // 2) SlackSocketSidecar.shutdown() aborts an in-flight apps.connections.open call
    let shutdownOpenSignal: AbortSignal | undefined;
    const hShutdown = createHarness({
      fetchImpl: async (endpoint, init) => {
        if (endpoint.endsWith("/apps.connections.open")) {
          shutdownOpenSignal = init.signal;
          return new Promise<SlackHttpResponse>((_, reject) => {
            init.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
          });
        }
        return makeJsonResponse({ ok: true });
      },
    });
    const startDuringShutdown = hShutdown.sidecar.start();
    await flushMicrotasks();
    assert.ok(shutdownOpenSignal instanceof AbortSignal, "openConnection must pass lifecycle AbortSignal");
    assert.equal(shutdownOpenSignal.aborted, false);
    hShutdown.sidecar.shutdown("test_stop");
    assert.equal(shutdownOpenSignal.aborted, true, "shutdown() must abort in-flight apps.connections.open");
    await assert.rejects(startDuringShutdown, SlackApiError);

    // 3) SlackSocketSidecar.revokeLease() aborts an in-flight apps.connections.open call
    let revokeOpenSignal: AbortSignal | undefined;
    const hRevoke = createHarness({
      fetchImpl: async (endpoint, init) => {
        if (endpoint.endsWith("/apps.connections.open")) {
          revokeOpenSignal = init.signal;
          return new Promise<SlackHttpResponse>((_, reject) => {
            init.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
          });
        }
        return makeJsonResponse({ ok: true });
      },
    });
    const startDuringRevoke = hRevoke.sidecar.start();
    await flushMicrotasks();
    assert.ok(revokeOpenSignal instanceof AbortSignal, "openConnection must pass lifecycle AbortSignal");
    assert.equal(revokeOpenSignal.aborted, false);
    hRevoke.sidecar.revokeLease("lease_failover", 1);
    assert.equal(revokeOpenSignal.aborted, true, "revokeLease() must abort in-flight apps.connections.open");
    await assert.rejects(startDuringRevoke, SlackApiError);
  });
});
