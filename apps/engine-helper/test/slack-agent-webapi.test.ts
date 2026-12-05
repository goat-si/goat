import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  callSlackAddReaction,
  callSlackAgentSetStatus,
  callSlackAppendStream,
  callSlackAssistantSetStatus,
  callSlackDownloadFile,
  callSlackListChannels,
  callSlackPostMessage,
  callSlackRemoveReaction,
  callSlackRenameSession,
  callSlackSetSuggestedPrompts,
  callSlackStartStream,
  callSlackStopStream,
  callSlackUpdateMessage,
  DEFAULT_MAX_ATTACHMENT_BYTES,
  SlackApiError,
  SlackDownloadError,
  SlackRateLimitQueue,
  SlackRequestValidationError,
  slackWebApiContextWithQueue,
  type SlackWebApiContext,
} from "../src/slack/index.ts";
import {
  API,
  apiMethod,
  BOT_TOKEN,
  bytesResponse,
  jsonResponse,
  ManualClock,
  recordingFetch,
  type Responder,
} from "./slack-agent-support.ts";

function ctxWith(respond: Responder) {
  const http = recordingFetch(respond);
  const ctx: SlackWebApiContext = { fetchImpl: http.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN };
  return { ctx, http };
}

const okFetch = () => ctxWith(() => jsonResponse({ ok: true }));

describe("agents.sessions.setStatus / assistant.threads.setStatus", () => {
  test("agent status posts channel_id, thread_ts, status, title and initiator with the bot token", async () => {
    const { ctx, http } = okFetch();
    await callSlackAgentSetStatus(ctx, {
      channelId: "C01CHAN",
      threadTs: "1700000000.000100",
      status: "processing",
      title: "Fix the build",
      initiatorUserId: "U02USER",
      iconEmoji: ":robot_face:",
    });
    const [request] = http.calls("agents.sessions.setStatus");
    assert.ok(request);
    assert.equal(request.method, "POST");
    assert.equal(request.headers["Authorization"], "Bearer " + BOT_TOKEN);
    assert.deepEqual(request.body, {
      channel_id: "C01CHAN",
      thread_ts: "1700000000.000100",
      status: "processing",
      title: "Fix the build",
      initiator_user_id: "U02USER",
      icon_emoji: ":robot_face:",
    });
  });

  test("agent status omits thread_ts for a channel-level session and refuses unknown statuses", async () => {
    const { ctx, http } = okFetch();
    await callSlackAgentSetStatus(ctx, { channelId: "C01CHAN", status: "closed" });
    assert.deepEqual(http.requests[0]?.body, { channel_id: "C01CHAN", status: "closed" });
    await assert.rejects(
      callSlackAgentSetStatus(ctx, { channelId: "C01CHAN", status: "thinking" as never }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackAgentSetStatus(ctx, { channelId: "C01CHAN", status: "active", title: "x".repeat(201) }),
      SlackRequestValidationError,
    );
    assert.equal(http.requests.length, 1, "refused requests never reach Slack");
  });

  test("assistant status needs a thread so a new Agent DM thread never pops up", async () => {
    const { ctx, http } = okFetch();
    await assert.rejects(
      callSlackAssistantSetStatus(ctx, { channelId: "D01DM", threadTs: "", status: "is thinking…" }),
      SlackRequestValidationError,
    );
    assert.equal(http.requests.length, 0);
    await callSlackAssistantSetStatus(ctx, {
      channelId: "D01DM",
      threadTs: "1700000000.000100",
      status: "is thinking…",
      loadingMessages: ["Reading the repo", "Running tests"],
    });
    assert.deepEqual(http.calls("assistant.threads.setStatus")[0]?.body, {
      channel_id: "D01DM",
      thread_ts: "1700000000.000100",
      status: "is thinking…",
      loading_messages: ["Reading the repo", "Running tests"],
    });
  });

  test("loading messages must be 1-10 non-empty strings", async () => {
    const { ctx, http } = okFetch();
    const base = { channelId: "D01DM", threadTs: "1700000000.000100", status: "working" };
    await assert.rejects(callSlackAssistantSetStatus(ctx, { ...base, loadingMessages: [] }), SlackRequestValidationError);
    await assert.rejects(
      callSlackAssistantSetStatus(ctx, { ...base, loadingMessages: Array.from({ length: 11 }, (_, i) => "m" + i) }),
      SlackRequestValidationError,
    );
    await assert.rejects(callSlackAssistantSetStatus(ctx, { ...base, loadingMessages: [" "] }), SlackRequestValidationError);
    await callSlackAssistantSetStatus(ctx, { ...base, loadingMessages: Array.from({ length: 10 }, (_, i) => "m" + i) });
    assert.equal(http.requests.length, 1);
  });
});

describe("assistant.threads.setSuggestedPrompts", () => {
  test("omits thread_ts for the Agent Messages tab and sends it for a legacy Assistant thread", async () => {
    const { ctx, http } = okFetch();
    const prompts = [{ title: "Review", message: "Review my open PR" }];
    await callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts, title: "Try" });
    await callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts, threadTs: "1700000000.000100" });
    const [tab, legacy] = http.calls("assistant.threads.setSuggestedPrompts");
    assert.deepEqual(tab?.body, { channel_id: "D01DM", prompts, title: "Try" });
    assert.equal("thread_ts" in (tab?.body ?? {}), false);
    assert.equal(legacy?.body?.["thread_ts"], "1700000000.000100");
  });

  test("takes 1-4 prompts, each with a title and a message", async () => {
    const { ctx, http } = okFetch();
    const p = { title: "t", message: "m" };
    await assert.rejects(callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts: [] }), SlackRequestValidationError);
    await assert.rejects(
      callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts: [p, p, p, p, p] }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts: [{ title: "t", message: "" }] }),
      SlackRequestValidationError,
    );
    await callSlackSetSuggestedPrompts(ctx, { channelId: "D01DM", prompts: [p, p, p, p] });
    assert.equal(http.requests.length, 1);
  });
});

