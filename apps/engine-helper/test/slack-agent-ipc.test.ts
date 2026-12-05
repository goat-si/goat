import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, existsSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";

import { SLACK_STREAM_MAX_LIFETIME_MS } from "../src/slack/index.ts";
import {
  apiMethod,
  assertNoTokens,
  BOT_TOKEN,
  bytesResponse,
  ipcHarness,
  jsonResponse,
  ManualClock,
  settle,
  type Responder,
} from "./slack-agent-support.ts";

const ok = () => jsonResponse({ ok: true });

async function started(respond: Responder = ok, clock?: ManualClock, startExtra: Record<string, unknown> = {}) {
  const h = ipcHarness(respond, clock !== undefined ? { clock } : {});
  const reply = await h.start(startExtra);
  assert.ok(!("error" in reply), JSON.stringify(reply));
  const ws = h.sockets[0];
  assert.ok(ws);
  ws.emit({ type: "hello" });
  await settle();
  return { h, ws };
}

function errorOf(frame: Record<string, unknown>): Record<string, unknown> {
  const error = frame["error"];
  assert.ok(error !== undefined, "expected an error: " + JSON.stringify(frame));
  return error as Record<string, unknown>;
}

function resultOf(frame: Record<string, unknown>): Record<string, unknown> {
  assert.ok(!("error" in frame), "unexpected error: " + JSON.stringify(frame));
  return frame["result"] as Record<string, unknown>;
}

const conn = { connectionId: "slack-main", leaseSeq: 3 };

