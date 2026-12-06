import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, test } from "node:test";

import {
  classifySlackPostFailure,
  createSlackIpc,
  DEFAULT_SLACK_CHUNK_CHARS,
  routeSlackEvent,
  SLACK_WS_CLOSED,
  SLACK_WS_OPEN,
  SlackApiError,
  SlackHttp429Error,
  type SlackHttpFetch,
  type SlackHttpResponse,
  type SlackWebSocketCloseEvent,
  type SlackWebSocketLike,
  type SlackWebSocketMessageEvent,
} from "../src/slack/index.ts";

const APP_TOKEN = ["xapp", "1", "A01TEST", "9999999999999", "abcdef1234567890"].join("-");
const BOT_TOKEN = ["xoxb", "111111111111", "222222222222", "SecretBotTokenValue123"].join("-");

class FakeWebSocket implements SlackWebSocketLike {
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
  addEventListener(type: string, listener: (event: never) => void): void {
    if (type === "message") this.messageListeners.add(listener as (e: SlackWebSocketMessageEvent) => void);
    if (type === "close") this.closeListeners.add(listener as (e: SlackWebSocketCloseEvent) => void);
  }
}

function json(body: unknown, status = 200): SlackHttpResponse {
  return {
    status,
    ok: status >= 200 && status < 300,
    headers: { get: () => null },
    text: async () => JSON.stringify(body),
    json: async () => body,
  };
}

async function settle(rounds = 20): Promise<void> {
  for (let i = 0; i < rounds; i += 1) await new Promise((resolve) => setImmediate(resolve));
}