describe("agents.sessions.rename with assistant.threads.setTitle fallback", () => {
  for (const code of ["unknown_method", "method_not_supported", "not_allowed", "missing_scope", "feature_not_enabled"]) {
    test("falls back to setTitle when Slack answers " + code, async () => {
      const { ctx, http } = ctxWith((request) =>
        apiMethod(request) === "agents.sessions.rename"
          ? jsonResponse({ ok: false, error: code })
          : jsonResponse({ ok: true }),
      );
      const result = await callSlackRenameSession(ctx, {
        channelId: "D01DM",
        threadTs: "1700000000.000100",
        title: "Build fix",
      });
      assert.deepEqual(result, { via: "assistant.threads.setTitle" });
      assert.deepEqual(http.calls("assistant.threads.setTitle")[0]?.body, {
        channel_id: "D01DM",
        thread_ts: "1700000000.000100",
        title: "Build fix",
      });
    });
  }

  test("uses agents.sessions.rename when it works, and does not fall back on other errors", async () => {
    const ok = okFetch();
    assert.deepEqual(await callSlackRenameSession(ok.ctx, { channelId: "C01CHAN", title: "T" }), {
      via: "agents.sessions.rename",
    });
    const denied = ctxWith(() => jsonResponse({ ok: false, error: "channel_not_found" }));
    await assert.rejects(
      callSlackRenameSession(denied.ctx, { channelId: "C01CHAN", threadTs: "1700000000.000100", title: "T" }),
      (error: unknown) => error instanceof SlackApiError && error.slackError === "channel_not_found",
    );
    assert.equal(denied.http.calls("assistant.threads.setTitle").length, 0);
  });

  test("without a thread there is nothing setTitle could name, so the native error stands", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: false, error: "unknown_method" }));
    await assert.rejects(callSlackRenameSession(ctx, { channelId: "C01CHAN", title: "T" }), SlackApiError);
    assert.equal(http.calls("assistant.threads.setTitle").length, 0);
  });
});