describe("slack/* agent methods over JSONL IPC", () => {
  test("set_status agent and assistant modes hit the right Slack method under the lease", async () => {
    const { h } = await started();
    const agent = resultOf(
      await h.call("slack/set_status", {
        ...conn,
        mode: "agent",
        channelId: "C01CHAN",
        threadTs: "1700000000.000100",
        status: "processing",
      }),
    );
    assert.deepEqual(agent, { via: "agents.sessions.setStatus" });
    const assistant = resultOf(
      await h.call("slack/set_status", {
        ...conn,
        mode: "assistant",
        channelId: "D01DM",
        threadTs: "1700000000.000100",
        status: "is working…",
        loadingMessages: ["Reading", "Testing"],
      }),
    );
    assert.deepEqual(assistant, { via: "assistant.threads.setStatus" });
    assert.deepEqual(h.http.calls("assistant.threads.setStatus")[0]?.body?.["loading_messages"], ["Reading", "Testing"]);
    assertNoTokens(h.frames);
  });

  test("assistant status without a thread is a bad request and never reaches Slack", async () => {
    const { h } = await started();
    const before = h.http.requests.length;
    const error = errorOf(
      await h.call("slack/set_status", { ...conn, mode: "assistant", channelId: "D01DM", status: "x" }),
    );
    assert.equal(error["code"], "bad_request");
    assert.equal(h.http.requests.length, before);
  });

  test("set_status falls back to an eyes reaction when the native method is unavailable", async () => {
    const { h } = await started((request) =>
      apiMethod(request) === "agents.sessions.setStatus"
        ? jsonResponse({ ok: false, error: "unknown_method" })
        : ok(),
    );
    const result = resultOf(
      await h.call("slack/set_status", {
        ...conn,
        mode: "agent",
        channelId: "C01CHAN",
        threadTs: "1700000000.000100",
        status: "processing",
        fallbackReaction: { timestamp: "1700000000.000200" },
      }),
    );
    assert.deepEqual(result, { via: "reactions.add", changed: true, nativeError: "unknown_method" });
    assert.deepEqual(h.http.calls("reactions.add")[0]?.body, {
      channel: "C01CHAN",
      timestamp: "1700000000.000200",
      name: "eyes",
    });
  });

  test("a stale leaseSeq is refused before any Slack call", async () => {
    const { h } = await started();
    const before = h.http.requests.length;
    for (const [method, params] of [
      ["slack/set_status", { mode: "agent", channelId: "C01CHAN", status: "active" }],
      ["slack/react", { channelId: "C01CHAN", timestamp: "1700000000.000100", name: "eyes", action: "add" }],
      ["slack/update_message", { channelId: "C01CHAN", ts: "1700000000.000100", text: "x" }],
      ["slack/stream_append", { channelId: "D01DM", ts: "1700000000.000100", markdownText: "x" }],
    ] as const) {
      const error = errorOf(await h.call(method, { ...params, connectionId: "slack-main", leaseSeq: 2 }));
      assert.equal(error["code"], "refused", method);
    }
    assert.equal(h.http.requests.length, before);
    const missing = errorOf(await h.call("slack/react", { connectionId: "nope", leaseSeq: 3, channelId: "C01CHAN", timestamp: "1700000000.000100", name: "eyes", action: "add" }));
    assert.equal(missing["code"], "unavailable");
  });

  test("set_suggested_prompts, rename_session, react and update_message", async () => {
    const { h } = await started((request) =>
      apiMethod(request) === "agents.sessions.rename" ? jsonResponse({ ok: false, error: "not_allowed" }) : ok(),
    );
    assert.deepEqual(
      resultOf(
        await h.call("slack/set_suggested_prompts", {
          ...conn,
          channelId: "D01DM",
          prompts: [{ title: "Status", message: "What is running?" }],
        }),
      ),
      { ok: true },
    );
    assert.equal("thread_ts" in (h.http.calls("assistant.threads.setSuggestedPrompts")[0]?.body ?? {}), false);
    assert.deepEqual(
      resultOf(
        await h.call("slack/rename_session", {
          ...conn,
          channelId: "D01DM",
          threadTs: "1700000000.000100",
          title: "Fix CI",
        }),
      ),
      { via: "assistant.threads.setTitle" },
    );
    assert.deepEqual(
      resultOf(
        await h.call("slack/react", {
          ...conn,
          channelId: "C01CHAN",
          timestamp: "1700000000.000100",
          name: "white_check_mark",
          action: "remove",
        }),
      ),
      { changed: true },
    );
    const badAction = errorOf(
      await h.call("slack/react", { ...conn, channelId: "C01CHAN", timestamp: "1700000000.000100", name: "eyes", action: "toggle" }),
    );
    assert.equal(badAction["code"], "bad_request");
    assert.deepEqual(
      resultOf(
        await h.call("slack/update_message", {
          ...conn,
          channelId: "C01CHAN",
          ts: "1700000000.000300",
          text: "Approved",
          blocks: [{ type: "section", text: { type: "mrkdwn", text: "Approved" } }],
        }),
      ),
      { channelId: "C01CHAN", ts: "1700000000.000300" },
    );
  });

  test("Slack rejections come back as slack_error with the Slack code", async () => {
    const { h } = await started(() => jsonResponse({ ok: false, error: "channel_not_found" }));
    const error = errorOf(
      await h.call("slack/update_message", { ...conn, channelId: "C01CHAN", ts: "1700000000.000300", text: "x" }),
    );
    assert.equal(error["code"], "slack_error");
    assert.equal(error["slackError"], "channel_not_found");
  });

  test("streams: start, append, stop; Slack's 10-minute limit refuses a late append locally", async () => {
    const clock = new ManualClock();
    const { h } = await started((request) =>
      apiMethod(request) === "chat.startStream"
        ? jsonResponse({ ok: true, channel: "D01DM", ts: "1700000001.000200" })
        : ok(),
      clock,
    );
    const start = resultOf(
      await h.call("slack/stream_start", {
        ...conn,
        channelId: "D01DM",
        threadTs: "1700000000.000100",
        markdownText: "Working",
      }),
    );
    assert.deepEqual(start, {
      channelId: "D01DM",
      ts: "1700000001.000200",
      expiresAtMs: clock.currentMs + SLACK_STREAM_MAX_LIFETIME_MS,
    });
    resultOf(await h.call("slack/stream_append", { ...conn, channelId: "D01DM", ts: "1700000001.000200", markdownText: "…" }));
    const mixed = errorOf(
      await h.call("slack/stream_append", {
        ...conn,
        channelId: "D01DM",
        ts: "1700000001.000200",
        chunks: [{ type: "markdown_text", text: "x" }],
      }),
    );
    assert.equal(mixed["code"], "bad_request");

    clock.currentMs += SLACK_STREAM_MAX_LIFETIME_MS;
    const appendsBefore = h.http.calls("chat.appendStream").length;
    const late = errorOf(
      await h.call("slack/stream_append", { ...conn, channelId: "D01DM", ts: "1700000001.000200", markdownText: "late" }),
    );
    assert.equal(late["code"], "slack_error");
    assert.equal(late["slackError"], "stream_expired");
    assert.equal(h.http.calls("chat.appendStream").length, appendsBefore, "no HTTP for an expired stream");

    const stop = resultOf(
      await h.call("slack/stream_stop", {
        ...conn,
        channelId: "D01DM",
        ts: "1700000001.000200",
        markdownText: "Done",
        sessionStatus: "active",
      }),
    );
    assert.deepEqual(stop, { ok: true, expired: true });
    assert.equal(h.http.calls("chat.stopStream")[0]?.body?.["session_status"], "active");
  });

  test("streams: only an accepted append fixes the mode; a failed stop keeps the stream's checks", async () => {
    let appendCalls = 0;
    let stopCalls = 0;
    const { h } = await started((request) => {
      const method = apiMethod(request);
      if (method === "chat.startStream") return jsonResponse({ ok: true, channel: "D01DM", ts: "1700000001.000500" });
      if (method === "chat.appendStream") {
        appendCalls += 1;
        return appendCalls === 1 ? jsonResponse({ ok: false, error: "invalid_chunks" }) : ok();
      }
      if (method === "chat.stopStream") {
        stopCalls += 1;
        return stopCalls === 1 ? jsonResponse({ ok: false, error: "internal_error" }) : ok();
      }
      return ok();
    });
    const stream = { ...conn, channelId: "D01DM", ts: "1700000001.000500" };
    resultOf(await h.call("slack/stream_start", { ...conn, channelId: "D01DM", threadTs: "1700000000.000100" }));
    const rejected = errorOf(await h.call("slack/stream_append", { ...stream, chunks: [{ type: "markdown_text", text: "x" }] }));
    assert.equal(rejected["slackError"], "invalid_chunks");
    resultOf(await h.call("slack/stream_append", { ...stream, markdownText: "accepted" }));
    const mixed = errorOf(await h.call("slack/stream_append", { ...stream, chunks: [{ type: "markdown_text", text: "x" }] }));
    assert.equal(mixed["code"], "bad_request", "the accepted markdown mode is now fixed");

    assert.equal(errorOf(await h.call("slack/stream_stop", stream))["code"], "slack_error");
    const stillChecked = errorOf(await h.call("slack/stream_append", { ...stream, chunks: [{ type: "markdown_text", text: "x" }] }));
    assert.equal(stillChecked["code"], "bad_request", "a failed stop keeps the stream's local checks");
    assert.deepEqual(resultOf(await h.call("slack/stream_stop", stream)), { ok: true, expired: false });
    resultOf(await h.call("slack/stream_append", { ...stream, chunks: [{ type: "markdown_text", text: "x" }] }));
    assert.equal(appendCalls, 3, "after a successful stop the stream is no longer tracked locally");
  });

  test("a channel stream without recipient ids is a bad request", async () => {
    const { h } = await started();
    const error = errorOf(
      await h.call("slack/stream_start", { ...conn, channelId: "C01CHAN", threadTs: "1700000000.000100" }),
    );
    assert.equal(error["code"], "bad_request");
    assert.equal(h.http.calls("chat.startStream").length, 0);
  });

  test("list_channels works one-shot with a settings-page bot token, and through a connection", async () => {
    const h = ipcHarness(() =>
      jsonResponse({ ok: true, channels: [{ id: "C01AAA", name: "general", is_member: true }] }),
    );
    const oneShot = resultOf(await h.call("slack/list_channels", { botToken: BOT_TOKEN }));
    assert.deepEqual(oneShot, {
      channels: [{ id: "C01AAA", name: "general", isPrivate: false, isMember: true }],
      truncated: false,
    });
    assert.equal(h.http.calls("conversations.list")[0]?.headers["Authorization"], "Bearer " + BOT_TOKEN);
    await h.start();
    const viaConnection = resultOf(await h.call("slack/list_channels", conn));
    assert.equal((viaConnection["channels"] as unknown[]).length, 1);
    const neither = errorOf(await h.call("slack/list_channels", {}));
    assert.equal(neither["code"], "bad_request");
    assertNoTokens(h.frames);
  });

  test("post with useMarkdownBlock sends a markdown block; an invalid_blocks answer falls back to chunks", async () => {
    let attempt = 0;
    const { h } = await started((request) => {
      if (apiMethod(request) !== "chat.postMessage") return ok();
      attempt += 1;
      return attempt === 1
        ? jsonResponse({ ok: false, error: "invalid_blocks" })
        : jsonResponse({ ok: true, ts: "1700000300.000002" });
    });
    const result = resultOf(
      await h.call("slack/post", {
        ...conn,
        replyAddress: { channelId: "C01CHAN", threadTs: "1700000000.000100" },
        text: "**bold** answer",
        useMarkdownBlock: true,
        username: "GOAT",
      }),
    );
    assert.deepEqual(result, {
      outcome: "delivered",
      ts: "1700000300.000002",
      format: "mrkdwn",
      markdownFallback: "invalid_blocks",
    });
    const [first, second] = h.http.calls("chat.postMessage");
    assert.deepEqual(first?.body?.["blocks"], [{ type: "markdown", text: "**bold** answer" }]);
    assert.equal(second?.body?.["text"], "*bold* answer");
    assert.equal(second?.body?.["username"], "GOAT");
    assert.equal("blocks" in (second?.body ?? {}), false);
  });

  test("post with a markdown block that Slack accepts reports markdown_block", async () => {
    const { h } = await started((request) =>
      apiMethod(request) === "chat.postMessage" ? jsonResponse({ ok: true, ts: "1700000300.000009" }) : ok(),
    );
    const result = resultOf(
      await h.call("slack/post", {
        ...conn,
        replyAddress: { channelId: "C01CHAN" },
        text: "# Title",
        useMarkdownBlock: true,
      }),
    );
    assert.deepEqual(result, { outcome: "delivered", ts: "1700000300.000009", format: "markdown_block" });
    assert.equal(h.http.calls("chat.postMessage").length, 1);
  });

  test("download_file writes the capped file to the host's absolute path", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-slack-dl-"));
    try {
      const { h } = await started((request) =>
        request.url.startsWith("https://files.slack.com/")
          ? bytesResponse(new TextEncoder().encode("abc"), { headers: { "content-type": "text/plain" } })
          : ok(),
      );
      const dest = join(dir, "notes.txt");
      const result = resultOf(
        await h.call("slack/download_file", {
          ...conn,
          url: "https://files.slack.com/files-pri/T01-F01/download/notes.txt",
          destPath: dest,
        }),
      );
      assert.deepEqual(result, { path: dest, sizeBytes: 3, contentType: "text/plain" });
      assert.equal(readFileSync(dest, "utf8"), "abc");
      assert.deepEqual(readdirSync(dir), ["notes.txt"], "no partial file left");

      const refused = errorOf(
        await h.call("slack/download_file", { ...conn, url: "https://evil.example/x", destPath: join(dir, "x") }),
      );
      assert.equal(refused["code"], "slack_error");
      assert.equal(refused["slackError"], "disallowed_url");
      assert.equal(existsSync(join(dir, "x")), false);
      const relative = errorOf(
        await h.call("slack/download_file", { ...conn, url: "https://files.slack.com/f", destPath: "rel/x" }),
      );
      assert.equal(relative["code"], "bad_request");
      assertNoTokens(h.frames);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("download_file: a lease lost during a redirect hop never sends the token again", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-slack-dl-"));
    try {
      const clock = new ManualClock();
      const fileUrl = "https://files.slack.com/files-pri/T01-F01/download/notes.txt";
      const { h } = await started(
        (request) => {
          if (!request.url.startsWith("https://files.slack.com/")) return ok();
          clock.currentMs += 120_000;
          return bytesResponse(new Uint8Array(), { status: 302, headers: { location: "/files-pri/T01-F01/notes.txt" } });
        },
        clock,
        { leaseExpiresAtMs: clock.currentMs + 60_000 },
      );
      const error = errorOf(
        await h.call("slack/download_file", { ...conn, url: fileUrl, destPath: join(dir, "notes.txt") }),
      );
      assert.ok(["refused", "unavailable"].includes(String(error["code"])), JSON.stringify(error));
      const fileHops = h.http.requests.filter((r) => r.url.startsWith("https://files.slack.com/"));
      assert.equal(fileHops.length, 1, "the redirect target was never requested");
      assert.deepEqual(readdirSync(dir), []);
      assertNoTokens(h.frames);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("download_file: a lease lost while the body streamed publishes no file", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-slack-dl-"));
    try {
      const clock = new ManualClock();
      const { h } = await started(
        (request) => {
          if (!request.url.startsWith("https://files.slack.com/")) return ok();
          clock.currentMs += 120_000;
          return bytesResponse(new TextEncoder().encode("late"), { headers: { "content-type": "text/plain" } });
        },
        clock,
        { leaseExpiresAtMs: clock.currentMs + 60_000 },
      );
      const error = errorOf(
        await h.call("slack/download_file", {
          ...conn,
          url: "https://files.slack.com/files-pri/T01-F01/download/notes.txt",
          destPath: join(dir, "notes.txt"),
        }),
      );
      assert.equal(error["code"], "refused");
      assert.deepEqual(readdirSync(dir), [], "neither the file nor a partial is left");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("post without useMarkdownBlock forwards caller blocks unchanged, markdown blocks included", async () => {
    const { h } = await started((request) =>
      apiMethod(request) === "chat.postMessage" ? jsonResponse({ ok: true, ts: "1700000300.000010" }) : ok(),
    );
    const blocks = [{ type: "markdown", text: "**hi**" }, { type: "divider" }];
    resultOf(await h.call("slack/post", { ...conn, replyAddress: { channelId: "C01CHAN" }, text: "hi", blocks }));
    assert.deepEqual(h.http.calls("chat.postMessage")[0]?.body?.["blocks"], blocks);
  });

  test("manifest returns JSON, YAML and the deep link", async () => {
    const h = ipcHarness(ok);
    const result = resultOf(await h.call("slack/manifest", { appName: "GOAT", profile: "minimal" }));
    assert.equal((result["manifest"] as Record<string, unknown>)["features"] !== undefined, true);
    assert.match(String(result["yaml"]), /socket_mode_enabled: true/);
    assert.match(String(result["deepLink"]), /^https:\/\/api\.slack\.com\/apps\?new_app=1&manifest_json=/);
    assert.equal(errorOf(await h.call("slack/manifest", {}))["code"], "bad_request");
  });

  test("the eight existing methods still answer as before", async () => {
    const h = ipcHarness(ok);
    assert.deepEqual(resultOf(await h.call("slack/stop", { connectionId: "x" })), { stopped: false });
    assert.equal(errorOf(await h.call("slack/status", { connectionId: "x" }))["code"], "unavailable");
    assert.deepEqual(resultOf(await h.call("slack/inbound_result", { handoffId: "h", ok: true })), { settled: false });
    assert.equal(errorOf(await h.call("slack/nope", {}))["code"], "bad_request");
  });
});

const TEAM = "T01TEAM";

function eventsEnvelope(envelopeId: string, eventId: string, event: Record<string, unknown>) {
  return {
    type: "events_api",
    envelope_id: envelopeId,
    payload: { type: "event_callback", team_id: TEAM, event_id: eventId, event },
  };
}

function blockActions(overrides: Record<string, unknown> = {}) {
  return {
    type: "block_actions",
    team: { id: TEAM },
    user: { id: "U02USER", team_id: TEAM },
    channel: { id: "C01CHAN" },
    message: { ts: "1700000000.000300", thread_ts: "1700000000.000100" },
    actions: [
      { action_id: "goat.approval.approve", value: "appr_123", block_id: "b1", action_ts: "1700000005.000001" },
    ],
    trigger_id: "1234.5678.abcd",
    response_url: "https://hooks.slack.com/actions/T01/123/secret",
    ...overrides,
  };
}

describe("Socket Mode agent events and interactivity", () => {
  const startedWithEvents = () => started(ok, undefined, { agentEvents: true });

  test("without the agentEvents switch these envelopes are ACKed and dropped exactly as before", async () => {
    const { h, ws } = await started();
    ws.emit(eventsEnvelope("env-stop", "Ev01OFFSTOP", { type: "agent_session_stopped", channel: "C01CHAN" }));
    ws.emit(eventsEnvelope("env-tab", "Ev01OFFTAB", { type: "app_home_opened", user: "U02USER", channel: "D01DM", tab: "messages" }));
    ws.emit({ type: "interactive", envelope_id: "env-click", payload: blockActions() });
    await settle();
    assert.deepEqual(ws.acks().sort(), ["env-click", "env-stop", "env-tab"]);
    const types = h.sidecarEvents().map((e) => e["type"]);
    for (const type of ["agent_session_stopped", "surface_opened", "interaction"]) {
      assert.equal(types.includes(type), false, type);
    }
  });

  test("agent_session_stopped is ACKed at once, emitted with streamingMessageTs, deduped by event_id", async () => {
    const { h, ws } = await startedWithEvents();
    const event = {
      type: "agent_session_stopped",
      channel: "C01CHAN",
      thread_ts: "1700000000.000100",
      user: "U02USER",
      streaming_message_ts: ["1700000001.000200", "bogus"],
      event_ts: "1700000009.000000",
    };
    ws.emit(eventsEnvelope("env-stop-1", "Ev01STOP", event));
    await settle();
    assert.deepEqual(ws.acks(), ["env-stop-1"]);
    // A Slack retry: new envelope, same event_id. ACKed again, emitted once.
    ws.emit(eventsEnvelope("env-stop-2", "Ev01STOP", event));
    await settle();
    assert.deepEqual(ws.acks(), ["env-stop-1", "env-stop-2"]);
    const stops = h.sidecarEvents().filter((e) => e["type"] === "agent_session_stopped");
    assert.deepEqual(stops, [
      {
        type: "agent_session_stopped",
        connectionId: "slack-main",
        leaseSeq: 3,
        teamId: TEAM,
        channelId: "C01CHAN",
        threadTs: "1700000000.000100",
        userId: "U02USER",
        eventId: "Ev01STOP",
        streamingMessageTs: ["1700000001.000200"],
      },
    ]);
  });

  test("app_home_opened on the Messages tab and assistant_thread_started become surface_opened", async () => {
    const { h, ws } = await startedWithEvents();
    ws.emit(eventsEnvelope("env-home", "Ev01HOME", { type: "app_home_opened", user: "U02USER", channel: "D01DM", tab: "home" }));
    ws.emit(eventsEnvelope("env-msgs", "Ev01MSGS", { type: "app_home_opened", user: "U02USER", channel: "D01DM", tab: "messages" }));
    ws.emit(
      eventsEnvelope("env-asst", "Ev01ASST", {
        type: "assistant_thread_started",
        assistant_thread: {
          user_id: "U02USER",
          channel_id: "D01DM",
          thread_ts: "1700000000.000100",
          context: { channel_id: "C01CHAN", team_id: TEAM },
        },
      }),
    );
    await settle();
    assert.deepEqual(ws.acks().sort(), ["env-asst", "env-home", "env-msgs"]);
    const surfaces = h.sidecarEvents().filter((e) => e["type"] === "surface_opened");
    assert.deepEqual(surfaces, [
      {
        type: "surface_opened",
        connectionId: "slack-main",
        leaseSeq: 3,
        surface: "agent_messages_tab",
        teamId: TEAM,
        channelId: "D01DM",
        userId: "U02USER",
        eventId: "Ev01MSGS",
      },
      {
        type: "surface_opened",
        connectionId: "slack-main",
        leaseSeq: 3,
        surface: "assistant_thread",
        teamId: TEAM,
        channelId: "D01DM",
        threadTs: "1700000000.000100",
        userId: "U02USER",
        eventId: "Ev01ASST",
        contextChannelId: "C01CHAN",
      },
    ]);
    assert.equal(h.frames.some((f) => (f["event"] as Record<string, unknown> | undefined)?.["type"] === "slack_inbound"), false);
  });

  test("block_actions is ACKed immediately, validated, deduped by envelope_id and emitted without response_url", async () => {
    const { h, ws } = await startedWithEvents();
    ws.emit({ type: "interactive", envelope_id: "env-click-1", payload: blockActions() });
    assert.deepEqual(ws.acks(), ["env-click-1"], "ACK is synchronous with the frame");
    ws.emit({ type: "interactive", envelope_id: "env-click-1", payload: blockActions() });
    await settle();
    assert.deepEqual(ws.acks(), ["env-click-1", "env-click-1"]);
    const clicks = h.sidecarEvents().filter((e) => e["type"] === "interaction");
    assert.deepEqual(clicks, [
      {
        type: "interaction",
        connectionId: "slack-main",
        leaseSeq: 3,
        envelopeId: "env-click-1",
        kind: "block_actions",
        teamId: TEAM,
        userId: "U02USER",
        channelId: "C01CHAN",
        messageTs: "1700000000.000300",
        threadTs: "1700000000.000100",
        actionId: "goat.approval.approve",
        value: "appr_123",
        blockId: "b1",
        actionTs: "1700000005.000001",
        triggerId: "1234.5678.abcd",
      },
    ]);
    assert.equal(JSON.stringify(h.frames).includes("hooks.slack.com"), false);
  });

  test("malformed, foreign-team, external-user and non-block_actions payloads are ACKed but not emitted", async () => {
    const { h, ws } = await startedWithEvents();
    const bad: Array<Record<string, unknown>> = [
      blockActions({ team: { id: "T09OTHER" } }),
      blockActions({ user: { id: "U02USER", team_id: "T09OTHER" } }),
      blockActions({ actions: [] }),
      blockActions({ actions: [{ action_id: "a" }] }),
      blockActions({ message: { ts: "not-a-ts" } }),
      blockActions({ message: { ts: "1700000000.000300", thread_ts: "bad" } }),
      blockActions({ trigger_id: undefined }),
      blockActions({ channel: undefined }),
      { type: "view_submission", team: { id: TEAM } },
    ];
    bad.forEach((payload, index) => ws.emit({ type: "interactive", envelope_id: "env-bad-" + index, payload }));
    await settle();
    assert.equal(ws.acks().length, bad.length);
    assert.equal(h.sidecarEvents().filter((e) => e["type"] === "interaction").length, 0);
    // A click on a top-level (unthreaded) message is valid without thread_ts.
    ws.emit({ type: "interactive", envelope_id: "env-top", payload: blockActions({ message: { ts: "1700000000.000300" } }) });
    await settle();
    const [click] = h.sidecarEvents().filter((e) => e["type"] === "interaction");
    assert.equal(click?.["threadTs"], undefined);
    assert.equal(click?.["messageTs"], "1700000000.000300");
  });

  test("malformed agent events are ACKed and dropped; slash commands are still ACKed", async () => {
    const { h, ws } = await startedWithEvents();
    ws.emit(eventsEnvelope("env-a", "Ev01BAD1", { type: "agent_session_stopped", channel: "bad id" }));
    ws.emit(eventsEnvelope("env-b", "Ev01BAD2", { type: "assistant_thread_started", assistant_thread: { user_id: "U02USER" } }));
    ws.emit({ type: "slash_commands", envelope_id: "env-slash", payload: { command: "/goat" } });
    await settle();
    assert.deepEqual(ws.acks().sort(), ["env-a", "env-b", "env-slash"]);
    assert.equal(
      h.sidecarEvents().filter((e) => e["type"] === "agent_session_stopped" || e["type"] === "surface_opened").length,
      0,
    );
  });
});
