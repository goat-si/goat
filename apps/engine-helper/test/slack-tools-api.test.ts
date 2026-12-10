import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";

import { SLACK_TOOL_METHODS, dispatchSlackTool } from "../src/slack/toolsApi.ts";
import type { SlackWebApiContext } from "../src/slack/webApi.ts";
import { API, apiMethod, BOT_TOKEN, jsonResponse, recordingFetch, type Responder } from "./slack-agent-support.ts";

const USER_TOKEN = ["xoxp", "333333333333", "444444444444", "UserTokenValue"].join("-");

function run(method: string, params: Record<string, unknown>, respond: Responder) {
  const http = recordingFetch(respond);
  const ctx: SlackWebApiContext = { fetchImpl: http.fetchImpl, apiBaseUrl: API, botToken: BOT_TOKEN };
  const result = dispatchSlackTool(method, params, (_p, body) => body(ctx));
  return { result, http };
}

const query = (url: string) => Object.fromEntries(new URL(url).searchParams.entries());

describe("slack tool methods", () => {
  test("the host's tool methods are all routed here", () => {
    assert.deepEqual([...SLACK_TOOL_METHODS].sort(), [
      "slack/channel_history",
      "slack/delete_message",
      "slack/members",
      "slack/search",
      "slack/thread_read",
      "slack/tool_post",
      "slack/upload",
      "slack/user_lookup",
    ]);
  });

  test("tool_post posts in the thread with the bound bot's name and icon", async () => {
    const { result, http } = run(
      "slack/tool_post",
      { channelId: "C0123456789", threadTs: "1700000000.000100", text: "On it", username: "Ops", iconUrl: "https://example.com/i.png" },
      () => jsonResponse({ ok: true, ts: "1700000001.000200" }),
    );
    assert.deepEqual(await result, { channelId: "C0123456789", ts: "1700000001.000200" });
    const [request] = http.calls("chat.postMessage");
    assert.deepEqual(request?.body, {
      channel: "C0123456789",
      text: "On it",
      thread_ts: "1700000000.000100",
      username: "Ops",
      icon_url: "https://example.com/i.png",
    });
  });

  test("delete_message deletes, and a message already gone counts as not deleted", async () => {
    const ok = run("slack/delete_message", { channelId: "C0123456789", ts: "1.2" }, () => jsonResponse({ ok: true }));
    assert.deepEqual(await ok.result, { deleted: true });
    assert.deepEqual(ok.http.calls("chat.delete")[0]?.body, { channel: "C0123456789", ts: "1.2" });
    const gone = run("slack/delete_message", { channelId: "C0123456789", ts: "1.2" }, () =>
      jsonResponse({ ok: false, error: "message_not_found" }),
    );
    assert.deepEqual(await gone.result, { deleted: false });
  });

  test("thread_read reads replies oldest first with file names but no file URLs", async () => {
    const { result, http } = run("slack/thread_read", { channelId: "C0123456789", threadTs: "1.1", limit: 20 }, () =>
      jsonResponse({
        ok: true,
        messages: [
          { ts: "1.1", user: "U1", text: "root", files: [{ name: "a.png", url_private: "https://files.slack.com/x" }] },
          { ts: "1.2", bot_id: "B1", text: "reply" },
        ],
      }),
    );
    const answer = await result;
    assert.deepEqual(answer["messages"], [
      { ts: "1.1", userId: "U1", text: "root", files: ["a.png"] },
      { ts: "1.2", botId: "B1", text: "reply" },
    ]);
    const [request] = http.requests;
    assert.equal(request && apiMethod(request), "conversations.replies");
    assert.deepEqual(request && query(request.url), { channel: "C0123456789", limit: "20", ts: "1.1" });
    assert.ok(!JSON.stringify(answer).includes("files.slack.com"));
  });

  test("channel_history turns Slack's newest-first page into oldest first", async () => {
    const { result } = run("slack/channel_history", { channelId: "C0123456789" }, () =>
      jsonResponse({ ok: true, has_more: true, messages: [{ ts: "2", text: "new" }, { ts: "1", text: "old" }] }),
    );
    const answer = await result;
    assert.deepEqual((answer["messages"] as { ts: string }[]).map((m) => m.ts), ["1", "2"]);
    assert.equal(answer["hasMore"], true);
  });

  test("search sends only the user token and refuses anything else", async () => {
    const { result, http } = run("slack/search", { userToken: USER_TOKEN, query: "release", count: 5 }, () =>
      jsonResponse({
        ok: true,
        messages: { total: 1, matches: [{ ts: "1.1", user: "U1", text: "freeze", channel: { id: "C1", name: "eng" }, permalink: "https://x.slack.com/p" }] },
      }),
    );
    const answer = await result;
    assert.equal(answer["total"], 1);
    assert.deepEqual((answer["matches"] as unknown[])[0], {
      ts: "1.1",
      userId: "U1",
      text: "freeze",
      channelId: "C1",
      channelName: "eng",
      permalink: "https://x.slack.com/p",
    });
    assert.equal(http.requests[0]?.headers["Authorization"], "Bearer " + USER_TOKEN);
    const refused = run("slack/search", { userToken: BOT_TOKEN, query: "q" }, () => jsonResponse({ ok: true }));
    await assert.rejects(refused.result, /user token/);
    assert.equal(refused.http.requests.length, 0);
  });

  test("user_lookup matches names across users.list and takes exactly one key", async () => {
    const { result } = run("slack/user_lookup", { query: "ali" }, () =>
      jsonResponse({
        ok: true,
        members: [
          { id: "U1", name: "alice", profile: { display_name: "Al" } },
          { id: "U2", name: "bob", real_name: "Alicia B" },
          { id: "U3", name: "carol" },
          { id: "U4", name: "alien", deleted: true },
        ],
      }),
    );
    const users = (await result)["users"] as { id: string; mention: string }[];
    assert.deepEqual(users.map((u) => [u.id, u.mention]), [["U1", "<@U1>"], ["U2", "<@U2>"]]);
    const both = run("slack/user_lookup", { query: "a", email: "a@b.c" }, () => jsonResponse({ ok: true }));
    await assert.rejects(both.result, /exactly one/);
  });

  test("upload sends the bytes to Slack's upload URL and completes into the thread", async () => {
    const dir = await mkdtemp(join(tmpdir(), "slack-upload-test-"));
    try {
      const path = join(dir, "report.txt");
      await writeFile(path, "hello");
      const { result, http } = run(
        "slack/upload",
        { channelId: "C0123456789", threadTs: "1.1", path, comment: "here" },
        (request) => {
          if (request.url.startsWith("https://files.slack.com/")) return jsonResponse({}, 200);
          if (apiMethod(request) === "files.getUploadURLExternal") {
            return jsonResponse({ ok: true, upload_url: "https://files.slack.com/upload/v1/abc", file_id: "F1" });
          }
          return jsonResponse({ ok: true });
        },
      );
      assert.deepEqual(await result, { fileId: "F1", bytes: 5 });
      const [ticket, bytes, complete] = http.requests;
      assert.equal(ticket?.method, "POST");
      assert.equal(ticket?.headers["Content-Type"], "application/x-www-form-urlencoded");
      assert.deepEqual(ticket?.body, { filename: "report.txt", length: "5" });
      assert.equal(ticket && new URL(ticket.url).search, "");
      assert.equal(bytes?.url, "https://files.slack.com/upload/v1/abc");
      assert.deepEqual(complete?.body, {
        files: [{ id: "F1", title: "report.txt" }],
        channel_id: "C0123456789",
        thread_ts: "1.1",
        initial_comment: "here",
      });
      const elsewhere = run("slack/upload", { channelId: "C0123456789", path }, () =>
        jsonResponse({ ok: true, upload_url: "https://evil.example.com/u", file_id: "F2" }),
      );
      await assert.rejects(elsewhere.result, /upload URL/);
      assert.equal(elsewhere.http.requests.length, 1);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});