describe("native streaming (chat.startStream / appendStream / stopStream)", () => {
  test("a DM stream drops recipient ids; a channel stream sends both", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: true, channel: "D01DM", ts: "1700000001.000200" }));
    const handle = await callSlackStartStream(ctx, {
      channel: "D01DM",
      threadTs: "1700000000.000100",
      recipientTeamId: "T01TEAM",
      recipientUserId: "U02USER",
      markdownText: "Starting…",
    });
    assert.deepEqual(handle, { channel: "D01DM", ts: "1700000001.000200" });
    assert.deepEqual(http.requests[0]?.body, {
      channel: "D01DM",
      thread_ts: "1700000000.000100",
      markdown_text: "Starting…",
    });

    await callSlackStartStream(ctx, {
      channel: "C01CHAN",
      threadTs: "1700000000.000100",
      recipientTeamId: "T01TEAM",
      recipientUserId: "U02USER",
      chunks: [{ type: "markdown_text", text: "hi" }],
      taskDisplayMode: "plan",
    });
    assert.deepEqual(http.requests[1]?.body, {
      channel: "C01CHAN",
      thread_ts: "1700000000.000100",
      recipient_team_id: "T01TEAM",
      recipient_user_id: "U02USER",
      chunks: [{ type: "markdown_text", text: "hi" }],
      task_display_mode: "plan",
    });
  });

  test("a channel stream without both recipients, or with text and chunks together, never reaches Slack", async () => {
    const { ctx, http } = okFetch();
    await assert.rejects(
      callSlackStartStream(ctx, { channel: "C01CHAN", threadTs: "1700000000.000100", recipientTeamId: "T01TEAM" }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackStartStream(ctx, {
        channel: "D01DM",
        threadTs: "1700000000.000100",
        markdownText: "a",
        chunks: [{ type: "markdown_text", text: "b" }],
      }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackAppendStream(ctx, { channel: "D01DM", ts: "1700000001.000200" }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackAppendStream(ctx, { channel: "D01DM", ts: "1700000001.000200", markdownText: "a", chunks: [{ type: "x" }] }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackStartStream(ctx, { channel: "D01DM", threadTs: "1700000000.000100", chunks: [{ text: "no type" }] }),
      SlackRequestValidationError,
    );
    assert.equal(http.requests.length, 0);
  });

  test("append and stop send the stream ts, content, blocks, metadata and session_status", async () => {
    const { ctx, http } = okFetch();
    await callSlackAppendStream(ctx, { channel: "D01DM", ts: "1700000001.000200", markdownText: " more" });
    await callSlackStopStream(ctx, {
      channel: "D01DM",
      ts: "1700000001.000200",
      markdownText: "Done.",
      blocks: [{ type: "context", elements: [] }],
      metadata: { event_type: "goat_run", event_payload: { run: "r1" } },
      sessionStatus: "active",
    });
    assert.deepEqual(http.calls("chat.appendStream")[0]?.body, {
      channel: "D01DM",
      ts: "1700000001.000200",
      markdown_text: " more",
    });
    assert.deepEqual(http.calls("chat.stopStream")[0]?.body, {
      channel: "D01DM",
      ts: "1700000001.000200",
      markdown_text: "Done.",
      blocks: [{ type: "context", elements: [] }],
      metadata: { event_type: "goat_run", event_payload: { run: "r1" } },
      session_status: "active",
    });
    await assert.rejects(
      callSlackStopStream(ctx, { channel: "D01DM", ts: "1700000001.000200", sessionStatus: "done" as never }),
      SlackRequestValidationError,
    );
  });

  test("a start answer without a ts is an error, not a silent empty handle", async () => {
    const { ctx } = ctxWith(() => jsonResponse({ ok: true }));
    await assert.rejects(
      callSlackStartStream(ctx, { channel: "D01DM", threadTs: "1700000000.000100" }),
      (error: unknown) => error instanceof SlackApiError && error.slackError === "invalid_response",
    );
  });
});

describe("chat.postMessage markdown block with classic mrkdwn fallback", () => {
  const markdown = "**Done** — see [PR](https://github.com/o/r/pull/1) & <notes>";

  test("sends one markdown block with a plain mrkdwn text fallback and customize fields", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: true, ts: "1700000002.000300" }));
    const result = await callSlackPostMessage(ctx, {
      channel: "C01CHAN",
      threadTs: "1700000000.000100",
      text: markdown,
      useMarkdownBlock: true,
      username: "GOAT",
      iconUrl: "https://example.com/goat.png",
    });
    assert.deepEqual(result, { channel: "C01CHAN", ts: "1700000002.000300", format: "markdown_block" });
    const body = http.requests[0]?.body ?? {};
    assert.deepEqual(body["blocks"], [{ type: "markdown", text: markdown }]);
    assert.equal(body["text"], "*Done* — see <https://github.com/o/r/pull/1|PR> &amp; &lt;notes&gt;");
    assert.equal(body["username"], "GOAT");
    assert.equal(body["icon_url"], "https://example.com/goat.png");
    assert.equal(body["thread_ts"], "1700000000.000100");
  });

  for (const code of ["invalid_blocks", "invalid_blocks_format", "not_allowed", "msg_too_long"]) {
    test("falls back to classic mrkdwn text when Slack answers " + code, async () => {
      let attempt = 0;
      const { ctx, http } = ctxWith(() => {
        attempt += 1;
        return attempt === 1
          ? jsonResponse({ ok: false, error: code })
          : jsonResponse({ ok: true, ts: "1700000002.000400" });
      });
      const result = await callSlackPostMessage(ctx, { channel: "C01CHAN", text: markdown, useMarkdownBlock: true });
      assert.deepEqual(result, {
        channel: "C01CHAN",
        ts: "1700000002.000400",
        format: "mrkdwn",
        markdownFallback: code,
      });
      const classic = http.requests[1]?.body ?? {};
      assert.equal("blocks" in classic, false);
      assert.equal(classic["text"], "*Done* — see <https://github.com/o/r/pull/1|PR> &amp; &lt;notes&gt;");
    });
  }

  test("over 12,000 markdown characters goes straight to classic text", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: true, ts: "1700000002.000500" }));
    const result = await callSlackPostMessage(ctx, {
      channel: "C01CHAN",
      text: "a".repeat(12_001),
      useMarkdownBlock: true,
    });
    assert.equal(result.format, "mrkdwn");
    assert.equal(result.markdownFallback, "markdown_too_long");
    assert.equal(http.requests.length, 1);
    assert.equal("blocks" in (http.requests[0]?.body ?? {}), false);
  });

  test("other errors are not hidden by the fallback, and classicFallback:false rethrows", async () => {
    const denied = ctxWith(() => jsonResponse({ ok: false, error: "channel_not_found" }));
    await assert.rejects(
      callSlackPostMessage(denied.ctx, { channel: "C01CHAN", text: "x", useMarkdownBlock: true }),
      (error: unknown) => error instanceof SlackApiError && error.slackError === "channel_not_found",
    );
    assert.equal(denied.http.requests.length, 1);
    const rejected = ctxWith(() => jsonResponse({ ok: false, error: "invalid_blocks" }));
    await assert.rejects(
      callSlackPostMessage(rejected.ctx, { channel: "C01CHAN", text: "x", useMarkdownBlock: true, classicFallback: false }),
      (error: unknown) => error instanceof SlackApiError && error.slackError === "invalid_blocks",
    );
    assert.equal(rejected.http.requests.length, 1);
  });

  test("without useMarkdownBlock caller blocks (markdown included) are sent as given", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: true, ts: "1700000002.000600" }));
    const blocks = [{ type: "markdown", text: "**x**" }];
    const result = await callSlackPostMessage(ctx, { channel: "C01CHAN", text: "x", blocks });
    assert.equal(result.format, "mrkdwn");
    assert.equal(result.markdownFallback, undefined);
    assert.deepEqual(http.requests[0]?.body?.["blocks"], blocks);
  });

  test("refuses bad customize values before calling Slack", async () => {
    const { ctx, http } = okFetch();
    await assert.rejects(
      callSlackPostMessage(ctx, { channel: "C01CHAN", text: "x", iconUrl: "http://insecure.example/x.png" }),
      SlackRequestValidationError,
    );
    await assert.rejects(
      callSlackPostMessage(ctx, { channel: "C01CHAN", text: "x", iconEmoji: "robot" }),
      SlackRequestValidationError,
    );
    assert.equal(http.requests.length, 0);
  });
});

