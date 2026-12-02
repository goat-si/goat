import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  createSlackIpcServer,
  SLACK_WS_CLOSED,
  SLACK_WS_OPEN,
  SlackSocketSidecar,
  type SlackClock,
  type SlackHttpFetch,
  type SlackHttpResponse,
  type SlackSidecarEvent,
  type SlackWebSocketCloseEvent,
  type SlackWebSocketLike,
  type SlackWebSocketMessageEvent,
} from "../src/slack/index.ts";

class FakeClock implements SlackClock {
  private currentMs: number;
  private nextId = 1;
  private readonly timers = new Map<number, { atMs: number; fn: () => void }>();

  constructor(startMs = 1_700_000_000_000) {
    this.currentMs = startMs;
  }

  now(): number {
    return this.currentMs;
  }

  setTimeout(callback: () => void, delayMs: number): unknown {
    const id = this.nextId;
    this.nextId += 1;
    this.timers.set(id, { atMs: this.currentMs + Math.max(0, delayMs), fn: callback });
    return id;
  }

  clearTimeout(handle: unknown): void {
    if (typeof handle === "number") {
      this.timers.delete(handle);
    }
  }

  advance(ms: number): void {
    this.currentMs += ms;
    const due: Array<[number, { atMs: number; fn: () => void }]> = [];
    for (const [id, entry] of this.timers.entries()) {
      if (entry.atMs <= this.currentMs) due.push([id, entry]);
    }
    due.sort((a, b) => a[1].atMs - b[1].atMs);
    for (const [id, entry] of due) {
      if (this.timers.delete(id)) entry.fn();
    }
  }
}

class FakeWebSocket implements SlackWebSocketLike {
  readyState = SLACK_WS_OPEN;
  readonly sent: string[] = [];
  private readonly listeners = new Map<string, Set<(...args: unknown[]) => void>>();

  send(data: string): void {
    this.sent.push(data);
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState === SLACK_WS_CLOSED) return;
    this.readyState = SLACK_WS_CLOSED;
    const closeEvent: SlackWebSocketCloseEvent = { code, reason, wasClean: true };
    for (const fn of this.listeners.get("close") ?? []) fn(closeEvent);
  }

  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: SlackWebSocketMessageEvent) => void): void;
  addEventListener(type: "close", listener: (event: SlackWebSocketCloseEvent) => void): void;
  addEventListener(type: "error", listener: (event: unknown) => void): void;
  addEventListener(type: string, listener: (...args: never[]) => void): void {
    let set = this.listeners.get(type);
    if (set === undefined) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener as (...args: unknown[]) => void);
  }

  receiveJson(frame: unknown): void {
    const msg: SlackWebSocketMessageEvent = { data: JSON.stringify(frame) };
    for (const fn of this.listeners.get("message") ?? []) fn(msg);
  }
}

function makeHttpResponse(
  status: number,
  body: unknown,
  headers: Record<string, string> = {},
): SlackHttpResponse {
  const lower = new Map<string, string>();
  for (const [k, v] of Object.entries(headers)) lower.set(k.toLowerCase(), v);
  const textBody = typeof body === "string" ? body : JSON.stringify(body);
  return {
    status,
    ok: status >= 200 && status < 300,
    headers: { get: (name) => lower.get(name.toLowerCase()) ?? null },
    text: async () => textBody,
    json: async () => (typeof body === "string" ? JSON.parse(body) : body),
  };
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 8; i += 1) {
    await Promise.resolve();
  }
}

