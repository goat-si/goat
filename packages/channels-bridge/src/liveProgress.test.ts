import { beforeEach, describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import { createBridgeTestContext, signSlackRequest, type BridgeTestContext } from "./testing/harness.ts";
import type { NormalizedInboundEvent } from "./types.ts";

const ORIGIN = "https://channels.trygoat.ai";
const DISCORD = "https://discord.com/api/v10";
const GUILD = "1000000000000000001";
const CHANNEL = "1000000000000000002";
const MESSAGE = "1000000000000000003";
const BOT = "1000000000000000009";
const INTERACTION_TOKEN = "interaction-fixture-0123456789";

interface Upstream {
  readonly method: string;
  readonly url: string;
  readonly authorization: string | null;
  readonly body: string | null;
}

let ctx: BridgeTestContext;
let token: string;
let upstream: Upstream[];

/** Records every platform call and answers it. Key and entitlement lookups stay with the harness. */
function answer(reply: (call: Upstream) => Response): void {
  ctx.setFetchMock(async (input, init) => {
    const url = String(input);
    if (url.startsWith("https://auth.")) return new Response("", { status: 418 });
    const call: Upstream = {
      method: init?.method ?? "GET",
      url,
      authorization: new Headers(init?.headers).get("authorization"),
      body: typeof init?.body === "string" ? init.body : null,
    };
    upstream.push(call);
    return reply(call);
  });
}

async function send(platform: "discord" | "telegram", payload: unknown, bearer = token) {
  const response = await handleFetch(
    new Request(`${ORIGIN}/v1/channels/${platform}/send`, {
      method: "POST",
      headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
      body: JSON.stringify(payload),
    }),
    ctx.env,
    ctx.runtime,
  );
  return { status: response.status, body: (await response.json()) as Record<string, unknown> };
}

async function slack(path: "events" | "interactions", payload: unknown, signingSecret = ctx.env.SLACK_SIGNING_SECRET) {
  const body =
    path === "events" ? JSON.stringify(payload) : new URLSearchParams({ payload: JSON.stringify(payload) }).toString();
  const signed = await signSlackRequest(signingSecret ?? "", ctx.nowSec, body);
  const response = await handleFetch(
    new Request(`${ORIGIN}/v1/channels/slack/${path}`, {
      method: "POST",
      headers: {
        "content-type": path === "events" ? "application/json" : "application/x-www-form-urlencoded",
        "x-slack-request-timestamp": signed.timestamp,
        "x-slack-signature": signed.signature,
      },
      body,
    }),
    ctx.env,
    ctx.runtime,
  );
  return { status: response.status, body: (await response.json()) as Record<string, unknown> };
}

/** What the host received, checked against the stored copy a reconnecting host would get. */
function received(): NormalizedInboundEvent[] {
  const frames = ctx.hubs.clientSockets.get("node_a")?.[0]?.receivedFrames ?? [];
  const stored = [...ctx.db.pendingWebhookDeliveries.values()].map((row) => JSON.parse(row.payload_json) as unknown);
  const events = frames.filter((frame) => frame.type === "inbound_event");
  expect(stored).toEqual(events);
  return events.map((frame) => frame.event);
}

beforeEach(async () => {
  ctx = await createBridgeTestContext({ DISCORD_CLIENT_ID: BOT });
  upstream = [];
  token = await ctx.mintHostToken({ accountId: "acct_a", sub: "acct_a", nodeId: "node_a" });
  for (const [platform, scope] of [
    ["slack", "T0TEAM"],
    ["discord", GUILD],
    ["discord", "user:77"],
    ["telegram", "987654321"],
    ["telegram", "-100200300"],
    ["telegram", "managed_bot:55"],
  ] as const) {
    await claimChannelBinding(ctx.db, platform, scope, "acct_a", "node_a", `conn-${platform}`, ctx.nowSec);
  }
  const connected = await handleFetch(
    new Request(`${ORIGIN}/v1/host/connect`, { headers: { authorization: `Bearer ${token}` } }),
    ctx.env,
    ctx.runtime,
  );
  expect(connected.status).toBe(200);
});

describe("Telegram drafts", () => {
  const draft = (payload: Record<string, unknown>, chatId: unknown = "987654321") =>
    send("telegram", { chatId, method: "sendMessageDraft", payload });

  it("streams a draft to the verified chat and answers without a message id", async () => {
    answer(() => Response.json({ ok: true, result: true }));
    const entities = [{ type: "bold", offset: 0, length: 3 }];
    const full = { chat_id: "42", draft_id: 7, text: "Rea", message_thread_id: 3, entities };
    expect(await draft(full)).toEqual({ status: 200, body: { ok: true } });
    expect(await draft({ draft_id: -7, text: "", parse_mode: "HTML" }, 987654321)).toEqual({
      status: 200,
      body: { ok: true },
    });
    expect(upstream.map((call) => [call.url.split("/").at(-1), JSON.parse(call.body ?? "")])).toEqual([
      ["sendMessageDraft", { ...full, chat_id: "987654321" }],
      ["sendMessageDraft", { draft_id: -7, text: "", parse_mode: "HTML", chat_id: "987654321" }],
    ]);
  });

  it.each(["-100200300", "managed_bot:55"])("refuses the owned chat %s, which is not a private chat", async (chat) => {
    answer(() => Response.json({ ok: true, result: true }));
    expect(await draft({ draft_id: 1, text: "a" }, chat)).toMatchObject({
      status: 400,
      body: { error: "invalid_draft_chat" },
    });
    expect(upstream).toEqual([]);
  });

  it.each(["11111", "@someone"])("refuses the chat %s of someone else", async (chat) => {
    answer(() => Response.json({ ok: true, result: true }));
    expect(await draft({ draft_id: 1, text: "a" }, chat)).toMatchObject({
      status: 403,
      body: { error: "scope_not_owned" },
    });
    expect(upstream).toEqual([]);
  });

  it.each([
    ["no draft id", { text: "a" }],
    ["a zero draft id", { draft_id: 0, text: "a" }],
    ["a fractional draft id", { draft_id: 1.5, text: "a" }],
    ["a text draft id", { draft_id: "1", text: "a" }],
    ["a text that is not text", { draft_id: 1, text: 5 }],
    ["a malformed topic", { draft_id: 1, message_thread_id: "3" }],
    ["a malformed parse mode", { draft_id: 1, parse_mode: true }],
    ["malformed entities", { draft_id: 1, entities: "bold" }],
    ["a Stop button nobody would answer", { draft_id: 1, text: "a", can_stop: true }],
    ["keep_on_stop", { draft_id: 1, text: "a", keep_on_stop: true }],
    ["a keyboard", { draft_id: 1, text: "a", reply_markup: {} }],
    ["a name from the prototype", { draft_id: 1, text: "a", constructor: 1 }],
  ])("refuses a draft with %s", async (_name, payload) => {
    answer(() => Response.json({ ok: true, result: true }));
    expect(await draft(payload)).toMatchObject({ status: 400, body: { error: "invalid_draft_request" } });
    expect(upstream).toEqual([]);
  });

  it("refuses files like every other method, and passes on Telegram's wait", async () => {
    answer(() =>
      Response.json(
        { ok: false, error_code: 429, description: "Too Many Requests", parameters: { retry_after: 4 } },
        { status: 429 },
      ),
    );
    expect(await draft({ draft_id: 1, photo: "x" })).toMatchObject({
      status: 422,
      body: { error: "unsupported_managed_outbound_attachment" },
    });
    expect(upstream).toEqual([]);
    expect(await draft({ draft_id: 1, text: "a" })).toMatchObject({
      status: 429,
      body: { error: "telegram_upstream_error", retryAfterSecs: 4 },
    });
  });
});

describe("Discord deletes", () => {
  const own = { id: MESSAGE, channel_id: CHANNEL, author: { id: BOT } };
  const target = { action: "delete_message", guildId: GUILD, channelId: CHANNEL, messageId: MESSAGE };

  function discord(read: () => Response, remove: () => Response = () => new Response(null, { status: 204 })): void {
    answer((call) => {
      if (call.method === "DELETE") return remove();
      return call.url === `${DISCORD}/channels/${CHANNEL}`
        ? Response.json({ id: CHANNEL, guild_id: GUILD, type: 0 })
        : read();
    });
  }
  const deletes = () => upstream.filter((call) => call.method === "DELETE");

  it("deletes a message GOAT wrote", async () => {
    discord(() => Response.json(own));
    expect(await send("discord", target)).toEqual({ status: 200, body: { ok: true } });
    const url = `${DISCORD}/channels/${CHANNEL}/messages/${MESSAGE}`;
    const authorization = `Bot ${ctx.env.DISCORD_BOT_TOKEN}`;
    expect(upstream.slice(1)).toEqual([
      { method: "GET", url, authorization, body: null },
      { method: "DELETE", url, authorization, body: null },
    ]);
  });

  it.each([
    ["another person's message", () => Response.json({ ...own, author: { id: "5" } }), 403, "message_not_owned"],
    ["another message", () => Response.json({ ...own, id: "5" }), 502, "invalid_discord_message"],
    ["another channel's message", () => Response.json({ ...own, channel_id: "5" }), 502, "invalid_discord_message"],
    ["a message without an author", () => Response.json({ id: MESSAGE }), 502, "invalid_discord_message"],
    ["an answer that is not JSON", () => new Response("<html>"), 502, "invalid_discord_message"],
    ["a refused read", () => Response.json({ code: 50001 }, { status: 403 }), 403, "discord_upstream_error"],
    ["a missing message", () => Response.json({ code: 10008 }, { status: 404 }), 404, "discord_upstream_error"],
    ["a rate limit", () => Response.json({ retry_after: 1.2 }, { status: 429 }), 429, "discord_upstream_error"],
  ])("deletes nothing for %s", async (_name, read, status, error) => {
    discord(read);
    expect(await send("discord", target)).toMatchObject({ status, body: { error } });
    expect(deletes()).toEqual([]);
  });

  it("hides the bot token when Discord refuses the read", async () => {
    discord(() => Response.json({ message: `Bad ${ctx.env.DISCORD_BOT_TOKEN}` }, { status: 401 }));
    expect(await send("discord", target)).toMatchObject({ status: 401, body: { detail: "Bad [REDACTED]" } });
    expect(deletes()).toEqual([]);
  });

  it("deletes nothing when the bridge does not know its own bot", async () => {
    Object.assign(ctx.env, { DISCORD_CLIENT_ID: "" });
    discord(() => Response.json(own));
    expect(await send("discord", target)).toMatchObject({ status: 503, body: { error: "discord_unconfigured" } });
    expect(deletes()).toEqual([]);
  });

  it("passes on Discord's refusal of the delete itself", async () => {
    discord(
      () => Response.json(own),
      () => Response.json({ code: 10008, message: "Unknown Message" }, { status: 404 }),
    );
    expect(await send("discord", target)).toMatchObject({
      status: 404,
      body: { error: "discord_upstream_error", upstreamCode: 10008 },
    });
  });

  it.each([
    ["a parent path as message", { messageId: ".." }],
    ["a dot as message", { messageId: "." }],
    ["@original as message", { messageId: "@original" }],
    ["a number as message", { messageId: 1000 }],
    ["no message", { messageId: undefined }],
    ["a parent path as channel", { channelId: ".." }],
    ["a direct message scope", { guildId: "user:77" }],
  ])("refuses %s before any call to Discord", async (_name, change) => {
    discord(() => Response.json(own));
    expect(await send("discord", { ...target, ...change })).toMatchObject({ status: 400 });
    expect(upstream).toEqual([]);
  });

  it("refuses a server or channel this host does not own", async () => {
    answer(() => Response.json({ id: CHANNEL, guild_id: "5", type: 0 }));
    expect(await send("discord", target)).toMatchObject({ status: 403, body: { error: "channel_guild_mismatch" } });
    const other = await ctx.mintHostToken({ accountId: "acct_b", sub: "acct_b", nodeId: "node_b" });
    expect(await send("discord", target, other)).toMatchObject({ status: 403, body: { error: "scope_not_owned" } });
    expect(deletes()).toEqual([]);
  });

  const original = {
    action: "delete_interaction_original",
    externalScopeId: "user:77",
    applicationId: BOT,
    interactionToken: INTERACTION_TOKEN,
  };

  it("deletes an interaction's own answer with its token alone", async () => {
    answer(() => new Response(null, { status: 204 }));
    expect(await send("discord", { ...original, content: "ignored" })).toEqual({ status: 200, body: { ok: true } });
    expect(upstream).toEqual([
      {
        method: "DELETE",
        url: `${DISCORD}/webhooks/${BOT}/${INTERACTION_TOKEN}/messages/@original`,
        authorization: null,
        body: null,
      },
    ]);
  });

  it("hides the token when Discord refuses", async () => {
    answer(() => Response.json({ code: 50027, message: `Invalid ${INTERACTION_TOKEN}` }, { status: 401 }));
    expect(await send("discord", original)).toEqual({
      status: 401,
      body: {
        error: "discord_upstream_error",
        upstreamStatus: 401,
        upstreamCode: 50027,
        detail: "Invalid [REDACTED]",
      },
    });
  });

  it.each([
    ["a scope of someone else", { externalScopeId: "user:78" }, 403, "scope_not_owned"],
    ["two scopes", { guildId: GUILD }, 400, "invalid_target"],
    ["another application", { applicationId: "5" }, 400, "invalid_application_id"],
    ["a token with a path", { interactionToken: "../../../channels/1/x" }, 400, "invalid_interaction_token"],
  ])("refuses to delete an answer with %s", async (_name, change, status, error) => {
    answer(() => new Response(null, { status: 204 }));
    expect(await send("discord", { ...original, ...change })).toMatchObject({ status, body: { error } });
    expect(upstream).toEqual([]);
  });
});

describe("Slack Stop", () => {
  const event = {
    type: "agent_session_stopped",
    channel: "D0DM",
    user: "U0ALICE",
    thread_ts: "1700000000.000001",
    event_ts: "1700000009.000001",
    streaming_message_ts: ["1700000000.000002", "bad", 5],
  };
  const stop = (change: Record<string, unknown> = {}, envelope: Record<string, unknown> = {}) =>
    slack("events", {
      type: "event_callback",
      team_id: "T0TEAM",
      event_id: "Ev0001",
      event: { ...event, ...change },
      ...envelope,
    });

  it("reaches the host once, with the conversation and the streams Slack ended", async () => {
    expect(await stop()).toEqual({ status: 200, body: { ok: true, delivered: true, queued: false } });
    expect(await stop()).toEqual({ status: 200, body: { ok: true, duplicate: true } });
    expect(received()).toEqual([
      {
        platform: "slack",
        kind: "agent_session_stopped",
        eventType: "agent_session_stopped",
        externalScopeId: "T0TEAM",
        connectionId: "conn-slack",
        dedupKey: "slack:event:Ev0001",
        channelId: "D0DM",
        threadId: "1700000000.000001",
        senderId: "U0ALICE",
        eventTs: "1700000009.000001",
        streamingMessageTs: ["1700000000.000002"],
        attachments: [],
        receivedAt: ctx.nowSec,
      },
    ]);
  });

  it("keeps a Stop outside a thread, without a user or a stream", async () => {
    await stop({ thread_ts: undefined, user: undefined, streaming_message_ts: [] });
    const [only] = received();
    expect(only).toMatchObject({ channelId: "D0DM", streamingMessageTs: [] });
    expect(only).not.toHaveProperty("threadId");
    expect(only).not.toHaveProperty("senderId");
  });

  it("keeps at most 50 streams", async () => {
    await stop({ streaming_message_ts: Array.from({ length: 51 }, (_, i) => `1700000000.${i}`) });
    expect(received()[0]?.streamingMessageTs).toHaveLength(50);
  });

  it.each([
    ["channel", { channel: "../x" }],
    ["missing channel", { channel: undefined }],
    ["thread", { thread_ts: "yesterday" }],
    ["user", { user: 7 }],
  ])("drops a Stop with a malformed %s", async (_name, change) => {
    expect(await stop(change)).toEqual({ status: 200, body: { ok: true, ignored: true } });
    expect(received()).toEqual([]);
  });

  it("is refused with a wrong signature and goes nowhere for an unconnected workspace", async () => {
    expect(await slack("events", { type: "event_callback", team_id: "T0TEAM", event }, "wrong")).toMatchObject({
      status: 401,
    });
    expect(await stop({}, { team_id: "T0OTHER" })).toEqual({ status: 200, body: { ok: true, routed: false } });
    expect(received()).toEqual([]);
  });
});

describe("Slack button clicks", () => {
  const action = {
    type: "button",
    action_id: "goat.approve",
    block_id: "goat_request",
    value: '{"r":"req-1"}',
    action_ts: "1700000011.000001",
  };
  const click = {
    type: "block_actions",
    trigger_id: "trig-1",
    response_url: "https://hooks.slack.com/actions/CANARY-URL",
    team: { id: "T0TEAM" },
    user: { id: "U0ALICE", team_id: "T0OTHER" },
    channel: { id: "C0OPEN" },
    message: {
      ts: "1700000010.000001",
      thread_ts: "1700000000.000001",
      text: "CANARY-TEXT",
      blocks: [{ type: "section", text: { type: "mrkdwn", text: "CANARY-BLOCK" } }],
    },
    actions: [action],
  };
  // The event hosts have received for every interaction so far.
  const bare = {
    platform: "slack",
    kind: "interaction",
    externalScopeId: "T0TEAM",
    connectionId: "conn-slack",
    dedupKey: "slack:interaction:T0TEAM:trig-1",
    channelId: "C0OPEN",
    senderId: "U0ALICE",
    interactionId: "trig-1",
    attachments: [],
  };

  it("names the button, its value and its message, and nothing else of the message", async () => {
    expect(await slack("interactions", click)).toEqual({
      status: 200,
      body: { ok: true, delivered: true, queued: false },
    });
    expect(await slack("interactions", click)).toEqual({ status: 200, body: { ok: true, duplicate: true } });
    expect(received()).toEqual([
      {
        ...bare,
        eventType: "block_actions",
        messageId: "1700000010.000001",
        threadId: "1700000000.000001",
        action_id: "goat.approve",
        value: '{"r":"req-1"}',
        blockId: "goat_request",
        actionTs: "1700000011.000001",
        senderTeamId: "T0OTHER",
        receivedAt: ctx.nowSec,
      },
    ]);
    expect(JSON.stringify(received())).not.toContain("CANARY");
  });

  it("keeps an empty value and leaves out what Slack did not send", async () => {
    await slack("interactions", {
      ...click,
      user: { id: "U0ALICE" },
      message: { ts: "1700000010.000001" },
      actions: [{ action_id: "goat.stop", value: "" }],
    });
    expect(received()).toEqual([
      {
        ...bare,
        eventType: "block_actions",
        messageId: "1700000010.000001",
        action_id: "goat.stop",
        value: "",
        receivedAt: ctx.nowSec,
      },
    ]);
  });

  it.each([
    ["another kind of interaction", { type: "message_action" }],
    ["a click outside a message", { message: undefined }],
    ["no action", { actions: [] }],
    ["no action id", { actions: [{ ...action, action_id: "" }] }],
    ["a long action id", { actions: [{ ...action, action_id: "a".repeat(256) }] }],
    ["no value", { actions: [{ ...action, value: undefined }] }],
    ["a long value", { actions: [{ ...action, value: "a".repeat(2_001) }] }],
    ["a malformed message", { message: { ts: "now" } }],
    ["a malformed thread", { message: { ...click.message, thread_ts: "now" } }],
    ["a malformed user workspace", { user: { id: "U0ALICE", team_id: 7 } }],
  ])("sends the event as before for %s", async (_name, change) => {
    await slack("interactions", { ...click, ...change });
    expect(received()).toEqual([{ ...bare, receivedAt: ctx.nowSec }]);
  });

  it.each([
    ["user", { user: { id: "u-1" } }, { senderId: "u-1" }],
    ["channel", { channel: { id: "c-1" } }, { channelId: "c-1" }],
    [
      "trigger",
      { trigger_id: "t".repeat(256) },
      { interactionId: "t".repeat(256), dedupKey: `slack:interaction:T0TEAM:${"t".repeat(256)}` },
    ],
  ])("sends the event as before for a malformed %s", async (_name, change, sent) => {
    await slack("interactions", { ...click, ...change });
    expect(received()).toEqual([{ ...bare, ...sent, receivedAt: ctx.nowSec }]);
  });
});