describe("chat.update and reactions", () => {
  test("chat.update replaces text and blocks", async () => {
    const { ctx, http } = ctxWith(() => jsonResponse({ ok: true, channel: "C01CHAN", ts: "1700000002.000300" }));
    const result = await callSlackUpdateMessage(ctx, {
      channel: "C01CHAN",
      ts: "1700000002.000300",
      text: "Approved by <@U02USER>",
      blocks: [{ type: "section", text: { type: "mrkdwn", text: "Approved" } }],
    });
    assert.deepEqual(result, { channel: "C01CHAN", ts: "1700000002.000300" });
    assert.deepEqual(http.calls("chat.update")[0]?.body, {
      channel: "C01CHAN",
      ts: "1700000002.000300",
      text: "Approved by <@U02USER>",
      blocks: [{ type: "section", text: { type: "mrkdwn", text: "Approved" } }],
    });
  });

  test("reactions are idempotent: already_reacted / no_reaction count as done", async () => {
    const added = okFetch();
    assert.deepEqual(
      await callSlackAddReaction(added.ctx, { channel: "C01CHAN", timestamp: "1700000000.000100", name: ":eyes:" }),
      { changed: true },
    );
    assert.deepEqual(added.http.requests[0]?.body, { channel: "C01CHAN", timestamp: "1700000000.000100", name: "eyes" });
    const again = ctxWith(() => jsonResponse({ ok: false, error: "already_reacted" }));
    assert.deepEqual(
      await callSlackAddReaction(again.ctx, { channel: "C01CHAN", timestamp: "1700000000.000100", name: "eyes" }),
      { changed: false },
    );
    const gone = ctxWith(() => jsonResponse({ ok: false, error: "no_reaction" }));
    assert.deepEqual(
      await callSlackRemoveReaction(gone.ctx, { channel: "C01CHAN", timestamp: "1700000000.000100", name: "eyes" }),
      { changed: false },
    );
    const denied = ctxWith(() => jsonResponse({ ok: false, error: "missing_scope" }));
    await assert.rejects(
      callSlackRemoveReaction(denied.ctx, { channel: "C01CHAN", timestamp: "1700000000.000100", name: "eyes" }),
      SlackApiError,
    );
  });
});

