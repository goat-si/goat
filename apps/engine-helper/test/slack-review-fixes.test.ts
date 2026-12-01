import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  createSlackLeaseFence,
  MAX_SLACK_REPLY_CHUNKS,
  SLACK_WS_CLOSED,
  SLACK_WS_OPEN,
  SlackApiError,
  SlackAuthError,
  SlackLeaseFenceError,
  SlackSocketSidecar,
  type SlackClock,
  type SlackHttpFetch,
  type SlackHttpResponse,
  type SlackInboundEnvelope,
  type SlackRevocationSidecarEvent,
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

async function flushMicrotasks(rounds = 8): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await Promise.resolve();
  }
}

class FakeWebSocket implements SlackWebSocketLike {
  readyState = SLACK_WS_OPEN;
  readonly url: string;
  readonly sent: string[] = [];
  readonly closeCalls: Array<{ readonly code?: number; readonly reason?: string }> = [];
  private readonly messageListeners = new Set<(event: SlackWebSocketMessageEvent) => void>();
  private readonly closeListeners = new Set<(event: SlackWebSocketCloseEvent) => void>();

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

  emitUnexpectedClose(code = 1006, reason = "network_drop"): void {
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
    if (type === "message") {
      this.messageListeners.add(listener as (event: SlackWebSocketMessageEvent) => void);
    }
    if (type === "close") {
      this.closeListeners.add(listener as (event: SlackWebSocketCloseEvent) => void);
    }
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

const APP_TOKEN = ["xapp", "1", "A01TEST", "9999999999999", "abcdef1234567890"].join("-");
const BOT_TOKEN = ["xoxb", "111111111111", "222222222222", "SecretBotTokenValue123"].join("-");

describe("Slack sidecar review R1 fixes (P2-2 through P2-6 & P3)", () => {
  test("P2-2 & P3: postMessage escapes broadcast/user mentions and disables unfurls by default", async () => {
    const clock = new FakeClock();
    const postedBodies: Array<Record<string, unknown>> = [];

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-p2-2",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock,
      fetchImpl: async (url, init) => {
        if (url.endsWith("/chat.postMessage")) {
          postedBodies.push(JSON.parse(init.body ?? "{}") as Record<string, unknown>);
          return makeJsonResponse({ ok: true, ts: `1700001000.00000${postedBodies.length}` });
        }
        return makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" });
      },
      webSocketFactory: (url) => new FakeWebSocket(url),
    });

    const defaultRes = await sidecar.postMessage({
      leaseSeq: 1,
      replyAddress: { channelId: "C01CHAN" },
      mentionUserId: "U02USER",
      text: "<!channel> <!here> <!everyone> <@U123> **bold** [docs](https://example.com)",
    });

    assert.equal(defaultRes.ok, true);
    assert.equal(defaultRes.deliveryOutcome, "delivered");
    assert.equal(postedBodies.length, 1);
    assert.equal(
      postedBodies[0]?.text,
      "<@U02USER> &lt;!channel&gt; &lt;!here&gt; &lt;!everyone&gt; &lt;@U123&gt; *bold* <https://example.com|docs>",
    );
    assert.equal(postedBodies[0]?.unfurl_links, false);
    assert.equal(postedBodies[0]?.unfurl_media, false);

    // Explicit opt-out (`formatMrkdwn: false`) and explicit unfurl overrides are respected.
    await clock.advanceBy(1_000);
    await sidecar.postMessage({
      leaseSeq: 1,
      replyAddress: { channelId: "C01CHAN" },
      text: "<@U123> raw text",
      formatMrkdwn: false,
      unfurlLinks: true,
      unfurlMedia: true,
    });
    assert.equal(postedBodies[1]?.text, "<@U123> raw text");
    assert.equal(postedBodies[1]?.unfurl_links, true);
    assert.equal(postedBodies[1]?.unfurl_media, true);

    sidecar.shutdown();
  });

  test("P2-3: caps >10 chunks and returns non-retryable partial_unknown when chunk k > 0 fails", async () => {
    const clock = new FakeClock();
    const postedTexts: string[] = [];

    const sidecarCap = new SlackSocketSidecar({
      connectionId: "conn-cap",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      maxChunkChars: 60,
      clock,
      fetchImpl: async (url, init) => {
        if (url.endsWith("/chat.postMessage")) {
          const parsed = JSON.parse(init.body ?? "{}") as { readonly text: string };
          postedTexts.push(parsed.text);
          return makeJsonResponse({ ok: true, ts: `1700002000.0000${postedTexts.length}` });
        }
        return makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" });
      },
      webSocketFactory: (url) => new FakeWebSocket(url),
    });

    const longText = Array.from({ length: 80 }, (_, i) => `Row ${i}: status & check`).join("\n");
    const capPromise = sidecarCap.postMessage({
      leaseSeq: 1,
      replyAddress: { channelId: "C01CHAN" },
      text: longText,
    });
    for (let step = 0; step < 12; step += 1) {
      await clock.advanceBy(1_000);
    }
    const capResult = await capPromise;
    assert.equal(capResult.ok, true);
    assert.equal(capResult.deliveryOutcome, "delivered");
    assert.equal(capResult.chunksSent, MAX_SLACK_REPLY_CHUNKS);
    assert.equal(capResult.timestamps.length, MAX_SLACK_REPLY_CHUNKS);
    assert.equal(postedTexts.length, MAX_SLACK_REPLY_CHUNKS);
    for (const chunk of postedTexts) {
      assert.ok(chunk.length <= 60, `chunk exceeded 60: ${chunk.length}`);
    }
    assert.equal(postedTexts[9]?.includes("truncated"), true);
    sidecarCap.shutdown();

    // Chunk 2 (index 1) fails AFTER chunk 1 (index 0) succeeded -> partial_unknown, retryable: false.
    let callIndex = 0;
    const clock2 = new FakeClock();
    const sidecarPartial = new SlackSocketSidecar({
      connectionId: "conn-partial",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      maxChunkChars: 40,
      clock: clock2,
      fetchImpl: async () => {
        callIndex += 1;
        if (callIndex === 1) {
          return makeJsonResponse({ ok: true, ts: "1700003000.000001" });
        }
        return makeJsonResponse({ ok: false, error: `channel_not_found ${BOT_TOKEN}` }, 200);
      },
      webSocketFactory: (url) => new FakeWebSocket(url),
    });

    const partialPromise = sidecarPartial.postMessage({
      leaseSeq: 1,
      replyAddress: { channelId: "C01CHAN", threadTs: "1700003000.000000" },
      text: "First chunk paragraph text.\n\nSecond chunk paragraph that fails.",
    });
    await flushMicrotasks();
    await clock2.advanceBy(1_000);

    const partialResult = await partialPromise;
    assert.equal(partialResult.ok, false);
    if (!partialResult.ok) {
      assert.equal(partialResult.deliveryOutcome, "partial_unknown");
      assert.equal(partialResult.retryable, false);
      assert.deepEqual(partialResult.timestamps, ["1700003000.000001"]);
      assert.deepEqual(partialResult.messageTsList, ["1700003000.000001"]);
      assert.equal(partialResult.failedChunkIndex, 1);
      assert.equal(partialResult.chunksSent, 1);
      assert.equal(partialResult.error.includes("channel_not_found"), true);
      assert.equal(partialResult.error.includes(BOT_TOKEN), false);
    }

    // Chunk 0 failure still throws normally so caller can retry.
    const clock3 = new FakeClock();
    const sidecarChunk0Fail = new SlackSocketSidecar({
      connectionId: "conn-chunk0",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock: clock3,
      fetchImpl: async () => makeJsonResponse({ ok: false, error: "internal_error" }, 500),
      webSocketFactory: (url) => new FakeWebSocket(url),
    });
    await assert.rejects(
      sidecarChunk0Fail.postMessage({
        leaseSeq: 1,
        replyAddress: { channelId: "C01CHAN" },
        text: "short message",
      }),
      SlackApiError,
    );
    sidecarPartial.shutdown();
    sidecarChunk0Fail.shutdown();
  });

  test("P2-4: Socket Mode deduplicates channel mention arriving as both message and app_mention", async () => {
    const clock = new FakeClock();
    const sockets: FakeWebSocket[] = [];
    const received: SlackInboundEnvelope[] = [];

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-p2-4",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock,
      fetchImpl: async () =>
        makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" }),
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
      onInbound: (envelope) => {
        received.push(envelope);
      },
    });

    await sidecar.start();
    const ws = sockets[0];
    assert.ok(ws);
    ws.emitMessage({ type: "hello" });

    // Slack sends BOTH `message` (with <@U01BOT>) and `app_mention` with different event_ids
    // and no client_msg_id on app_mention.
    ws.emitMessage({
      type: "events_api",
      envelope_id: "env-msg-1",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01MSG1",
        event: {
          type: "message",
          channel: "C01CHAN",
          channel_type: "channel",
          user: "U02USER",
          text: "<@U01BOT> deploy v2",
          ts: "1700004000.000100",
          client_msg_id: "cmsg-1",
        },
      },
    });
    ws.emitMessage({
      type: "events_api",
      envelope_id: "env-mention-1",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev02MENTION1",
        event: {
          type: "app_mention",
          channel: "C01CHAN",
          channel_type: "channel",
          user: "U02USER",
          text: "<@U01BOT> deploy v2",
          ts: "1700004000.000100",
        },
      },
    });

    await flushMicrotasks();
    assert.equal(received.length, 1);
    assert.equal(received[0]?.surface, "mention");
    assert.equal(received[0]?.isDirectMessage, false);
    assert.equal(received[0]?.messageKey, "T01TEAM:C01CHAN:1700004000.000100");
    assert.equal(received[0]?.text, "deploy v2");
    // Both envelopes were ACKed on the wire (raw message ignored cleanly, app_mention routed once).
    assert.equal(ws.sent.length, 2);

    sidecar.shutdown();
  });

  test("P2-5: lease TTL watchdog auto-revokes sidecar, closes WS, and stops ACKing", async () => {
    const startMs = 1_764_640_000_000;
    const clock = new FakeClock(startMs);
    const sockets: FakeWebSocket[] = [];
    const events: SlackSidecarEvent[] = [];

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-ttl",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      initialLeaseExpiresAtMs: startMs + 5_000,
      clock,
      fetchImpl: async () =>
        makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=ttl" }),
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
      onEvent: (event) => {
        events.push(event);
      },
    });

    await sidecar.start();
    const ws = sockets[0];
    assert.ok(ws);
    ws.emitMessage({ type: "hello" });

    // Renewing TTL before expiry extends the lease cleanly.
    await clock.advanceBy(4_000);
    assert.equal(sidecar.isLeaseActive(), true);
    assert.equal(
      sidecar.updateLease(createSlackLeaseFence("conn-ttl", 2, startMs + 10_000)),
      true,
    );

    // Past old deadline (t=5s) sidecar is STILL active thanks to renewal.
    await clock.advanceBy(2_000);
    assert.equal(sidecar.isLeaseActive(), true);
    assert.equal(ws.closeCalls.length, 0);

    // Advance to renewed expiry (t=10s) -> auto-revokes with lease_expired, closes WS 1000.
    await clock.advanceBy(4_000);
    assert.equal(sidecar.isLeaseActive(), false);
    assert.equal(sidecar.getStatus().state, "lease_lost");
    assert.equal(sidecar.getStatus().disconnectedReason, "lease_expired");
    assert.equal(ws.closeCalls[0]?.code, 1000);
    assert.equal(clock.pendingCount(), 0);

    // Further messages on socket are NOT ACKed and outbound postMessage is rejected.
    const sentBefore = ws.sent.length;
    ws.emitMessage({
      type: "events_api",
      envelope_id: "env-after-expiry",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01EXPIRED",
        event: {
          type: "app_mention",
          channel: "C01CHAN",
          user: "U02USER",
          text: "<@U01BOT> too late",
          ts: "1700005000.000100",
        },
      },
    });
    await flushMicrotasks();
    assert.equal(ws.sent.length, sentBefore);
    await assert.rejects(
      sidecar.postMessage({
        leaseSeq: 2,
        replyAddress: { channelId: "C01CHAN" },
        text: "blocked",
      }),
      SlackLeaseFenceError,
    );
  });

  test("P2-5: skips ACK on onInbound failure or timeout so Slack redelivery succeeds on retry", async () => {
    const clock = new FakeClock();
    const sockets: FakeWebSocket[] = [];
    const delivered: SlackInboundEnvelope[] = [];
    const revocations: SlackRevocationSidecarEvent[] = [];
    let attempt = 0;

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-handoff",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      ackTimeoutMs: 500,
      clock,
      fetchImpl: async () =>
        makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=handoff" }),
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
      onInbound: async (envelope) => {
        attempt += 1;
        if (attempt === 1) {
          throw new Error("host database unavailable");
        }
        if (attempt === 2) {
          // Hang past ackTimeoutMs (500ms)
          await new Promise<void>(() => {});
        }
        delivered.push(envelope);
      },
      onRevocation: async (notice) => {
        revocations.push(notice);
      },
    });

    await sidecar.start();
    const ws = sockets[0];
    assert.ok(ws);
    ws.emitMessage({ type: "hello" });

    const env = {
      type: "events_api",
      envelope_id: "env-retry-1",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01RETRY1",
        event: {
          type: "app_mention",
          channel: "C01CHAN",
          user: "U02USER",
          text: "<@U01BOT> persist me",
          ts: "1700006000.000100",
        },
      },
    };

    // Attempt 1: onInbound rejects -> NO ACK sent, NOT cached in dedup set.
    ws.emitMessage(env);
    await flushMicrotasks();
    assert.equal(ws.sent.length, 0);
    assert.equal(delivered.length, 0);

    // Attempt 2: onInbound times out after 500ms -> NO ACK sent, NOT cached in dedup set.
    ws.emitMessage(env);
    await flushMicrotasks();
    assert.equal(ws.sent.length, 0);
    await clock.advanceBy(500);
    assert.equal(ws.sent.length, 0);
    assert.equal(delivered.length, 0);

    // Attempt 3: Slack redelivers SAME envelope_id -> succeeds, delivers once, sends ACK!
    ws.emitMessage(env);
    await flushMicrotasks();
    assert.equal(delivered.length, 1);
    assert.deepEqual(ws.sent, [JSON.stringify({ envelope_id: "env-retry-1" })]);

    // Revocation notice also awaits onRevocation before sending ACK.
    ws.emitMessage({
      type: "events_api",
      envelope_id: "env-rev-1",
      payload: {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01REV1",
        event: { type: "app_uninstalled" },
      },
    });
    await flushMicrotasks();
    assert.equal(revocations.length, 1);
    assert.equal(revocations[0]?.kind, "app_uninstalled");
    assert.equal(ws.sent.includes(JSON.stringify({ envelope_id: "env-rev-1" })), true);

    sidecar.shutdown();
  });

  test("P2-6: verifyCredentials calls auth.test, validates/learns teamId, and redacts errors", async () => {
    const clock = new FakeClock();
    const authHeaders: string[] = [];

    // 1. Valid auth.test when teamId/botUserId were initially unset learns both and enables routing.
    const sockets: FakeWebSocket[] = [];
    const received: SlackInboundEnvelope[] = [];
    const sidecarLearn = new SlackSocketSidecar({
      connectionId: "conn-auth-learn",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "",
      initialLeaseSeq: 1,
      clock,
      fetchImpl: async (url, init) => {
        if (url.endsWith("/auth.test")) {
          authHeaders.push(init.headers?.Authorization ?? "");
          return makeJsonResponse({
            ok: true,
            team_id: "T01LEARNED",
            user_id: "U01LEARNED",
            bot_id: "B01LEARNED",
            team: "Acme",
            user: "goatbot",
          });
        }
        return makeJsonResponse({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" });
      },
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
      onInbound: (env) => {
        received.push(env);
      },
    });

    const authInfo = await sidecarLearn.verifyCredentials();
    assert.equal(authHeaders[0], `Bearer ${BOT_TOKEN}`);
    assert.equal(authInfo.teamId, "T01LEARNED");
    assert.equal(authInfo.botUserId, "U01LEARNED");
    assert.equal(authInfo.botId, "B01LEARNED");

    await sidecarLearn.start();
    sockets[0]?.emitMessage({
      type: "events_api",
      envelope_id: "env-learned",
      payload: {
        type: "event_callback",
        team_id: "T01LEARNED",
        event_id: "Ev01LEARNED",
        event: {
          type: "message",
          channel: "D01DM",
          channel_type: "im",
          user: "U02USER",
          text: "hello after verify",
          ts: "1700007000.000100",
        },
      },
    });
    await flushMicrotasks();
    assert.equal(received.length, 1);
    assert.equal(received[0]?.messageKey, "T01LEARNED:D01DM:1700007000.000100");
    sidecarLearn.shutdown();

    // 2. invalid_auth echoing token throws redacted SlackAuthError.
    const sidecarInvalid = new SlackSocketSidecar({
      connectionId: "conn-auth-bad",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock,
      fetchImpl: async () =>
        makeJsonResponse({ ok: false, error: `invalid_auth for ${BOT_TOKEN}` }, 200),
      webSocketFactory: (url) => new FakeWebSocket(url),
    });
    await assert.rejects(sidecarInvalid.verifyCredentials(), (err: unknown) => {
      assert.ok(err instanceof SlackAuthError);
      assert.equal(err.slackError.includes("invalid_auth"), true);
      assert.equal(err.slackError.includes(BOT_TOKEN), false);
      assert.equal(err.message.includes(BOT_TOKEN), false);
      return true;
    });
    sidecarInvalid.shutdown();

    // 3. Workspace team_id mismatch throws SlackAuthError with slackError="team_mismatch".
    const sidecarMismatch = new SlackSocketSidecar({
      connectionId: "conn-auth-mismatch",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01EXPECTED",
      initialLeaseSeq: 1,
      clock,
      fetchImpl: async () =>
        makeJsonResponse({
          ok: true,
          team_id: "T99WRONG",
          user_id: "U01BOT",
        }),
      webSocketFactory: (url) => new FakeWebSocket(url),
    });
    await assert.rejects(sidecarMismatch.verifyCredentials(), (err: unknown) => {
      assert.ok(err instanceof SlackAuthError);
      assert.equal(err.slackError, "team_mismatch");
      return true;
    });
    sidecarMismatch.shutdown();
  });

  test("P3: honours Retry-After header when apps.connections.open returns HTTP 429 on reconnect", async () => {
    const clock = new FakeClock();
    const sockets: FakeWebSocket[] = [];
    let openAttempts = 0;

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-429-open",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      initialLeaseSeq: 1,
      clock,
      reconnect: {
        initialDelayMs: 1_000,
        maxDelayMs: 4_000,
        multiplier: 2,
        jitterRatio: 0,
      },
      fetchImpl: async () => {
        openAttempts += 1;
        if (openAttempts === 2) {
          return makeJsonResponse({ ok: false, error: "ratelimited" }, 429, {
            "Retry-After": "12",
          });
        }
        return makeJsonResponse({
          ok: true,
          url: `wss://wss-primary.slack.com/link/?ticket=t${openAttempts}`,
        });
      },
      webSocketFactory: (url) => {
        const ws = new FakeWebSocket(url);
        sockets.push(ws);
        return ws;
      },
    });

    await sidecar.start();
    assert.equal(openAttempts, 1);
    assert.equal(sockets.length, 1);
    sockets[0]?.emitMessage({ type: "hello" });

    // Disconnect with refresh_requested triggers immediate reconnect -> attempt 2 returns HTTP 429 Retry-After: 12s.
    sockets[0]?.emitMessage({ type: "disconnect", reason: "refresh_requested" });
    await flushMicrotasks();
    assert.equal(openAttempts, 2);
    assert.equal(sockets.length, 1);

    // Must NOT retry after 1s exponential backoff or even 11.999s!
    await clock.advanceBy(11_999);
    assert.equal(openAttempts, 2);
    assert.equal(sockets.length, 1);

    // At 12s, honours Retry-After and reconnects cleanly!
    await clock.advanceBy(1);
    assert.equal(openAttempts, 3);
    assert.equal(sockets.length, 2);

    sidecar.shutdown();
  });
});