describe("SlackSocketSidecar interactive & slash_commands handling", () => {
  it("emits, ACKs once, deduplicates, and guards interactive Block Kit button clicks", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const events: SlackSidecarEvent[] = [];

    const fetchImpl: SlackHttpFetch = async (url) => {
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=abc" });
      }
      return makeHttpResponse(404, { ok: false, error: "not_found" });
    };

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-1",
      appToken: "xapp-1-A123-456-secretapp",
      botToken: "xoxb-123-456-secretbot",
      botUserId: "U_BOT",
      teamId: "T111",
      initialLeaseSeq: 1,
      initialLeaseExpiresAtMs: clock.now() + 30_000,
      channelScope: "listed",
      allowedChannelIds: new Set(["C_ALLOWED"]),
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
      onEvent: (event) => {
        events.push(event);
      },
    });

    await sidecar.start();
    socket.receiveJson({ type: "hello", connection_info: { approximate_connection_time: 60 } });

    const blockActionEnvelope = {
      type: "interactive",
      envelope_id: "env-int-1",
      payload: {
        type: "block_actions",
        token: "xoxb-legacy-verification-token-should-be-stripped",
        team: { id: "T111" },
        user: { id: "U_HUMAN" },
        channel: { id: "C_ALLOWED" },
        message: { ts: "1700000001.000100", thread_ts: "1700000000.000050" },
        actions: [{ action_id: "approve_run", value: "yes" }],
        response_url: "https://hooks.slack.com/actions/T111/123/xyz",
        trigger_id: "trig-1",
      },
    };

    socket.receiveJson(blockActionEnvelope);
    await flushMicrotasks();

    const interactiveEvents = events.filter((e) => e.type === "interactive");
    assert.equal(interactiveEvents.length, 1);
    const first = interactiveEvents[0];
    assert.equal(first?.type, "interactive");
    if (first?.type === "interactive") {
      assert.equal(first.event.connectionId, "conn-1");
      assert.equal(first.event.leaseSeq, 1);
      assert.equal(first.event.envelopeId, "env-int-1");
      assert.equal(first.event.teamId, "T111");
      assert.equal(first.event.channelId, "C_ALLOWED");
      assert.equal(first.event.userId, "U_HUMAN");
      assert.equal(first.event.threadTs, "1700000000.000050");
      assert.equal(first.event.messageTs, "1700000001.000100");
      assert.equal(first.event.actionId, "approve_run");
      assert.equal(first.event.actionValue, "yes");
      assert.equal(first.event.responseUrl, "https://hooks.slack.com/actions/T111/123/xyz");
      assert.equal(first.event.triggerId, "trig-1");
      assert.equal("token" in first.event.rawPayload, false);
    }

    // ACK sent once.
    assert.deepEqual(socket.sent.map((s) => JSON.parse(s)), [{ envelope_id: "env-int-1" }]);

    // Redelivered duplicate envelope_id -> ACKed again, NOT re-emitted!
    socket.receiveJson(blockActionEnvelope);
    await flushMicrotasks();
    assert.equal(events.filter((e) => e.type === "interactive").length, 1);
    assert.equal(socket.sent.length, 2);

    // Self-loop (user_id === botUserId) -> ignored (ACKed, not emitted).
    socket.receiveJson({
      ...blockActionEnvelope,
      envelope_id: "env-int-self",
      payload: { ...blockActionEnvelope.payload, user: { id: "U_BOT" } },
    });
    // Team mismatch -> ignored.
    socket.receiveJson({
      ...blockActionEnvelope,
      envelope_id: "env-int-team",
      payload: { ...blockActionEnvelope.payload, team: { id: "T_OTHER" } },
    });
    // Disallowed channel -> ignored.
    socket.receiveJson({
      ...blockActionEnvelope,
      envelope_id: "env-int-chan",
      payload: { ...blockActionEnvelope.payload, channel: { id: "C_BLOCKED" } },
    });
    await flushMicrotasks();
    assert.equal(events.filter((e) => e.type === "interactive").length, 1);

    // Lease expired -> neither ACKed nor emitted.
    clock.advance(31_000);
    const sentBeforeExpiry = socket.sent.length;
    socket.receiveJson({
      ...blockActionEnvelope,
      envelope_id: "env-int-after-expiry",
    });
    await flushMicrotasks();
    assert.equal(events.filter((e) => e.type === "interactive").length, 1);
    assert.equal(socket.sent.length, sentBeforeExpiry);

    sidecar.shutdown();
  });

  it("emits, ACKs once, deduplicates, and guards slash_commands envelopes", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const events: SlackSidecarEvent[] = [];

    const fetchImpl: SlackHttpFetch = async (url) => {
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=abc" });
      }
      return makeHttpResponse(404, { ok: false, error: "not_found" });
    };

    const sidecar = new SlackSocketSidecar({
      connectionId: "conn-slash",
      appToken: "xapp-1-A123-456-secretapp",
      botToken: "xoxb-123-456-secretbot",
      botUserId: "U_BOT",
      teamId: "T111",
      initialLeaseSeq: 2,
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
      onEvent: (event) => {
        events.push(event);
      },
    });

    await sidecar.start();
    socket.receiveJson({ type: "hello" });

    const slashEnvelope = {
      type: "slash_commands",
      envelope_id: "env-slash-1",
      payload: {
        token: "legacy-secret-token",
        team_id: "T111",
        channel_id: "C222",
        user_id: "U_ALICE",
        command: "/goat",
        text: "deploy staging",
        response_url: "https://hooks.slack.com/commands/T111/456/abc",
        trigger_id: "trig-slash-1",
      },
    };

    socket.receiveJson(slashEnvelope);
    socket.receiveJson(slashEnvelope);
    await flushMicrotasks();

    const slashEvents = events.filter((e) => e.type === "slash_command");
    assert.equal(slashEvents.length, 1);
    const cmd = slashEvents[0];
    assert.equal(cmd?.type, "slash_command");
    if (cmd?.type === "slash_command") {
      assert.equal(cmd.event.command, "/goat");
      assert.equal(cmd.event.text, "deploy staging");
      assert.equal(cmd.event.channelId, "C222");
      assert.equal(cmd.event.userId, "U_ALICE");
      assert.equal(cmd.event.teamId, "T111");
      assert.equal("token" in cmd.event.rawPayload, false);
    }

    // Self-loop and team mismatch ignored.
    socket.receiveJson({
      ...slashEnvelope,
      envelope_id: "env-slash-bot",
      payload: { ...slashEnvelope.payload, user_id: "U_BOT" },
    });
    socket.receiveJson({
      ...slashEnvelope,
      envelope_id: "env-slash-wrong-team",
      payload: { ...slashEnvelope.payload, team_id: "T_WRONG" },
    });
    await flushMicrotasks();
    assert.equal(events.filter((e) => e.type === "slash_command").length, 1);

    sidecar.shutdown();
  });
});