describe("conversations.list", () => {
  test("pages with types, exclude_archived and limit=200, mapping channels", async () => {
    const { ctx, http } = ctxWith((request) => {
      const cursor = new URL(request.url).searchParams.get("cursor");
      return cursor === null
        ? jsonResponse({
            ok: true,
            channels: [
              { id: "C01AAA", name: "general", is_private: false, is_member: true },
              { id: "not-an-id", name: "bad" },
            ],
            response_metadata: { next_cursor: "page2" },
          })
        : jsonResponse({
            ok: true,
            channels: [{ id: "G01BBB", name: "secret", is_private: true, is_member: false }],
            response_metadata: { next_cursor: "" },
          });
    });
    const result = await callSlackListChannels(ctx);
    assert.deepEqual(result, {
      channels: [
        { id: "C01AAA", name: "general", isPrivate: false, isMember: true },
        { id: "G01BBB", name: "secret", isPrivate: true, isMember: false },
      ],
      truncated: false,
    });
    const first = new URL(http.requests[0]?.url ?? "");
    assert.equal(http.requests[0]?.method, "GET");
    assert.equal(http.requests[0]?.body, undefined);
    assert.equal(first.searchParams.get("types"), "public_channel,private_channel");
    assert.equal(first.searchParams.get("exclude_archived"), "true");
    assert.equal(first.searchParams.get("limit"), "200");
    assert.equal(new URL(http.requests[1]?.url ?? "").searchParams.get("cursor"), "page2");
    assert.equal(http.requests[0]?.headers["Authorization"], "Bearer " + BOT_TOKEN);
  });

  test("stops after 5 pages (1,000 channels) even when Slack keeps paging", async () => {
    let page = 0;
    const { ctx, http } = ctxWith(() => {
      page += 1;
      return jsonResponse({
        ok: true,
        channels: Array.from({ length: 200 }, (_, i) => ({ id: "C" + String(page).padStart(2, "0") + String(i).padStart(4, "0"), name: "c" })),
        response_metadata: { next_cursor: "cursor-" + page },
      });
    });
    const result = await callSlackListChannels(ctx);
    assert.equal(http.requests.length, 5);
    assert.equal(result.channels.length, 1000);
    assert.equal(result.truncated, true);
  });

  test("a repeated cursor ends the loop instead of spinning", async () => {
    const { ctx, http } = ctxWith(() =>
      jsonResponse({ ok: true, channels: [{ id: "C01AAA", name: "a" }], response_metadata: { next_cursor: "same" } }),
    );
    const result = await callSlackListChannels(ctx);
    assert.equal(http.requests.length, 2);
    assert.deepEqual(result.channels.map((c) => c.id), ["C01AAA"]);
    assert.equal(result.truncated, true);
  });
});

