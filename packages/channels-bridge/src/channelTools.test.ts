import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import { createBridgeTestContext } from "./testing/harness.ts";

type Platform = "discord" | "telegram";
const channel = {
  id: "55",
  guild_id: "42",
  type: 0,
  name: "general",
  parent_id: null,
  topic: "work",
};
const author = { id: "8", username: "dev", global_name: null, bot: false };
const hidden = { token: "never-forward", url: "private" };

async function fixture(
  platform: Platform,
  scope = platform === "discord" ? "42" : "-100123",
  stored = "custom",
) {
  const ctx = await createBridgeTestContext();
  const token = await ctx.mintHostToken();
  await claimChannelBinding(
    ctx.db,
    platform,
    scope,
    "acct_alpha",
    "node_alpha_1",
    stored,
    ctx.nowSec,
  );
  const calls: { path: string; method: string; body: unknown; safe: boolean }[] = [];
  const responses: (Response | Error)[] = [];
  ctx.setFetchMock(async (input, init) => {
    const url = new URL(String(input));
    if (url.host === "auth.trygoat.ai") return new Response("", { status: 418 });
    const prefix =
      platform === "discord"
        ? "https://discord.com/api/v10/"
        : `https://api.telegram.org/bot${encodeURIComponent(ctx.env.TELEGRAM_BOT_TOKEN ?? "")}/`;
    const auth = new Headers(init?.headers).get("authorization");
    const correctAuth =
      platform === "discord" ? auth === `Bot ${ctx.env.DISCORD_BOT_TOKEN}` : auth === null;
    calls.push({
      path: url.href.startsWith(prefix) ? url.href.slice(prefix.length) : "unexpected destination",
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
      safe: init?.redirect === "manual" && correctAuth,
    });
    const response = responses.shift();
    if (response instanceof Error) throw response;
    return response ?? new Response("", { status: 503 });
  });
  function reply(...values: unknown[]) {
    for (const value of values) {
      responses.push(Response.json(platform === "telegram" ? { ok: true, result: value } : value));
    }
  }
  function post(
    operation: string,
    args: unknown = {},
    overrides = {},
    bearer = token,
    contentType = "application/json",
  ) {
    return handleFetch(
      new Request(`https://channels.trygoat.ai/v1/channels/${platform}/tools`, {
        method: "POST",
        headers: {
          ...(bearer ? { authorization: `Bearer ${bearer}` } : {}),
          "content-type": contentType,
        },
        body: JSON.stringify({
          connectionId: "custom",
          externalScopeId: scope,
          operation,
          args,
          ...overrides,
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
  }
  async function ok(operation: string, args: unknown = {}, overrides = {}) {
    const res = await post(operation, args, overrides);
    expect(res.status).toBe(200);
    expect(calls.every((c) => c.safe)).toBe(true);
    return ((await res.json()) as { result: unknown }).result;
  }
  return { ctx, calls, responses, post, reply, ok };
}

describe.each(["discord", "telegram"] as const)("%s tools boundary", (platform) => {
  it("authenticates every request and requires all active binding fields before provider work", async () => {
    const { ctx, calls, post, ok } = await fixture(platform, "42");
    const other = platform === "discord" ? "telegram" : "discord";
    await claimChannelBinding(
      ctx.db,
      other,
      "43",
      "acct_alpha",
      "node_alpha_1",
      "custom",
      ctx.nowSec,
    );
    expect((await post("verify", {}, {}, "")).status).toBe(401);
    for (const claims of [{ accountId: "other", sub: "other" }, { nodeId: "other" }]) {
      expect((await post("verify", {}, {}, await ctx.mintHostToken(claims))).status).toBe(403);
    }
    expect((await post("verify", {}, { externalScopeId: "43" })).status).toBe(403);
    expect((await post("verify", {}, { connectionId: platform + "-42" })).status).toBe(403);
    expect(await ok("verify")).toBe(true);
    const row = ctx.db.channelBindings.get(platform + "\u000042");
    if (!row) throw new Error("Missing test binding");
    row.status = "revoked";
    expect((await post("verify")).status).toBe(403);
    expect(
      (await post("send", platform === "discord" ? { channelId: "55", text: "x" } : { text: "x" }))
        .status,
    ).toBe(403);
    expect(calls).toHaveLength(0);
  });

  it("canonicalizes only the stored platform sentinel to the exact host-derived id", async () => {
    const scope = platform === "discord" ? "42" : "-100123";
    const sentinel = platform === "discord" ? "discord-oauth" : "telegram-managed";
    const { post, ok } = await fixture(platform, scope, sentinel);
    expect(await ok("verify", {}, { connectionId: platform + "-" + scope })).toBe(true);
    for (const connectionId of [sentinel, "custom", platform + "-43"]) {
      expect((await post("verify", {}, { connectionId })).status).toBe(403);
    }
    const crossed = await fixture(
      platform,
      scope,
      platform === "discord" ? "telegram-managed" : "discord-oauth",
    );
    expect(
      (await crossed.post("verify", {}, { connectionId: platform + "-" + scope })).status,
    ).toBe(403);
  });

  it("rejects opaque bindings, bad envelopes, binary bodies and unknown operations", async () => {
    const opaque = await fixture(platform, platform === "discord" ? "user:8" : "managed_bot:8");
    expect((await opaque.post("verify")).status).toBe(400);
    const { post, calls } = await fixture(platform);
    for (const overrides of [
      { externalScopeId: "42/../44" },
      { externalScopeId: 42 },
      { externalScopeId: "042" },
      { args: [] },
      { args: null },
      { args: { chatId: "42" } },
      { headers: {} },
      { clientRequestId: "x" },
      { operation: "__proto__" },
      { operation: "constructor" },
      { operation: "upload" },
      { operation: platform === "discord" ? "chat_info" : "guild_info" },
    ])
      expect((await post("verify", {}, overrides)).status).toBe(400);
    expect((await post("send", {}, {}, undefined, "multipart/form-data")).status).toBe(415);
    expect((await post("send", { text: "x".repeat(65537) })).status).toBe(413);
    expect(calls).toHaveLength(0);
  });

  it("fails closed on provider errors, redirects and transport exceptions without retry or disclosure", async () => {
    const { ctx, responses, post, calls, reply } = await fixture(platform);
    const token =
      (platform === "discord" ? ctx.env.DISCORD_BOT_TOKEN : ctx.env.TELEGRAM_BOT_TOKEN) ?? "";
    for (const failure of [
      Response.redirect("https://invalid.example/", 307),
      Response.json({ message: token, description: "private" }, { status: 403 }),
      new Error(token),
      new Response("private"),
      Response.json({ ok: false, description: token }),
    ]) {
      if (platform === "discord") reply(channel);
      responses.push(failure);
      const res = await post(
        "send",
        platform === "discord" ? { channelId: "55", text: "x" } : { text: "x" },
      );
      expect([403, 502]).toContain(res.status);
      const body = await res.text();
      expect(body.includes(token) || body.includes("private")).toBe(false);
    }
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(5);
    expect(calls.every((c) => c.safe)).toBe(true);
  });

  it("rejects foreign scopes, nested objects in scalar slots and reflected credentials in successful responses", async () => {
    const { ctx, post, reply } = await fixture(platform, "42");
    const discord = platform === "discord";
    const operation = discord ? "guild_info" : "chat_info";
    const token = (discord ? ctx.env.DISCORD_BOT_TOKEN : ctx.env.TELEGRAM_BOT_TOKEN) ?? "";
    const id = discord ? "42" : 42;
    const field = discord ? "name" : "title";
    for (const data of [
      { id: discord ? "43" : 43 },
      { id, [field]: hidden },
      { id, [field]: token },
      { id, [field]: encodeURIComponent(token) },
    ]) {
      reply(data);
      const res = await post(operation);
      expect(res.status).toBe(502);
      expect(((await res.json()) as { error: string }).error).toBe("channel_tool_upstream_error");
    }
  });
});

describe("managed Discord tools", () => {
  it("projects guild, channels, threads and guild member lookups and encodes search terms", async () => {
    const { calls, reply, ok } = await fixture("discord");
    const guild = { id: "42", name: "Dev", description: null, approximate_member_count: 7 };
    const member = { user: author, nick: "dev" };
    const rawMember = { user: { ...author, ...hidden }, nick: "dev", roles: [hidden] };
    const thread = { id: "56", name: "discussion", parent_id: "55", type: 11 };
    reply(
      { ...guild, ...hidden },
      [{ ...channel, ...hidden }],
      { threads: [{ ...thread, topic: "private" }], members: [hidden] },
      [rawMember],
      [rawMember],
      rawMember,
    );
    expect(await ok("guild_info")).toEqual(guild);
    expect(await ok("channels_list")).toEqual([
      { id: "55", name: "general", type: 0, parent_id: null, topic: "work" },
    ]);
    expect(await ok("threads")).toEqual({ threads: [thread] });
    expect(await ok("members_list", { limit: 3, after: "7" })).toEqual([member]);
    expect(await ok("members_list", { query: "X&limit=500" })).toEqual([member]);
    expect(await ok("user_lookup", { userId: "8" })).toEqual(member);
    expect(calls.map((c) => c.path)).toEqual([
      "guilds/42?with_counts=true",
      "guilds/42/channels",
      "guilds/42/threads/active",
      "guilds/42/members?limit=3&after=7",
      "guilds/42/members/search?query=X%26limit%3D500&limit=25",
      "guilds/42/members/8",
    ]);
  });

  it("names only the channels everyone in the server sees, and nothing about roles", async () => {
    const { calls, reply, ok } = await fixture("discord");
    const view = "1024";
    const at = (id: string, overwrites?: unknown) => ({
      ...channel,
      id,
      ...(overwrites === undefined ? {} : { permission_overwrites: overwrites }),
    });
    const everyone = (allow: string, deny: string) => [{ id: "42", type: 0, allow, deny }];
    const channels = [
      at("61", []),
      at("62", everyone("0", view)),
      at("63", everyone(view, "0")),
      at("64", [{ id: "77", type: 0, allow: view, deny: "0" }]),
      at("65"),
    ];
    const guild = (permissions?: string) => ({
      id: "42",
      roles: [{ id: "77", permissions: "8" }, { id: "42", permissions }],
    });
    for (const [permissions, ids] of [
      [view, ["61", "63", "64"]],
      ["0", ["63"]],
      ["8", ["61", "62", "63", "64", "65"]],
      ["not a number", []],
      [undefined, []],
    ] as const) {
      reply(guild(permissions), channels);
      expect(await ok("public_channels")).toEqual({ ids });
    }
    expect(calls.slice(0, 2).map((c) => c.path)).toEqual(["guilds/42", "guilds/42/channels"]);
  });

  it("uses a fresh channel lookup for every operation and drops nested message data", async () => {
    const { calls, reply, responses, ok } = await fixture("discord");
    const input = { channelId: "55" };
    const message = { id: "10", author, timestamp: "now", content: "text" };
    reply(
      { ...channel, ...hidden },
      channel,
      [
        {
          ...message,
          author: { ...author, ...hidden },
          referenced_message: hidden,
          attachments: [{ filename: "a", ...hidden }],
          message_reference: { message_id: "9", ...hidden },
        },
        { ...message, id: "9", attachments: [] },
      ],
      channel,
      { id: "11", ...hidden },
      channel,
    );
    responses.push(new Response(null, { status: 204 }));
    reply(channel);
    responses.push(new Response(null, { status: 204 }));
    reply(channel, { id: "12", ...hidden });
    expect(await ok("channel_info", input)).toEqual(channel);
    expect(await ok("history", { ...input, limit: 2, before: "11" })).toEqual([
      { ...message, attachments: [{ filename: "a" }], message_reference: { message_id: "9" } },
      { ...message, id: "9", attachments: [] },
    ]);
    expect(await ok("send", { ...input, text: "@everyone <@&1>", replyToMessageId: "10" })).toEqual(
      { id: "11" },
    );
    expect(await ok("react", { ...input, messageId: "10", emoji: "👍" })).toBe(true);
    expect(await ok("react", { ...input, messageId: "10", emoji: "wave:7", remove: true })).toBe(
      true,
    );
    expect(await ok("thread_create", { ...input, messageId: "10", name: "chat" })).toEqual({
      id: "12",
    });
    expect(calls.filter((c) => c.path === "channels/55")).toHaveLength(6);
    expect(
      calls.filter((c) => c.path !== "channels/55").map((c) => [c.method, c.path, c.body]),
    ).toEqual([
      ["GET", "channels/55/messages?limit=2&before=11", undefined],
      [
        "POST",
        "channels/55/messages",
        {
          content: "@everyone <@&1>",
          allowed_mentions: { parse: [], replied_user: false },
          message_reference: { message_id: "10" },
        },
      ],
      ["PUT", "channels/55/messages/10/reactions/%F0%9F%91%8D/@me", undefined],
      ["DELETE", "channels/55/messages/10/reactions/wave%3A7/@me", undefined],
      ["POST", "channels/55/messages/10/threads", { name: "chat" }],
    ]);
  });

  it("denies foreign guilds, DMs and inconsistent IDs before reading or writing", async () => {
    const { post, calls, reply } = await fixture("discord");
    for (const [operation, args] of [
      ["channel_info", {}],
      ["send", { text: "x" }],
      ["react", { messageId: "2", emoji: "👍" }],
      ["history", {}],
      ["thread_create", { messageId: "2", name: "x" }],
    ] as const) {
      for (const mismatch of [
        { guild_id: "43" },
        { guild_id: null },
        { id: "56" },
        { type: 1 },
        { type: 3 },
      ]) {
        reply({ ...channel, ...mismatch });
        expect((await post(operation, { channelId: "55", ...args })).status).toBe(403);
      }
    }
    expect(calls).toHaveLength(25);
    expect(calls.every((c) => c.path === "channels/55" && c.method === "GET")).toBe(true);
  });

  it("orders after pages newest first without losing snowflake precision", async () => {
    const { reply, ok, calls } = await fixture("discord");
    const newer = { id: "123456789000000001", author, attachments: [] };
    const older = { ...newer, id: "123456789000000000" };
    reply(channel, [older, newer]);
    expect(await ok("history", { channelId: "55", after: "7" })).toEqual([newer, older]);
    expect(calls.at(-1)?.path).toBe("channels/55/messages?limit=50&after=7");
  });

  it("validates the complete operation before any channel lookup", async () => {
    const { post, calls } = await fixture("discord");
    expect((await post("channel_info", { channelId: "55/../99" })).status).toBe(400);
    for (const [operation, args] of [
      ["send", { text: "x", allowed_mentions: {} }],
      ["send", { text: "x", files: [] }],
      ["send", { text: "x".repeat(2001) }],
      ["send", { text: "x", replyToMessageId: 10 }],
      ["history", { limit: 101 }],
      ["history", { before: "1", after: "2" }],
      ["history", { before: "1?x=2" }],
      ["react", { messageId: "10", emoji: ".." }],
      ["react", { messageId: "10", emoji: "../x" }],
      ["react", { messageId: "1#x", emoji: "👍" }],
      ["thread_create", { messageId: "1", name: "" }],
    ] as const)
      expect((await post(operation, { channelId: "55", ...args })).status).toBe(400);
    expect((await post("members_list", { query: "x", after: "8" })).status).toBe(400);
    expect((await post("user_lookup", { userId: "1/roles" })).status).toBe(400);
    expect(calls).toHaveLength(0);
  });
});

describe("managed Telegram tools", () => {
  it("pins plain signed decimal chat ids and projects only the requested fields", async () => {
    const { calls, reply, ok } = await fixture("telegram");
    const chat = { id: -100123, type: "supergroup", title: "Dev", username: "team" };
    const user = { id: 8, username: "dev", first_name: "J", last_name: "K", is_bot: false };
    reply(
      { ...chat, invite_link: "private", pinned_message: hidden },
      [{ status: "creator", user: { ...user, ...hidden }, ...hidden }],
      9,
      { message_id: 11, reply_to_message: hidden },
      true,
      true,
    );
    expect(await ok("chat_info")).toEqual(chat);
    expect(await ok("administrators")).toEqual([{ status: "creator", user }]);
    expect(await ok("members_count")).toBe(9);
    expect(await ok("send", { text: "hi", messageThreadId: 2, replyToMessageId: 10 })).toEqual({
      message_id: 11,
    });
    expect(await ok("react", { messageId: 10, emoji: "👍" })).toBe(true);
    expect(await ok("react", { messageId: 10, emoji: "👍", remove: true })).toBe(true);
    expect(calls.map((c) => [c.method, c.path, c.body])).toEqual([
      ["POST", "getChat", { chat_id: "-100123" }],
      ["POST", "getChatAdministrators", { chat_id: "-100123" }],
      ["POST", "getChatMemberCount", { chat_id: "-100123" }],
      [
        "POST",
        "sendMessage",
        {
          chat_id: "-100123",
          text: "hi",
          message_thread_id: 2,
          reply_parameters: { message_id: 10 },
        },
      ],
      [
        "POST",
        "setMessageReaction",
        { chat_id: "-100123", message_id: 10, reaction: [{ type: "emoji", emoji: "👍" }] },
      ],
      ["POST", "setMessageReaction", { chat_id: "-100123", message_id: 10, reaction: [] }],
    ]);
  });

  it("denies arbitrary methods, egress and invalid topic, reaction or message ids", async () => {
    const { post, calls } = await fixture("telegram");
    for (const args of [
      { chatId: "8" },
      { chat_id: "8" },
      { method: "getFile" },
      { payload: {} },
      { file: "abc" },
      { messageThreadId: "2" },
      { replyToMessageId: 0 },
      { messageThreadId: 1.5 },
      { messageThreadId: 2 ** 53 },
      { text: "x".repeat(4097) },
      { text: { url: "x" } },
      { reply_parameters: {} },
    ])
      expect((await post("send", { text: "hi", ...args })).status).toBe(400);
    expect((await post("getManagedBotToken")).status).toBe(400);
    expect((await post("react", { messageId: 10, emoji: "👍", remove: 1 })).status).toBe(400);
    expect(calls).toHaveLength(0);
  });
});