function harness(post: SlackHttpFetch) {
  const frames: Array<Record<string, unknown>> = [];
  const sockets: FakeWebSocket[] = [];
  const fetchImpl: SlackHttpFetch = async (url, init) => {
    if (url.endsWith("/apps.connections.open")) {
      return json({ ok: true, url: "wss://wss-primary.slack.com/link/?ticket=t1" });
    }
    if (url.endsWith("/auth.test")) {
      return json({ ok: true, team_id: "T01TEAM", user_id: "U01BOT", team: "Acme", bot_id: "B01" });
    }
    return post(url, init);
  };
  const ipc = createSlackIpc({
    write: (frame) => frames.push(frame),
    fetchImpl,
    webSocketFactory: () => {
      const ws = new FakeWebSocket();
      sockets.push(ws);
      return ws;
    },
    handoffTimeoutMs: 1_000,
  });
  let nextId = 1;
  const call = async (method: string, params: Record<string, unknown>) => {
    const id = nextId++;
    assert.equal(ipc.handleLine(JSON.stringify({ id, method, params })), true);
    for (let i = 0; i < 400; i += 1) {
      const reply = frames.find((f) => f["id"] === id);
      if (reply !== undefined) return reply;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    throw new Error(`no reply to ${method}`);
  };
  const start = () =>
    call("slack/start", {
      connectionId: "slack-main",
      appToken: APP_TOKEN,
      botToken: BOT_TOKEN,
      botUserId: "U01BOT",
      teamId: "T01TEAM",
      leaseSeq: 3,
    });
  return { ipc, frames, sockets, call, start };
}

const MENTION = {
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

describe("Slack IPC handoff (ack only after the host commits)", () => {
  test("an inbound mention reaches the host and Slack gets the ACK only after ok: true", async () => {
    const h = harness(async () => json({ ok: true, ts: "1.1" }));
    const started = await h.start();
    assert.ok(!("error" in started), JSON.stringify(started));
    const ws = h.sockets[0];
    assert.ok(ws);
    ws.emit({ type: "hello" });
    ws.emit(MENTION);
    await settle();

    const inbound = h.frames
      .map((f) => f["event"] as Record<string, unknown> | undefined)
      .find((e) => e?.["type"] === "slack_inbound");
    assert.ok(inbound, "host receives slack_inbound");
    const envelope = inbound["envelope"] as Record<string, unknown>;
    assert.equal(envelope["text"], "status check");
    assert.equal(ws.sent.length, 0, "no ACK before the host answers");

    await h.call("slack/inbound_result", { handoffId: inbound["handoffId"], ok: true });
    await settle();
    assert.deepEqual(ws.sent, [JSON.stringify({ envelope_id: "env-1" })]);
    await h.ipc.close();
  });

  test("a refused handoff leaves the envelope un-ACKed so Slack redelivers it", async () => {
    const h = harness(async () => json({ ok: true, ts: "1.1" }));
    await h.start();
    const ws = h.sockets[0];
    assert.ok(ws);
    ws.emit({ type: "hello" });
    ws.emit(MENTION);
    await settle();
    const inbound = h.frames
      .map((f) => f["event"] as Record<string, unknown> | undefined)
      .find((e) => e?.["type"] === "slack_inbound");
    assert.ok(inbound);
    await h.call("slack/inbound_result", { handoffId: inbound["handoffId"], ok: false, reason: "log write failed" });
    await settle();
    assert.equal(ws.sent.length, 0);
    await h.ipc.close();
  });
});

describe("Slack IPC post outcomes", () => {
  test("a dropped connection after the request left is ambiguous, never retryable", async () => {
    const h = harness(async () => {
      throw new Error("socket hang up");
    });
    await h.start();
    const reply = await h.call("slack/post", {
      connectionId: "slack-main",
      leaseSeq: 3,
      replyAddress: { channelId: "C01CHAN", threadTs: "1700000200.000100" },
      text: "Deployed",
    });
    assert.equal((reply["result"] as Record<string, unknown>)["outcome"], "ambiguous");
    await h.ipc.close();
  });

  test("a delivered post reports Slack's ts; a Slack rejection is permanent", async () => {
    let calls = 0;
    const h = harness(async () => {
      calls += 1;
      return calls === 1 ? json({ ok: true, ts: "1700000300.000001" }) : json({ ok: false, error: "channel_not_found" });
    });
    await h.start();
    const post = (text: string) =>
      h.call("slack/post", { connectionId: "slack-main", leaseSeq: 3, replyAddress: { channelId: "C01CHAN" }, text });
    assert.deepEqual((await post("one"))["result"], { outcome: "delivered", ts: "1700000300.000001" });
    const rejected = (await post("two"))["result"] as Record<string, unknown>;
    assert.equal(rejected["outcome"], "permanent");
    assert.equal(rejected["code"], "channel_not_found");
    await h.ipc.close();
  });

  test("classification: 429 and pre-send failures retry, timeouts after send are ambiguous", () => {
    assert.equal(classifySlackPostFailure(new SlackHttp429Error({ retryAfterHeader: "3" }), true).outcome, "retryable");
    assert.equal(classifySlackPostFailure(new Error("lease lost"), false).outcome, "retryable");
    assert.equal(classifySlackPostFailure(new SlackApiError("chat.postMessage", "network_error", "timeout"), true).outcome, "ambiguous");
    assert.equal(classifySlackPostFailure(new SlackApiError("chat.postMessage", "http_503", "busy", 503), true).outcome, "ambiguous");
    assert.equal(classifySlackPostFailure(new SlackApiError("chat.postMessage", "not_in_channel", "no"), true).outcome, "permanent");
  });

  test("auth_test answers identity and no frame ever carries a token", async () => {
    const h = harness(async () => {
      throw new Error(`boom with ${BOT_TOKEN}`);
    });
    const auth = await h.call("slack/auth_test", { appToken: APP_TOKEN, botToken: BOT_TOKEN });
    assert.deepEqual(auth["result"], { teamId: "T01TEAM", botUserId: "U01BOT", teamName: "Acme", botId: "B01" });
    await h.start();
    await h.call("slack/post", { connectionId: "slack-main", leaseSeq: 3, replyAddress: { channelId: "C01CHAN" }, text: "x" });
    const wire = JSON.stringify(h.frames);
    assert.equal(wire.includes(BOT_TOKEN), false);
    assert.equal(wire.includes(APP_TOKEN), false);
    await h.ipc.close();
  });
});

describe("Slack routing limits", () => {
  test("replies chunk at 3,500 characters, the host's limit", () => {
    assert.equal(DEFAULT_SLACK_CHUNK_CHARS, 3_500);
  });

  test("a message carrying app_id (an app's post, our own echo included) is never routed", () => {
    const decision = routeSlackEvent(
      {
        type: "event_callback",
        team_id: "T01TEAM",
        event_id: "Ev01ECHO",
        event: {
          type: "app_mention",
          channel: "C01CHAN",
          user: "U02USER",
          app_id: "A01OURS",
          text: "<@U01BOT> echo",
          ts: "1700000200.000200",
        },
      },
      { botUserId: "U01BOT", teamId: "T01TEAM" },
    );
    assert.deepEqual(decision, { kind: "ignore", reason: "bot_message" });
  });
});

describe("engine-helper entry routes slack/* to the Slack IPC", () => {
  test("node src/main.ts answers a slack/status request", async () => {
    const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
    const child = spawn(process.execPath, [entry], { stdio: ["pipe", "pipe", "pipe"] });
    let out = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      out += chunk;
    });
    child.stdin.write(`${JSON.stringify({ id: 7, method: "slack/status", params: { connectionId: "slack-x" } })}\n`);
    try {
      for (let i = 0; i < 500 && !out.includes("\n"); i += 1) {
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
      const reply = JSON.parse(out.split("\n")[0] ?? "{}") as Record<string, unknown>;
      assert.equal(reply["id"], 7);
      assert.equal((reply["error"] as Record<string, unknown>)["code"], "unavailable");
    } finally {
      child.stdin.end();
      child.kill();
    }
  });
});

describe("P2-6: Slack auth_test propagates AbortSignal to apps.connections.open", () => {
  test("auth_test aborts a hanging apps.connections.open when its 10s timeout fires", async () => {
    let nowMs = 1_700_000_000_000;
    let nextTimerId = 1;
    const timers = new Map<number, { dueAt: number; cb: () => void }>();
    const clock = {
      now: () => nowMs,
      setTimeout: (cb: () => void, delayMs: number) => {
        const id = nextTimerId++;
        timers.set(id, { dueAt: nowMs + delayMs, cb });
        return id;
      },
      clearTimeout: (handle: unknown) => {
        if (typeof handle === "number") timers.delete(handle);
      },
    };
    let openSignal: AbortSignal | undefined;
    const frames: Array<Record<string, unknown>> = [];
    const ipc = createSlackIpc({
      write: (frame) => frames.push(frame),
      clock,
      fetchImpl: async (url, init) => {
        if (url.endsWith("/auth.test")) {
          return json({ ok: true, team_id: "T01TEAM", user_id: "U01BOT", team: "Acme", bot_id: "B01" });
        }
        if (url.endsWith("/apps.connections.open")) {
          openSignal = init.signal;
          return new Promise<SlackHttpResponse>((_, reject) => {
            init.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
          });
        }
        throw new Error(`unexpected url ${url}`);
      },
    });

    assert.equal(
      ipc.handleLine(JSON.stringify({ id: 1, method: "slack/auth_test", params: { appToken: APP_TOKEN, botToken: BOT_TOKEN } })),
      true,
    );
    await settle();
    assert.ok(openSignal !== undefined, "apps.connections.open must receive an AbortSignal");
    assert.equal(openSignal.aborted, false);

    // Advance virtual clock past AUTH_TEST_TIMEOUT_MS (10_000ms)
    nowMs += 10_000;
    for (const [id, entry] of [...timers.entries()]) {
      if (entry.dueAt <= nowMs) {
        timers.delete(id);
        entry.cb();
      }
    }
    await settle();

    assert.equal(openSignal.aborted, true, "apps.connections.open signal must abort on auth_test timeout");
    const reply = frames.find((f) => f["id"] === 1);
    assert.ok(reply !== undefined && "error" in reply, `expected timeout error reply, got ${JSON.stringify(frames)}`);
    await ipc.close();
  });
});