describe("Retry-After / 429 through SlackRateLimitQueue", () => {
  test("a 429 waits Retry-After and retries; the token never shows up in errors", async () => {
    let attempt = 0;
    const http = recordingFetch(() => {
      attempt += 1;
      return attempt === 1
        ? jsonResponse({ ok: false, error: "ratelimited" }, 429, { "Retry-After": "2" })
        : jsonResponse({ ok: true });
    });
    const sleeps: number[] = [];
    const clock = new ManualClock();
    const queue = new SlackRateLimitQueue({
      clock,
      sleep: async (ms) => {
        sleeps.push(ms);
        clock.currentMs += ms;
      },
    });
    const ctx = slackWebApiContextWithQueue({ fetchImpl: http.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN }, queue);
    await callSlackAgentSetStatus(ctx, { channelId: "C01CHAN", status: "processing" });
    assert.equal(http.requests.length, 2);
    assert.ok(sleeps.includes(2000), "waited the Retry-After: " + JSON.stringify(sleeps));

    const failing = recordingFetch(() => {
      throw new Error("socket hang up Authorization: Bearer " + BOT_TOKEN);
    });
    await assert.rejects(
      callSlackAgentSetStatus(
        { fetchImpl: failing.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN },
        { channelId: "C01CHAN", status: "processing" },
      ),
      (error: unknown) => error instanceof SlackApiError && !error.message.includes(BOT_TOKEN),
    );
  });
});