describe("Slack NDJSON IPC server", () => {
  it("handles slack.start, slack.renew_lease, slack.send (delivered/permanent/ambiguous), slack.ping, slack.stop, and redacts tokens", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const lines: Array<Record<string, unknown>> = [];
    let exitCode: number | null = null;
    let postCall = 0;

    const appToken = "xapp-1-A999-888-supersecretapp";
    const botToken = "xoxb-999-888-supersecretbot";

    const fetchImpl: SlackHttpFetch = async (url) => {
      if (url.endsWith("/auth.test")) {
        return makeHttpResponse(200, {
          ok: true,
          team_id: "T01IPC001",
          user_id: "U01BOTIPC",
          team: "Acme Workspace",
        });
      }
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=secret" });
      }
      if (url.endsWith("/chat.postMessage")) {
        postCall += 1;
        if (postCall === 1) {
          return makeHttpResponse(200, { ok: true, ts: "1700000010.000100" });
        }
        if (postCall === 2) {
          return makeHttpResponse(200, { ok: false, error: "channel_not_found" });
        }
        // Multi-chunk partial_unknown: chunk 1 succeeds, chunk 2 fails permanently.
        if (postCall === 3) {
          return makeHttpResponse(200, { ok: true, ts: "1700000020.000100" });
        }
        return makeHttpResponse(200, {
          ok: false,
          error: `internal_error_leaking_${botToken}`,
        });
      }
      return makeHttpResponse(404, { ok: false, error: "unknown_endpoint" });
    };

    const server = createSlackIpcServer({
      write: (line, done) => {
        lines.push(JSON.parse(line) as Record<string, unknown>);
        done?.();
      },
      exit: (code) => {
        exitCode = code;
      },
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
    });

    const responseById = (id: number): Record<string, unknown> => {
      const found = lines.find((l) => l.id === id);
      assert.ok(found, `expected response for id=${id}`);
      return found;
    };

    // 1. slack.start
    server.handleLine(
      JSON.stringify({
        id: 1,
        method: "slack.start",
        params: {
          connectionId: "default",
          appToken,
          botToken,
          initialLeaseSeq: 1,
          initialLeaseExpiresAtMs: clock.now() + 15_000,
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const startRes = responseById(1).result as Record<string, unknown>;
    assert.equal(startRes.ok, true);
    socket.receiveJson({ type: "hello" });
    await flushMicrotasks();
    assert.equal((startRes.authInfo as Record<string, unknown>).teamId, "T01IPC001");
    assert.equal((startRes.authInfo as Record<string, unknown>).botUserId, "U01BOTIPC");
    assert.equal((startRes.authInfo as Record<string, unknown>).teamName, "Acme Workspace");

    // 2. slack.renew_lease
    server.handleLine(
      JSON.stringify({
        id: 2,
        method: "slack.renew_lease",
        params: {
          connectionId: "default",
          leaseSeq: 2,
          expiresAtMs: clock.now() + 30_000,
        },
      }),
    );
    await flushMicrotasks();
    const renewRes = responseById(2).result as Record<string, unknown>;
    assert.equal(renewRes.updated, true);

    // 3. slack.send -> delivered
    server.handleLine(
      JSON.stringify({
        id: 3,
        method: "slack.send",
        params: {
          leaseSeq: 2,
          replyAddress: { channelId: "C123", threadTs: "1700000001.000100" },
          text: "Hello from GOAT!",
        },
      }),
    );
    await flushMicrotasks();
    clock.advance(1_500);
    await flushMicrotasks();
    const sendOk = responseById(3).result as Record<string, unknown>;
    assert.equal(sendOk.outcome, "delivered");
    assert.equal(sendOk.slackMessageTs, "1700000010.000100");

    // 4. slack.send -> permanent error
    server.handleLine(
      JSON.stringify({
        id: 4,
        method: "slack.send",
        params: {
          leaseSeq: 2,
          replyAddress: { channelId: "C999GONE" },
          text: "No channel",
        },
      }),
    );
    await flushMicrotasks();
    clock.advance(1_500);
    await flushMicrotasks();
    const sendPerm = responseById(4).result as Record<string, unknown>;
    assert.equal(sendPerm.outcome, "permanent");
    assert.equal(sendPerm.code, "channel_not_found");

    // 5. slack.send -> partial_unknown (ambiguous!) on chunk 2 failure + token redaction
    server.handleLine(
      JSON.stringify({
        id: 5,
        method: "slack.send",
        params: {
          leaseSeq: 2,
          replyAddress: { channelId: "C123" },
          text: `${"a".repeat(3800)}\n\n${"b".repeat(3800)}`,
        },
      }),
    );
    await flushMicrotasks();
    clock.advance(1_500);
    await flushMicrotasks();
    clock.advance(1_500);
    await flushMicrotasks();
    const sendAmb = responseById(5).result as Record<string, unknown>;
    assert.equal(sendAmb.outcome, "ambiguous");
    assert.equal(sendAmb.code, "partial_unknown");
    assert.deepEqual(sendAmb.deliveredTimestamps, ["1700000020.000100"]);

    // 6. slack.ping
    server.handleLine(JSON.stringify({ id: 6, method: "slack.ping", params: {} }));
    await flushMicrotasks();
    clock.advance(1_500);
    await flushMicrotasks();
    const pingRes = responseById(6).result as Record<string, unknown>;
    assert.equal(pingRes.ok, true);
    assert.equal(pingRes.ready, true);
    assert.equal(pingRes.teamName, "Acme Workspace");
    assert.equal(pingRes.botUserId, "U01BOTIPC");

    // 7. Forwarded interactive event over stdout NDJSON
    socket.receiveJson({
      type: "interactive",
      envelope_id: "env-ipc-int-1",
      payload: {
        type: "block_actions",
        team: { id: "T01IPC001" },
        user: { id: "U01USER01" },
        channel: { id: "C123" },
        actions: [{ action_id: "confirm", value: "ok" }],
      },
    });
    await flushMicrotasks();
    const forwardedInteractive = lines.find(
      (l) =>
        typeof l.slackEvent === "object" &&
        l.slackEvent !== null &&
        (l.slackEvent as Record<string, unknown>).type === "interactive",
    );
    assert.ok(forwardedInteractive, "expected interactive slackEvent on stdout");

    // 8. slack.stop + shutdown
    server.handleLine(JSON.stringify({ id: 7, method: "slack.stop", params: {} }));
    await flushMicrotasks();
    assert.equal((responseById(7).result as Record<string, unknown>).ok, true);

    server.handleLine(JSON.stringify({ id: 8, method: "shutdown" }));
    await flushMicrotasks();
    assert.equal(exitCode, 0);

    // Verify ZERO raw tokens ever appeared in any emitted NDJSON line!
    const serializedAll = JSON.stringify(lines);
    assert.equal(serializedAll.includes(appToken), false);
    assert.equal(serializedAll.includes(botToken), false);
  });

  it("returns retryable with retryAfterMs immediately on HTTP 429 and ambiguous on post-send network/transport errors", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const lines: Array<Record<string, unknown>> = [];
    let postCall = 0;

    const fetchImpl: SlackHttpFetch = async (url) => {
      if (url.endsWith("/auth.test")) {
        return makeHttpResponse(200, {
          ok: true,
          team_id: "T01IPC429",
          user_id: "U01BOT429",
        });
      }
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t" });
      }
      if (url.endsWith("/chat.postMessage")) {
        postCall += 1;
        if (postCall === 1) {
          // 120s Retry-After: MUST return immediately without sleeping 120s!
          return makeHttpResponse(429, { ok: false, error: "ratelimited" }, { "retry-after": "120" });
        }
        if (postCall === 2) {
          // Unclassified network reset after dispatch -> MUST be ambiguous (never retryable)!
          throw new Error("ECONNRESET socket hang up");
        }
        if (postCall === 3) {
          // HTTP 502 bad gateway -> MUST be ambiguous (Slack may have accepted POST)!
          return makeHttpResponse(502, "Bad Gateway");
        }
        // Explicit Slack API JSON error service_unavailable -> safe to retry!
        return makeHttpResponse(200, { ok: false, error: "service_unavailable" });
      }
      return makeHttpResponse(404, { ok: false, error: "not_found" });
    };

    const server = createSlackIpcServer({
      write: (line, done) => {
        lines.push(JSON.parse(line) as Record<string, unknown>);
        done?.();
      },
      exit: () => {},
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
    });

    const responseById = (id: number): Record<string, unknown> => {
      const found = lines.find((l) => l.id === id);
      assert.ok(found, `expected response for id=${id}`);
      return found;
    };

    server.handleLine(
      JSON.stringify({
        id: 1,
        method: "slack.start",
        params: {
          connectionId: "default",
          appToken: "xapp-1-A123-456-rateapp",
          botToken: "xoxb-123-456-ratebot",
          initialLeaseSeq: 1,
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    socket.receiveJson({ type: "hello" });

    // 1. HTTP 429 with Retry-After: 120 returns immediately WITHOUT advancing clock by 120s!
    server.handleLine(
      JSON.stringify({
        id: 2,
        method: "slack.send",
        params: {
          leaseSeq: 1,
          replyAddress: { channelId: "C429A" },
          text: "first",
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const res429 = responseById(2).result as Record<string, unknown>;
    assert.equal(res429.outcome, "retryable");
    assert.equal(res429.code, "rate_limited");
    assert.equal(res429.retryAfterMs, 120_000);
    assert.equal(postCall, 1);

    // 2. Network error on a different channel -> ambiguous (never retried!)
    clock.advance(121_000);
    server.handleLine(
      JSON.stringify({
        id: 3,
        method: "slack.send",
        params: {
          leaseSeq: 1,
          replyAddress: { channelId: "C429B" },
          text: "network fail",
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const resNet = responseById(3).result as Record<string, unknown>;
    assert.equal(resNet.outcome, "ambiguous");
    assert.equal(resNet.code, "network_unknown");
    assert.deepEqual(resNet.deliveredTimestamps, []);

    // 3. HTTP 502 -> ambiguous!
    server.handleLine(
      JSON.stringify({
        id: 4,
        method: "slack.send",
        params: {
          leaseSeq: 1,
          replyAddress: { channelId: "C429C" },
          text: "http 502",
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const res502 = responseById(4).result as Record<string, unknown>;
    assert.equal(res502.outcome, "ambiguous");
    assert.equal(res502.code, "partial_unknown");
    assert.deepEqual(res502.deliveredTimestamps, []);

    // 4. Explicit Slack API JSON error `service_unavailable` -> retryable!
    server.handleLine(
      JSON.stringify({
        id: 5,
        method: "slack.send",
        params: {
          leaseSeq: 1,
          replyAddress: { channelId: "C429D" },
          text: "service unavailable",
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const resSvc = responseById(5).result as Record<string, unknown>;
    assert.equal(resSvc.outcome, "retryable");
    assert.equal(resSvc.code, "service_unavailable");

    server.handleLine(JSON.stringify({ id: 6, method: "shutdown" }));
    await flushMicrotasks();
  });

  it("tracks active threads via slack.start trackedThreadKeys and slack.track_thread so follow-ups route without @mention", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const lines: Array<Record<string, unknown>> = [];

    const fetchImpl: SlackHttpFetch = async (url) => {
      if (url.endsWith("/auth.test")) {
        return makeHttpResponse(200, {
          ok: true,
          team_id: "T01TRK",
          user_id: "U01BOTTRK",
        });
      }
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t" });
      }
      return makeHttpResponse(404, { ok: false, error: "not_found" });
    };

    const server = createSlackIpcServer({
      write: (line, done) => {
        lines.push(JSON.parse(line) as Record<string, unknown>);
        done?.();
      },
      exit: () => {},
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
    });

    server.handleLine(
      JSON.stringify({
        id: 1,
        method: "slack.start",
        params: {
          connectionId: "default",
          appToken: "xapp-1-A123-456-trkapp",
          botToken: "xoxb-123-456-trkbot",
          initialLeaseSeq: 1,
          trackedThreadKeys: ["C100:1700000001.000100"],
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    socket.receiveJson({ type: "hello" });

    // Follow-up in pre-tracked thread (no @mention!) -> routed!
    socket.receiveJson({
      type: "events_api",
      envelope_id: "env-trk-1",
      payload: {
        type: "event_callback",
        team_id: "T01TRK",
        event_id: "EvTrk1",
        event: {
          type: "message",
          channel: "C100",
          channel_type: "channel",
          user: "U01ALICE",
          text: "follow up without mention",
          ts: "1700000002.000200",
          thread_ts: "1700000001.000100",
        },
      },
    });
    await flushMicrotasks();

    // Untracked thread follow-up without @mention -> ignored!
    socket.receiveJson({
      type: "events_api",
      envelope_id: "env-trk-2",
      payload: {
        type: "event_callback",
        team_id: "T01TRK",
        event_id: "EvTrk2",
        event: {
          type: "message",
          channel: "C200",
          channel_type: "channel",
          user: "U01ALICE",
          text: "untracked thread message",
          ts: "1700000003.000300",
          thread_ts: "1700000003.000100",
        },
      },
    });
    await flushMicrotasks();

    const inboundsBefore = lines.filter(
      (l) =>
        typeof l.slackEvent === "object" &&
        l.slackEvent !== null &&
        (l.slackEvent as Record<string, unknown>).type === "inbound",
    );
    assert.equal(inboundsBefore.length, 1);

    // Dynamically register thread via slack.track_thread RPC
    server.handleLine(
      JSON.stringify({
        id: 2,
        method: "slack.track_thread",
        params: {
          channelId: "C200",
          threadTs: "1700000003.000100",
        },
      }),
    );
    await flushMicrotasks();
    const trackRes = lines.find((l) => l.id === 2)?.result as Record<string, unknown>;
    assert.equal(trackRes.ok, true);
    assert.equal(trackRes.tracked, true);

    // Now follow-up in C200:1700000003.000100 without @mention routes cleanly!
    socket.receiveJson({
      type: "events_api",
      envelope_id: "env-trk-3",
      payload: {
        type: "event_callback",
        team_id: "T01TRK",
        event_id: "EvTrk3",
        event: {
          type: "message",
          channel: "C200",
          channel_type: "channel",
          user: "U01ALICE",
          text: "now tracked follow up",
          ts: "1700000004.000400",
          thread_ts: "1700000003.000100",
        },
      },
    });
    await flushMicrotasks();

    const inboundsAfter = lines.filter(
      (l) =>
        typeof l.slackEvent === "object" &&
        l.slackEvent !== null &&
        (l.slackEvent as Record<string, unknown>).type === "inbound",
    );
    assert.equal(inboundsAfter.length, 2);
    // Passive tracked-thread follow-ups must set wasDirectAddress: false (R2-P2-D).
    const trackedEnvelope = (inboundsAfter[0]?.slackEvent as Record<string, unknown>)
      ?.envelope as Record<string, unknown>;
    assert.equal(trackedEnvelope.wasDirectAddress, false);

    server.handleLine(JSON.stringify({ id: 3, method: "shutdown" }));
    await flushMicrotasks();
  });

  it("treats internal_error, fatal_error, and mid-flight aborted fetch as ambiguous (R2-P2-B)", async () => {
    const clock = new FakeClock();
    const socket = new FakeWebSocket();
    const lines: Array<Record<string, unknown>> = [];
    let postCall = 0;

    let releaseInFlightFetch: ((err: unknown) => void) | null = null;
    const fetchImpl: SlackHttpFetch = async (url, init) => {
      if (url.endsWith("/auth.test")) {
        return makeHttpResponse(200, {
          ok: true,
          team_id: "T01P2B",
          user_id: "U01BOTP2B",
          team: "P2B Workspace",
        });
      }
      if (url.endsWith("/apps.connections.open")) {
        return makeHttpResponse(200, { ok: true, url: "wss://wss-primary.slack.com/link/?ticket=p2b" });
      }
      if (url.endsWith("/chat.postMessage")) {
        postCall += 1;
        if (postCall === 1) {
          return makeHttpResponse(200, { ok: false, error: "internal_error" });
        }
        if (postCall === 2) {
          return makeHttpResponse(200, { ok: false, error: "fatal_error" });
        }
        if (postCall === 3) {
          return makeHttpResponse(200, { ok: false, error: "service_unavailable" });
        }
        // Call 4: stays in-flight until aborted by sidecar stop/shutdown.
        return new Promise<SlackHttpResponse>((_resolve, reject) => {
          releaseInFlightFetch = reject;
          init.signal?.addEventListener("abort", () => {
            reject(new DOMException("aborted", "AbortError"));
          });
        });
      }
      return makeHttpResponse(404, { ok: false, error: "not_found" });
    };

    const server = createSlackIpcServer({
      write: (line, done) => {
        lines.push(JSON.parse(line) as Record<string, unknown>);
        done?.();
      },
      exit: () => {},
      fetchImpl,
      webSocketFactory: () => socket,
      clock,
    });

    server.handleLine(
      JSON.stringify({
        id: 1,
        method: "slack.start",
        params: {
          connectionId: "conn-p2b",
          appToken: "xapp-1-A123-p2b",
          botToken: "xoxb-123-p2b",
          initialLeaseSeq: 1,
        },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    socket.receiveJson({ type: "hello" });
    await flushMicrotasks();

    // 1. internal_error -> ambiguous (never retryable)
    server.handleLine(
      JSON.stringify({
        id: 2,
        method: "slack.send",
        params: { leaseSeq: 1, replyAddress: { channelId: "C01P2B" }, text: "msg 1" },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const resInternal = lines.find((l) => l.id === 2)?.result as Record<string, unknown>;
    assert.equal(resInternal.outcome, "ambiguous");
    assert.deepEqual(resInternal.deliveredTimestamps, []);

    clock.advance(2_000);

    // 2. fatal_error -> ambiguous (never retryable)
    server.handleLine(
      JSON.stringify({
        id: 3,
        method: "slack.send",
        params: { leaseSeq: 1, replyAddress: { channelId: "C01P2B" }, text: "msg 2" },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const resFatal = lines.find((l) => l.id === 3)?.result as Record<string, unknown>;
    assert.equal(resFatal.outcome, "ambiguous");
    assert.deepEqual(resFatal.deliveredTimestamps, []);

    clock.advance(2_000);

    // 3. service_unavailable -> still retryable
    server.handleLine(
      JSON.stringify({
        id: 4,
        method: "slack.send",
        params: { leaseSeq: 1, replyAddress: { channelId: "C01P2B" }, text: "msg 3" },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    const resUnavailable = lines.find((l) => l.id === 4)?.result as Record<string, unknown>;
    assert.equal(resUnavailable.outcome, "retryable");
    assert.equal(resUnavailable.code, "service_unavailable");

    clock.advance(2_000);

    // 4. Mid-flight fetch aborted by slack.stop -> ambiguous (code: aborted_in_flight), NOT retryable!
    server.handleLine(
      JSON.stringify({
        id: 5,
        method: "slack.send",
        params: { leaseSeq: 1, replyAddress: { channelId: "C01P2B" }, text: "msg 4 in-flight" },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();
    assert.notEqual(releaseInFlightFetch, null, "fetchImpl must be in-flight before slack.stop");

    server.handleLine(
      JSON.stringify({
        id: 6,
        method: "slack.stop",
        params: { reason: "lease_lost" },
      }),
    );
    await flushMicrotasks();
    await flushMicrotasks();

    const resAborted = lines.find((l) => l.id === 5)?.result as Record<string, unknown>;
    assert.equal(resAborted.outcome, "ambiguous");
    assert.equal(resAborted.code, "aborted_in_flight");
    assert.deepEqual(resAborted.deliveredTimestamps, []);

    server.handleLine(JSON.stringify({ id: 7, method: "shutdown" }));
    await flushMicrotasks();
  });
});
