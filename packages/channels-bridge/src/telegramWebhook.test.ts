import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import { createBridgeTestContext, type BridgeTestContext } from "./testing/harness.ts";

async function connectHostWs(ctx: BridgeTestContext, token: string): Promise<Response> {
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/host/connect", {
      method: "GET",
      headers: { authorization: `Bearer ${token}` },
    }),
    ctx.env,
    ctx.runtime,
  );
}

async function postTelegramWebhook(
  ctx: BridgeTestContext,
  payload: unknown,
  secretToken = ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "",
): Promise<Response> {
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
      method: "POST",
      headers: { "x-telegram-bot-api-secret-token": secretToken },
      body: JSON.stringify(payload),
    }),
    ctx.env,
    ctx.runtime,
  );
}

async function postAuthedJson(
  ctx: BridgeTestContext,
  path: string,
  token: string,
  payload: unknown,
): Promise<Response> {
  return handleFetch(
    new Request(`https://channels.trygoat.ai${path}`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
      body: JSON.stringify(payload),
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("Telegram webhook UX, bot/edit filtering, and outbound 429 propagation", () => {
  it("sends best-effort Telegram confirmation on /start <nonce> and helpful notices on invalid nonce or unbound private chat (never group spam)", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_tg_ux",
      sub: "acct_tg_ux",
      nodeId: "node_tg_ux",
    });
    const sentMessages: { chat_id: string; text: string }[] = [];
    ctx.setFetchMock(async (input, init) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/sendMessage")) {
        const body = init?.body
          ? (JSON.parse(String(init.body)) as { chat_id: string; text: string })
          : { chat_id: "", text: "" };
        sentMessages.push(body);
        return new Response(
          JSON.stringify({ ok: true, result: { message_id: 100 + sentMessages.length } }),
          { status: 200 },
        );
      }
      return new Response("not found", { status: 418 });
    });

    // 1. Unbound private chat gets onboarding guidance (throttled within 60s); unbound group chat stays silent
    const unboundDm = await postTelegramWebhook(ctx, {
      update_id: 9101,
      message: {
        message_id: 1,
        chat: { id: 445566, type: "private", first_name: "Jun" },
        from: { id: 445566, is_bot: false },
        text: "/start",
      },
    });
    expect(unboundDm.status).toBe(200);
    expect(sentMessages.length).toBe(1);
    expect(sentMessages[0]?.chat_id).toBe("445566");
    expect(sentMessages[0]?.text).toContain("Settings");

    // Second unbound DM within 60s is throttled (no 429 flood amplification)
    const unboundDmFlood = await postTelegramWebhook(ctx, {
      update_id: 91011,
      message: {
        message_id: 11,
        chat: { id: 445566, type: "private", first_name: "Jun" },
        from: { id: 445566, is_bot: false },
        text: "spam",
      },
    });
    expect(unboundDmFlood.status).toBe(200);
    expect(sentMessages.length).toBe(1);

    // Unbound group chat stays silent even on invalid /start <junk> or /start@OtherBot
    const unboundGroup = await postTelegramWebhook(ctx, {
      update_id: 9102,
      message: {
        message_id: 2,
        chat: { id: -1009988, type: "supergroup", title: "Dev" },
        from: { id: 445566, is_bot: false },
        text: "/start invalidnonce123",
      },
    });
    expect(unboundGroup.status).toBe(200);
    expect(sentMessages.length).toBe(1);

    // Group with positive-looking chat id but explicit type "group" is still treated as non-private
    const groupExplicitType = await postTelegramWebhook(ctx, {
      update_id: 91021,
      message: {
        message_id: 21,
        chat: { id: 998877, type: "group", title: "Group" },
        from: { id: 445566, is_bot: false },
        text: "/start invalidnonce123",
      },
    });
    expect(groupExplicitType.status).toBe(200);
    expect(sentMessages.length).toBe(1);

    // 2. Invalid /start <nonce> in private chat sends expired/invalid guidance (and throttles repeats)
    const badNonce = await postTelegramWebhook(ctx, {
      update_id: 9103,
      message: {
        message_id: 3,
        chat: { id: 445566, type: "private" },
        from: { id: 445566, is_bot: false },
        text: "/start invalidnonce123",
      },
    });
    expect(badNonce.status).toBe(200);
    expect(sentMessages.length).toBe(2);
    expect(sentMessages[1]?.text.toLowerCase()).toContain("expired");

    const badNonceFlood = await postTelegramWebhook(ctx, {
      update_id: 91031,
      message: {
        message_id: 31,
        chat: { id: 445566, type: "private" },
        from: { id: 445566, is_bot: false },
        text: "/start anotherbadnonce",
      },
    });
    expect(badNonceFlood.status).toBe(200);
    expect(sentMessages.length).toBe(2);

    // 3. Valid /start <nonce> binds and sends confirmation message
    const startRes = await postAuthedJson(ctx, "/v1/channels/telegram/deeplink/start", tok, {
      connectionId: "tg-ux",
      botId: "main",
    });
    const { nonce } = (await startRes.json()) as { nonce: string };
    const goodRes = await postTelegramWebhook(ctx, {
      update_id: 9104,
      message: {
        message_id: 4,
        chat: { id: 445566, type: "private", first_name: "Jun" },
        from: { id: 445566, is_bot: false, username: "jun" },
        text: `/start ${nonce}`,
      },
    });
    expect(goodRes.status).toBe(200);
    expect(sentMessages.length).toBe(3);
    expect(sentMessages[2]?.chat_id).toBe("445566");
    expect(sentMessages[2]?.text.toLowerCase()).toContain("connected");
  });

  it("ignores Telegram bot-authored messages, bot callback queries, and edited_message updates; includes chatTitle on messages", async () => {
    const ctx = await createBridgeTestContext();
    await claimChannelBinding(
      ctx.db,
      "telegram",
      "667788",
      "acct_tg_filt",
      "node_tg_filt",
      "conn_tg_filt",
      ctx.nowSec,
    );
    const tok = await ctx.mintHostToken({
      accountId: "acct_tg_filt",
      sub: "acct_tg_filt",
      nodeId: "node_tg_filt",
    });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_tg_filt")?.[0];

    // Bot-authored message -> ignored
    const botMsg = await postTelegramWebhook(ctx, {
      update_id: 9201,
      message: {
        message_id: 10,
        chat: { id: 667788, type: "private" },
        from: { id: 999, is_bot: true },
        text: "bot loop",
      },
    });
    expect(botMsg.status).toBe(200);
    expect(((await botMsg.json()) as { ignored?: boolean }).ignored).toBe(true);

    // Bot-authored callback_query -> ignored
    const botCb = await postTelegramWebhook(ctx, {
      update_id: 9202,
      callback_query: {
        id: "cb-bot",
        from: { id: 999, is_bot: true },
        message: { message_id: 11, chat: { id: 667788, type: "private" } },
        data: "x",
      },
    });
    expect(botCb.status).toBe(200);
    expect(((await botCb.json()) as { ignored?: boolean }).ignored).toBe(true);

    // edited_message -> ignored (never spawns a duplicate turn)
    const edited = await postTelegramWebhook(ctx, {
      update_id: 9203,
      edited_message: {
        message_id: 12,
        chat: { id: 667788, type: "private" },
        from: { id: 667788, is_bot: false },
        text: "edited typo",
      },
    });
    expect(edited.status).toBe(200);
    expect(((await edited.json()) as { ignored?: boolean }).ignored).toBe(true);
    expect((ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event").length).toBe(0);

    // Normal human message includes chatTitle
    const human = await postTelegramWebhook(ctx, {
      update_id: 9204,
      message: {
        message_id: 13,
        chat: { id: 667788, type: "private", first_name: "Jun", last_name: "Kim" },
        from: { id: 667788, is_bot: false, username: "jun" },
        text: "hi",
      },
    });
    expect(human.status).toBe(200);
    const ev = (ws?.receivedFrames ?? []).find((f) => f.type === "inbound_event");
    expect(ev?.type).toBe("inbound_event");
    if (ev?.type === "inbound_event") {
      expect(ev.event.chatTitle).toBe("Jun Kim");
      expect(ev.event.senderName).toBe("jun");
    }

    // Without a username the person's own name goes along, also on a button press in a group.
    const from = { id: 778899, is_bot: false, first_name: "Mina", last_name: "Park" };
    const chat = { id: 667788, type: "group", title: "Release" };
    await postTelegramWebhook(ctx, {
      update_id: 9205,
      message: { message_id: 14, chat, from, text: "hello" },
    });
    await postTelegramWebhook(ctx, {
      update_id: 9206,
      callback_query: { id: "cb_1", from, data: "yes", message: { message_id: 14, chat } },
    });
    const named = (ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event").slice(1);
    expect(named).toHaveLength(2);
    for (const frame of named) {
      expect(frame.type === "inbound_event" && frame.event).toMatchObject({
        chatTitle: "Release",
        senderName: "Mina Park",
      });
    }
  });

  it("propagates Telegram 429 retry_after and errorCode on outbound relay errors", async () => {
    const ctx = await createBridgeTestContext();
    await claimChannelBinding(
      ctx.db,
      "telegram",
      "889900",
      "acct_tg_429",
      "node_tg_429",
      "conn_tg_429",
      ctx.nowSec,
    );
    const tok = await ctx.mintHostToken({
      accountId: "acct_tg_429",
      sub: "acct_tg_429",
      nodeId: "node_tg_429",
    });
    ctx.setFetchMock(async (input) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/sendMessage")) {
        return new Response(
          JSON.stringify({
            ok: false,
            error_code: 429,
            description: "Too Many Requests: retry after 17",
            parameters: { retry_after: 17 },
          }),
          { status: 429 },
        );
      }
      return new Response("not found", { status: 418 });
    });

    const res = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "889900",
      method: "sendMessage",
      payload: { text: "hello" },
    });
    expect(res.status).toBe(429);
    expect(res.headers.get("retry-after")).toBe("17");
    const json = (await res.json()) as {
      error: string;
      retryAfterSecs?: number;
      errorCode?: number;
    };
    expect(json.error).toBe("telegram_upstream_error");
    expect(json.retryAfterSecs).toBe(17);
    expect(json.errorCode).toBe(429);
  });

  it("preserves threadId and messageId on callback_query and allows deleteMessage outbound", async () => {
    const ctx = await createBridgeTestContext();
    await claimChannelBinding(
      ctx.db,
      "telegram",
      "-100777888",
      "acct_tg_stop",
      "node_tg_stop",
      "conn_tg_stop",
      ctx.nowSec,
    );
    const tok = await ctx.mintHostToken({
      accountId: "acct_tg_stop",
      sub: "acct_tg_stop",
      nodeId: "node_tg_stop",
    });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_tg_stop")?.[0];

    const cbRes = await postTelegramWebhook(ctx, {
      update_id: 9501,
      callback_query: {
        id: "cb-stop-1",
        from: { id: 4242, is_bot: false },
        message: {
          message_id: 501,
          message_thread_id: 77,
          chat: { id: -100777888, type: "supergroup" },
        },
        data: "goat:stop:deadbeef",
      },
    });
    expect(cbRes.status).toBe(200);
    const ev = (ws?.receivedFrames ?? []).find((f) => f.type === "inbound_event");
    expect(ev?.type).toBe("inbound_event");
    if (ev?.type === "inbound_event") {
      expect(ev.event.threadId).toBe("77");
      expect(ev.event.messageId).toBe("501");
      expect(ev.event.callbackQueryId).toBe("cb-stop-1");
      expect(ev.event.text).toBe("goat:stop:deadbeef");
    }

    ctx.setFetchMock(async (input) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/deleteMessage")) {
        return new Response(JSON.stringify({ ok: true, result: true }), { status: 200 });
      }
      return new Response("unexpected", { status: 418 });
    });
    const delRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "-100777888",
      method: "deleteMessage",
      payload: { chat_id: "-100777888", message_id: 501 },
    });
    expect(delRes.status).toBe(200);
  });
});