describe("callSlackDownloadFile (SSRF-hardened)", () => {
  const fileUrl = "https://files.slack.com/files-pri/T01-F01/download/notes.txt";
  const bytes = new TextEncoder().encode("hello file");

  test("downloads from files.slack.com with the token, manual redirects and the content type", async () => {
    const { ctx, http } = ctxWith(() => bytesResponse(bytes, { headers: { "content-type": "text/plain; charset=utf-8" } }));
    const file = await callSlackDownloadFile(ctx, { url: fileUrl });
    assert.equal(new TextDecoder().decode(file.bytes), "hello file");
    assert.equal(file.contentType, "text/plain");
    assert.equal(file.sizeBytes, bytes.byteLength);
    assert.equal(http.requests[0]?.redirect, "manual");
    assert.equal(http.requests[0]?.headers["Authorization"], "Bearer " + BOT_TOKEN);
  });

  test("refuses non-Slack, plain-http, credentialed and odd-port URLs before any request", async () => {
    const { ctx, http } = okFetch();
    for (const url of [
      "https://evil.example.com/file",
      "http://files.slack.com/file",
      "https://user:pw@files.slack.com/file",
      "https://files.slack.com:8443/file",
      "https://files.slack.com.evil.example/file",
      "file:///etc/passwd",
    ]) {
      await assert.rejects(
        callSlackDownloadFile(ctx, { url }),
        (error: unknown) => error instanceof SlackDownloadError && error.reason === "disallowed_url",
        url,
      );
    }
    assert.equal(http.requests.length, 0);
  });

  test("a redirect to a non-Slack host is refused and never fetched", async () => {
    const { ctx, http } = ctxWith((request) =>
      request.url === fileUrl
        ? bytesResponse(new Uint8Array(), { status: 302, headers: { location: "https://attacker.example/steal" } })
        : bytesResponse(bytes),
    );
    await assert.rejects(
      callSlackDownloadFile(ctx, { url: fileUrl }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "disallowed_redirect",
    );
    assert.equal(http.requests.length, 1);
    for (const location of ["http://files.slack.com/x", "https://169.254.169.254/latest"]) {
      const probe = ctxWith(() => bytesResponse(new Uint8Array(), { status: 301, headers: { location } }));
      await assert.rejects(callSlackDownloadFile(probe.ctx, { url: fileUrl }), SlackDownloadError);
      assert.equal(probe.http.requests.length, 1);
    }
  });

  test("a cross-origin Slack redirect is followed without the bearer token", async () => {
    const cdn = "https://slack-files2.slack-files.com/abc/notes.txt";
    const { ctx, http } = ctxWith((request) =>
      request.url === fileUrl
        ? bytesResponse(new Uint8Array(), { status: 302, headers: { location: cdn } })
        : bytesResponse(bytes),
    );
    const file = await callSlackDownloadFile(ctx, { url: fileUrl });
    assert.equal(file.sizeBytes, bytes.byteLength);
    assert.equal(http.requests[1]?.url, cdn);
    assert.equal(http.requests[1]?.headers["Authorization"], undefined, "no token across origins");
    assert.equal(http.requests[1]?.redirect, "manual");
  });

  test("a same-origin relative redirect keeps the token; more than 3 redirects stop", async () => {
    const same = ctxWith((request) =>
      request.url === fileUrl
        ? bytesResponse(new Uint8Array(), { status: 307, headers: { location: "/files-pri/T01-F01/notes.txt" } })
        : bytesResponse(bytes),
    );
    await callSlackDownloadFile(same.ctx, { url: fileUrl });
    assert.equal(same.http.requests[1]?.url, "https://files.slack.com/files-pri/T01-F01/notes.txt");
    assert.equal(same.http.requests[1]?.headers["Authorization"], "Bearer " + BOT_TOKEN);

    let hop = 0;
    const loop = ctxWith(() => {
      hop += 1;
      return bytesResponse(new Uint8Array(), { status: 302, headers: { location: "/hop/" + hop } });
    });
    await assert.rejects(
      callSlackDownloadFile(loop.ctx, { url: fileUrl }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "too_many_redirects",
    );
    assert.equal(loop.http.requests.length, 4);
  });

  test("enforces the byte cap from Content-Length and while streaming, and never above 25 MiB", async () => {
    const declared = ctxWith(() =>
      bytesResponse(bytes, { headers: { "content-length": String(DEFAULT_MAX_ATTACHMENT_BYTES + 1) } }),
    );
    await assert.rejects(
      callSlackDownloadFile(declared.ctx, { url: fileUrl, maxBytes: DEFAULT_MAX_ATTACHMENT_BYTES * 4 }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "size_exceeded",
    );
    const streamed = ctxWith(() => bytesResponse(new Uint8Array(64)));
    await assert.rejects(
      callSlackDownloadFile(streamed.ctx, { url: fileUrl, maxBytes: 40 }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "size_exceeded",
    );
    const buffered = ctxWith(() => bytesResponse(new Uint8Array(64), { stream: false }));
    await assert.rejects(
      callSlackDownloadFile(buffered.ctx, { url: fileUrl, maxBytes: 40 }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "size_exceeded",
    );
  });

  test("a 429 on a file hop waits Retry-After in the queue and retries that hop", async () => {
    let attempt = 0;
    const http = recordingFetch(() => {
      attempt += 1;
      return attempt === 1
        ? bytesResponse(new Uint8Array(), { status: 429, headers: { "retry-after": "1" } })
        : bytesResponse(bytes);
    });
    const clock = new ManualClock();
    const sleeps: number[] = [];
    const queue = new SlackRateLimitQueue({
      clock,
      sleep: async (ms) => {
        sleeps.push(ms);
        clock.currentMs += ms;
      },
    });
    const ctx = slackWebApiContextWithQueue({ fetchImpl: http.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN }, queue);
    const file = await callSlackDownloadFile(ctx, { url: fileUrl });
    assert.equal(file.sizeBytes, bytes.byteLength);
    assert.equal(http.requests.length, 2);
    assert.ok(sleeps.includes(1000), JSON.stringify(sleeps));
  });

  test("a refused attempt (lost lease) stops before a hop is sent", async () => {
    const http = recordingFetch(() => bytesResponse(bytes));
    const queue = new SlackRateLimitQueue({ clock: new ManualClock() });
    const ctx = slackWebApiContextWithQueue(
      { fetchImpl: http.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN },
      queue,
      () => {
        throw new Error("lease lost");
      },
    );
    await assert.rejects(callSlackDownloadFile(ctx, { url: fileUrl }), /lease lost/);
    assert.equal(http.requests.length, 0);
  });

  test("Slack's HTML login page (token without files:read) is refused", async () => {
    const { ctx } = ctxWith(() =>
      bytesResponse(new TextEncoder().encode("<html>sign in</html>"), { headers: { "content-type": "text/html" } }),
    );
    await assert.rejects(
      callSlackDownloadFile(ctx, { url: fileUrl }),
      (error: unknown) => error instanceof SlackDownloadError && error.reason === "login_page",
    );
  });
});
