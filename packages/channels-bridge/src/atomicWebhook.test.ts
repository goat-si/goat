import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import {
  createBridgeTestContext,
  signSlackRequest,
  signDiscordInteraction,
  type BridgeTestContext,
} from "./testing/harness.ts";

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

function abortNextDelivery(ctx: BridgeTestContext) {
  let failOnce = true;
  ctx.db.failQueryPredicate = (sql) => {
    if (failOnce && sql.startsWith("INSERT INTO pending_webhook_deliveries ")) {
      failOnce = false;
      return true;
    }
    return false;
  };
}

async function postSignedSlack(ctx: BridgeTestContext, body: string): Promise<Response> {
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", ctx.nowSec, body);
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-slack-request-timestamp": sig.timestamp,
        "x-slack-signature": sig.signature,
      },
      body,
    }),
    ctx.env,
    ctx.runtime,
  );
}

async function postTelegramStart(
  ctx: BridgeTestContext,
  updateId: number,
  chatId: number,
  name: string,
  nonce: string,
): Promise<Response> {
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-telegram-bot-api-secret-token": ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "",
      },
      body: JSON.stringify({
        update_id: updateId,
        message: {
          message_id: updateId,
          chat: { id: chatId, type: "private", first_name: name },
          from: { id: chatId, username: name.toLowerCase() },
          text: `/start ${nonce}`,
        },
      }),
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("atomic D1 webhook transactions (P1 #1 & P1 #2)", () => {
  it("commits webhook_dedup and pending_webhook_deliveries in one atomic batch and rolls back on mid-batch abort", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acc_atomic", sub: "acc_atomic", nodeId: "node_atomic" });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    await claimChannelBinding(ctx.db, "slack", "T_ATOM", "acc_atomic", "node_atomic", "slack-atom", ctx.nowSec);

    const batches: (readonly string[])[] = [];
    ctx.db.onBatchExecuted = (sqls) => {
      batches.push(sqls);
    };

    // Simulate interruption/crash inside batch right after webhook_dedup INSERT.
    abortNextDelivery(ctx);

    const body1 = JSON.stringify({
      type: "event_callback",
      team_id: "T_ATOM",
      event_id: "Ev_ATOMIC_1",
      event: { type: "message", channel: "C1", ts: "1700000010.000100", user: "U1", text: "atomic check" },
    });
    const first = await postSignedSlack(ctx, body1);
    expect(first.status).toBe(503);
    // Atomic rollback: zero committed rows in either table!
    expect(ctx.db.webhookDedup.size).toBe(0);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);
    expect(batches.length).toBe(0);

    // Provider retry commits both in ONE single atomic D1 batch.
    const retry = await postSignedSlack(ctx, body1);
    expect(retry.status).toBe(200);
    expect(ctx.db.webhookDedup.has("slack:event:Ev_ATOMIC_1")).toBe(true);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);
    expect(batches.length).toBe(1);
    expect(batches[0]?.some((s) => s.includes("INSERT INTO webhook_dedup"))).toBe(true);
    expect(batches[0]?.some((s) => s.includes("INSERT INTO pending_webhook_deliveries"))).toBe(true);

    // Two concurrent identical Slack webhook requests race on strict UNIQUE dedup inside batch:
    // exactly one commits and delivers; the other rolls back atomically and returns duplicate: true.
    const body2 = JSON.stringify({
      type: "event_callback",
      team_id: "T_ATOM",
      event_id: "Ev_ATOMIC_2",
      event: { type: "message", channel: "C1", ts: "1700000011.000100", user: "U1", text: "race" },
    });
    const [r1, r2] = await Promise.all([postSignedSlack(ctx, body2), postSignedSlack(ctx, body2)]);
    expect(r1.status).toBe(200);
    expect(r2.status).toBe(200);
    const j1 = (await r1.json()) as { readonly duplicate?: boolean };
    const j2 = (await r2.json()) as { readonly duplicate?: boolean };
    expect([j1.duplicate === true, j2.duplicate === true].filter(Boolean).length).toBe(1);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(2);
    const ws = ctx.hubs.clientSockets.get("node_atomic")?.[0];
    expect(ws?.receivedFrames.filter((f) => f.type === "inbound_event").length).toBe(2);
  });

  it("enforces single atomic winner for concurrent Telegram /start <nonce> across distinct chats and rolls back mid-batch failures", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acc_tg_race", sub: "acc_tg_race", nodeId: "node_tg_race" });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);

    const startRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: {
          authorization: `Bearer ${tok}`,
          "x-goat-node-id": "node_tg_race",
          "content-type": "application/json",
        },
        body: JSON.stringify({ connectionId: "tg-race-conn", botId: "bot-main" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(startRes.status).toBe(200);
    const { nonce } = (await startRes.json()) as { readonly nonce: string };

    // 1) Mid-batch abort leaves ALL 6 tables completely untouched (including channel_bindings!).
    abortNextDelivery(ctx);

    const abortedResp = await postTelegramStart(ctx, 910001, 111001, "ChatA", nonce);
    expect(abortedResp.status).toBe(503);
    expect(ctx.db.spentNonces.size).toBe(0);
    expect(ctx.db.webhookDedup.size).toBe(0);
    expect(ctx.db.channelBindings.size).toBe(0);
    expect(ctx.db.telegramBoundHandoffs.size).toBe(0);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);
    expect(ctx.db.pendingDeepLinks.has(nonce)).toBe(true);

    // 2) Concurrent /start <same-nonce> from TWO distinct chats: only ONE wins atomically.
    const [resA, resB] = await Promise.all([
      postTelegramStart(ctx, 910001, 111001, "ChatA", nonce),
      postTelegramStart(ctx, 910002, 222002, "ChatB", nonce),
    ]);
    expect(resA.status).toBe(200);
    expect(resB.status).toBe(200);
    type Redemption = { redeemed?: boolean; reason?: string; chatId?: string };
    const bodyA = (await resA.json()) as Redemption;
    const bodyB = (await resB.json()) as Redemption;
    const winners = [bodyA, bodyB].filter((b) => b.redeemed === true);
    const losers = [bodyA, bodyB].filter((b) => b.redeemed === false);
    expect(winners.length).toBe(1);
    expect(losers.length).toBe(1);
    expect(losers[0]?.reason).toBe("nonce_replayed");

    const winningChatId = winners[0]?.chatId ?? "";
    expect(["111001", "222002"]).toContain(winningChatId);
    // Loser left ZERO binding, ZERO handoff, ZERO delivery — and DO never received a losing frame!
    expect(ctx.db.channelBindings.size).toBe(1);
    expect(ctx.db.channelBindings.has(`telegram\u0000${winningChatId}`)).toBe(true);
    expect(ctx.db.telegramBoundHandoffs.size).toBe(1);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);
    expect(ctx.db.pendingDeepLinks.size).toBe(0);

    const ws = ctx.hubs.clientSockets.get("node_tg_race")?.[0];
    const boundFrames = ws?.receivedFrames.filter((f) => f.type === "telegram_deeplink_bound") ?? [];
    expect(boundFrames.length).toBe(1);
    if (boundFrames[0]?.type === "telegram_deeplink_bound") {
      expect(boundFrames[0].chatId).toBe(winningChatId);
    }
  });
});

async function postSignedForm(
  ctx: BridgeTestContext,
  path: "/v1/channels/slack/commands" | "/v1/channels/slack/interactions",
  params: Record<string, string>,
  timestampSec = ctx.nowSec,
): Promise<Response> {
  const body = new URLSearchParams(params).toString();
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", timestampSec, body);
  return handleFetch(
    new Request(`https://channels.trygoat.ai${path}`, {
      method: "POST",
      headers: {
        "content-type": "application/x-www-form-urlencoded",
        "x-slack-request-timestamp": sig.timestamp,
        "x-slack-signature": sig.signature,
      },
      body,
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("Slack slash commands (/v1/channels/slack/commands & interactions fallback)", () => {
  it("verifies signature, forwards /new to bound host without leaking response_url or api_app_id, dedups, and returns 200 ephemeral", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_cmd", sub: "acct_cmd", nodeId: "node_cmd" });
    await claimChannelBinding(ctx.db, "slack", "T_CMD_1", "acct_cmd", "node_cmd", "slack-T_CMD_1", ctx.nowSec);

    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_cmd")?.[0];

    // Invalid signature -> 401
    const badSig = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/commands", {
        method: "POST",
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          "x-slack-request-timestamp": String(ctx.nowSec),
          "x-slack-signature": "v0=deadbeef",
        },
        body: "command=%2Fnew&team_id=T_CMD_1&channel_id=C_GEN&user_id=U_1",
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(badSig.status).toBe(401);

    // Valid /new <prompt> on /v1/channels/slack/commands -> 200 ephemeral + forwarded WS frame
    const secretResponseUrl = "https://hooks.slack.com/commands/T_CMD_1/999/SECRET_CAPABILITY_TOKEN";
    const command = { team_id: "T_CMD_1", channel_id: "C_GEN", user_id: "U_1", command: "/new" };
    const res1 = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      token: "legacy-verification-token-secret",
      user_name: "jun",
      text: "summarize Q4 roadmap",
      api_app_id: "A_GOAT_APP",
      trigger_id: "trig-1001",
      response_url: secretResponseUrl,
    });
    expect(res1.status).toBe(200);
    const body1 = (await res1.json()) as { response_type?: string; text?: string };
    expect(body1.response_type).toBe("ephemeral");
    expect(body1.text).toContain("/new");

    const frames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(frames.length).toBe(1);
    const rawFrames = JSON.stringify(frames);
    expect(rawFrames).not.toContain("SECRET_CAPABILITY_TOKEN");
    expect(rawFrames).not.toContain("legacy-verification-token-secret");
    expect(rawFrames).not.toContain("A_GOAT_APP");
    if (frames[0]?.type === "inbound_event") {
      expect(frames[0].event.platform).toBe("slack");
      expect(frames[0].event.kind).toBe("slash_command");
      expect(frames[0].event.externalScopeId).toBe("T_CMD_1");
      expect(frames[0].event.connectionId).toBe("slack-T_CMD_1");
      expect(frames[0].event.channelId).toBe("C_GEN");
      expect(frames[0].event.senderId).toBe("U_1");
      expect(frames[0].event.text).toBe("/new summarize Q4 roadmap");
      expect(frames[0].event.appId).toBeUndefined();
    }

    // Duplicate trigger_id -> 200 ephemeral, NOT re-delivered
    const dupRes = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      text: "summarize Q4 roadmap",
      trigger_id: "trig-1001",
    });
    expect(dupRes.status).toBe(200);
    expect((ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? []).length).toBe(1);

    // Form-encoded slash command sent to /v1/channels/slack/interactions (no `payload` key) delegates cleanly!
    const interCmd = await postSignedForm(ctx, "/v1/channels/slack/interactions", {
      team_id: "T_CMD_1",
      channel_id: "D_DM1",
      user_id: "U_1",
      command: "/new",
      text: "",
      trigger_id: "trig-1002",
    });
    expect(interCmd.status).toBe(200);
    const interBody = (await interCmd.json()) as { response_type?: string; text?: string };
    expect(interBody.response_type).toBe("ephemeral");
    const framesAfter = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(framesAfter.length).toBe(2);
    if (framesAfter[1]?.type === "inbound_event") {
      expect(framesAfter[1].event.kind).toBe("slash_command");
      expect(framesAfter[1].event.channelId).toBe("D_DM1");
      expect(framesAfter[1].event.text).toBe("/new");
    }

    // Unbound workspace -> immediate 200 ephemeral guidance (never 404/500)
    const unbound = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      team_id: "T_UNBOUND",
      channel_id: "C_X",
      user_id: "U_X",
      trigger_id: "trig-1003",
    });
    expect(unbound.status).toBe(200);
    const unboundBody = (await unbound.json()) as { response_type?: string; text?: string };
    expect(unboundBody.response_type).toBe("ephemeral");
    expect(unboundBody.text).toContain("Settings > Channels > Slack");

    // Missing trigger_id uses hashed fallback dedup without leaking response_url
    const noTrigger = { ...command, text: "no-trig", response_url: secretResponseUrl };
    for (let attempt = 0; attempt < 2; attempt++) {
      expect((await postSignedForm(ctx, "/v1/channels/slack/commands", noTrigger)).status).toBe(200);
    }
    const allFrames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(allFrames.length).toBe(3);
    expect(JSON.stringify(allFrames[2])).not.toContain("SECRET_CAPABILITY_TOKEN");

    // Invalid command -> 400; missing channel_id -> 200 ephemeral guidance
    const badCmd = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      command: "new",
      trigger_id: "trig-bad-cmd",
    });
    expect(badCmd.status).toBe(400);

    const missingChan = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      channel_id: "",
      trigger_id: "trig-no-ch",
    });
    expect(missingChan.status).toBe(200);
    expect(((await missingChan.json()) as { text?: string }).text).toContain("Missing Slack");

    // Offline host queues delivery in D1 and returns 200 ephemeral queued reply
    await claimChannelBinding(ctx.db, "slack", "T_OFF_1", "acct_cmd", "node_offline", "slack-T_OFF_1", ctx.nowSec);
    const offRes = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      ...command,
      team_id: "T_OFF_1",
      channel_id: "C_OFF",
      text: "later",
      trigger_id: "trig-off-1",
    });
    expect(offRes.status).toBe(200);
    expect(((await offRes.json()) as { text?: string }).text).toContain("host offline");
  });

  it("filters unsupported event types, bot posts, and non-file_share subtypes while forwarding eventType, channelType, and clientMsgId", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_ev", sub: "acct_ev", nodeId: "node_ev" });
    await claimChannelBinding(ctx.db, "slack", "T_EV_1", "acct_ev", "node_ev", "slack-T_EV_1", ctx.nowSec);
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_ev")?.[0];

    const postEv = (event_id: string, event: object) =>
      postSignedSlack(ctx, JSON.stringify({ type: "event_callback", team_id: "T_EV_1", event_id, event }));

    for (const [id, event] of [
      ["Ev_BOT_1", { type: "message", subtype: "bot_message", bot_id: "B_1", channel: "C_1", text: "echo", ts: "1.1" }],
      ["Ev_EDIT_1", { type: "message", subtype: "message_changed", hidden: true, channel: "C_1", ts: "1.2" }],
      ["Ev_HOME_1", { type: "app_home_opened", channel: "D_1", user: "U_UNLINKED", tab: "messages" }],
    ] as const) {
      const response = await postEv(id, event);
      expect(response.status).toBe(200);
      expect((await response.json() as { ignored?: boolean }).ignored).toBe(true);
    }

    // app_mention & file_share forward eventType, channelType, and clientMsgId
    const mentionRes = await postEv("Ev_MENTION_1", {
      type: "app_mention",
      channel: "C_1",
      channel_type: "channel",
      user: "U_HUMAN",
      client_msg_id: "cmsg-1",
      text: "<@U_BOT> hello",
      ts: "1.3",
    });
    expect(mentionRes.status).toBe(200);
    const fileShareRes = await postEv("Ev_FILE_1", {
      type: "message",
      subtype: "file_share",
      channel: "D_1",
      channel_type: "im",
      user: "U_HUMAN",
      bot_profile: null,
      client_msg_id: "cmsg-2",
      text: "see file",
      ts: "1.4",
    });
    expect(fileShareRes.status).toBe(200);
    const delivered = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(delivered.length).toBe(2);
    if (delivered[0]?.type === "inbound_event") {
      expect(delivered[0].event.eventType).toBe("app_mention");
      expect(delivered[0].event.channelType).toBe("channel");
      expect(delivered[0].event.clientMsgId).toBe("cmsg-1");
    }
    if (delivered[1]?.type === "inbound_event") {
      expect(delivered[1].event.eventType).toBe("message");
      expect(delivered[1].event.channelType).toBe("im");
      expect(delivered[1].event.clientMsgId).toBe("cmsg-2");
    }
  });
});

async function postAuthedJson(
  ctx: BridgeTestContext,
  path: string,
  token: string,
  payload: unknown,
): Promise<Response> {
  return handleFetch(
    new Request(`https://channels.trygoat.ai${path}`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
      },
      body: JSON.stringify(payload),
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("Managed Discord interactions webhook & outbound relay", () => {
  it("extracts Discord slash command arguments recursively, handles components/autocomplete/ephemeral /link, routes Bot DMs via user:<id>, rejects Group DMs and unbound scopes ephemerally, and relays interaction webhooks without Bot token", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_dm", sub: "acct_dm", nodeId: "node_dm" });
    await claimChannelBinding(ctx.db, "discord", "G_DM_1", "acct_dm", "node_dm", "discord-oauth", ctx.nowSec);
    await claimChannelBinding(ctx.db, "discord", "user:U_OWNER_1", "acct_dm", "node_dm", "discord-oauth", ctx.nowSec);

    await connectHostWs(ctx, tok);
    const ws = ctx.hubs.clientSockets.get("node_dm")?.[0];

    const postDiscord = async (payload: unknown): Promise<Response> => {
      const body = JSON.stringify(payload);
      const sig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec, body);
      return handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
          method: "POST",
          headers: {
            "x-signature-ed25519": sig.signature,
            "x-signature-timestamp": sig.timestamp,
          },
          body,
        }),
        ctx.env,
        ctx.runtime,
      );
    };

    // Autocomplete (type 4) -> { type: 8, data: { choices: [] } }
    const autoRes = await postDiscord({ id: "INT_AUTO", type: 4, data: { name: "goat" } });
    expect(autoRes.status).toBe(200);
    expect(await autoRes.json()).toEqual({ type: 8, data: { choices: [] } });

    // Guild slash command with prompt option preserves full arguments
    const owner = { id: "U_OWNER_1", username: "jun" };
    const guild = { guild_id: "G_DM_1", channel_id: "CH_1", member: { user: owner } };
    const goatRes = await postDiscord({
      id: "INT_GOAT_1",
      type: 2,
      ...guild,
      channel: { id: "CH_1", type: 0, name: "ops" },
      application_id: "discord-client-id-123",
      token: "inter-tok-0123456789abcdef",
      data: {
        name: "goat",
        options: [
          { name: "prompt", type: 3, value: "summarize PR 5863" },
          { name: "attachment", type: 11, value: "999888777" },
        ],
      },
    });
    expect(goatRes.status).toBe(200);
    expect(await goatRes.json()).toEqual({ type: 5 });

    // Guild /link command defers ephemerally (flags: 64) AND preserves code (even on dedup hit)
    const linkPayload = {
      id: "INT_LINK_1",
      type: 2,
      ...guild,
      application_id: "discord-client-id-123",
      token: "inter-tok-link-0123456789",
      data: {
        name: "link",
        options: [{ name: "code", type: 3, value: "ABCD1234EFGH" }],
      },
    };
    for (let attempt = 0; attempt < 2; attempt++) {
      const response = await postDiscord(linkPayload);
      expect(response.status).toBe(200);
      expect(await response.json()).toEqual({ type: 5, data: { flags: 64 } });
    }

    // Bot DM slash command (guild_id absent, context=1, channel.type=1) routes via user:U_OWNER_1
    const dmRes = await postDiscord({
      id: "INT_DM_1",
      type: 2,
      context: 1,
      channel_id: "DM_CH_1",
      channel: { id: "DM_CH_1", type: 1 },
      application_id: "discord-client-id-123",
      token: "inter-tok-dm-0123456789ab",
      data: {
        name: "new",
        options: [{ name: "prompt", type: 3, value: "hello from DM" }],
      },
      user: owner,
    });
    expect(dmRes.status).toBe(200);
    expect(await dmRes.json()).toEqual({ type: 5 });

    for (const { prompt, ...scope } of [
      {
        id: "INT_GDM_1", context: 2, channel_id: "GDM_CH_1", channel: { id: "GDM_CH_1", type: 3 },
        token: "inter-tok-gdm-0123456789a", prompt: "secret", user: owner,
      },
      {
        id: "INT_GDM_TYPE0", channel_id: "CH_ZERO", channel: { id: "CH_ZERO", type: 0 },
        token: "inter-tok-gdm0-0123456789", prompt: "nope", user: owner,
      },
      {
        id: "INT_UNBOUND_1", guild_id: "G_UNKNOWN", channel_id: "CH_UNKNOWN",
        token: "inter-tok-unb-0123456789a", prompt: "hi", member: { user: { id: "U_STRANGER", username: "stranger" } },
      },
    ]) {
      const refusal = await postDiscord({
        ...scope, type: 2, application_id: "discord-client-id-123",
        data: { name: "goat", options: [{ name: "prompt", type: 3, value: prompt }] },
      });
      expect(refusal.status).toBe(200);
      const reply = (await refusal.json()) as { type: number; data?: { flags?: number } };
      expect(reply.type).toBe(4);
      expect(reply.data?.flags).toBe(64);
    }

    // Component interaction (type 3) extracts custom_id + values
    const compRes = await postDiscord({
      id: "INT_COMP_1",
      type: 3,
      ...guild,
      application_id: "discord-client-id-123",
      token: "inter-tok-comp-0123456789",
      data: { custom_id: "approve:req_1", values: ["allow"] },
    });
    expect(compRes.status).toBe(200);
    expect(await compRes.json()).toEqual({ type: 6 });

    const inbound = (ws?.receivedFrames ?? [])
      .filter((f): f is Extract<typeof f, { type: "inbound_event" }> => f.type === "inbound_event")
      .map((f) => f.event);
    expect(inbound.map((e) => e.text)).toEqual([
      "/goat summarize PR 5863",
      "/link ABCD1234EFGH",
      "/new hello from DM",
      "approve:req_1 allow",
    ]);
    // The room name goes along where Discord sends one; a DM has none.
    expect(inbound[0]?.channelName).toBe("ops");
    expect(inbound[2]?.channelName).toBeUndefined();
    expect(inbound[2]?.isDirectMessage).toBe(true);
    expect(inbound[2]?.guildId).toBeUndefined();
    expect(inbound[2]?.externalScopeId).toBe("user:U_OWNER_1");

    // Outbound interaction edit_interaction_original & send_interaction_followup omit Bot auth header, pin DISCORD_CLIENT_ID, and scrub tokens on error
    const seenCalls: Array<{ url: string; method: string; auth: string | null; body: string }> = [];
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      seenCalls.push({
        url,
        method: init?.method ?? "GET",
        auth: new Headers(init?.headers).get("authorization"),
        body: String(init?.body ?? ""),
      });
      if (url.includes("secret-err-token-12345678")) {
        return new Response(
          JSON.stringify({ message: "bad webhook secret-err-token-12345678" }),
          { status: 404 },
        );
      }
      return new Response(JSON.stringify({ id: "MSG_ORIG_1" }), { status: 200 });
    });

    const editOrig = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      externalScopeId: "user:U_OWNER_1",
      applicationId: "discord-client-id-123",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "Hello from GOAT!",
    });
    expect(editOrig.status).toBe(200);
    expect(seenCalls[0]?.url).toBe(
      "https://discord.com/api/v10/webhooks/discord-client-id-123/inter-tok-dm-0123456789ab/messages/@original",
    );
    expect(seenCalls[0]?.method).toBe("PATCH");
    expect(seenCalls[0]?.auth).toBeNull();

    const followup = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "send_interaction_followup",
      guildId: "G_DM_1",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "Second chunk",
      ephemeral: true,
    });
    expect(followup.status).toBe(200);
    expect(seenCalls[1]?.url).toBe(
      "https://discord.com/api/v10/webhooks/discord-client-id-123/inter-tok-dm-0123456789ab",
    );
    expect(seenCalls[1]?.method).toBe("POST");
    expect(seenCalls[1]?.auth).toBeNull();
    expect(JSON.parse(seenCalls[1]?.body ?? "{}").flags).toBe(64);

    // Mismatched applicationId rejected 400
    const badApp = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      guildId: "G_DM_1",
      applicationId: "EVIL_APP_ID",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "nope",
    });
    expect(badApp.status).toBe(400);

    // Non-interaction send_message rejects user:* scope BEFORE channel lookup oracle
    const userScopeSend = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "send_message",
      guildId: "user:U_OWNER_1",
      channelId: "CH_OTHER",
      content: "oracle",
    });
    expect(userScopeSend.status).toBe(400);

    // Upstream error scrubs interactionToken completely
    const scrubbedErr = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      guildId: "G_DM_1",
      interactionToken: "secret-err-token-12345678",
      content: "boom",
    });
    expect(scrubbedErr.status).toBe(404);
    const scrubbedJson = (await scrubbedErr.json()) as { detail: string };
    expect(scrubbedJson.detail).not.toContain("secret-err-token-12345678");
    expect(scrubbedJson.detail).toContain("[REDACTED]");

    // Nested subcommand group + subcommand + non-string options, modal submit (Action Row + Label type 18), and unknown interaction type 400
    const nestedRes = await postDiscord({
      id: "INT_NESTED_1",
      type: 2,
      ...guild,
      application_id: "discord-client-id-123",
      token: "inter-tok-nest-0123456789",
      data: {
        name: "goat",
        options: [
          {
            type: 2,
            name: "thread",
            options: [
              {
                type: 1,
                name: "ask",
                options: [
                  { type: 3, name: "prompt", value: "check build" },
                  { type: 4, name: "limit", value: 5 },
                  { type: 5, name: "verbose", value: true },
                ],
              },
            ],
          },
        ],
      },
    });
    expect(nestedRes.status).toBe(200);

    const modalRes = await postDiscord({
      id: "INT_MODAL_1",
      type: 5,
      ...guild,
      application_id: "discord-client-id-123",
      token: "inter-tok-modal-012345678",
      data: {
        custom_id: "feedback_modal",
        components: [
          { type: 1, components: [{ type: 4, value: "line one" }] },
          { type: 18, component: { type: 4, value: "line two" } },
        ],
      },
    });
    expect(modalRes.status).toBe(200);

    const unknownRes = await postDiscord({ id: "INT_BAD_TYPE", type: 99 });
    expect(unknownRes.status).toBe(400);

    const extraTexts = (ws?.receivedFrames ?? [])
      .filter((f): f is Extract<typeof f, { type: "inbound_event" }> => f.type === "inbound_event")
      .slice(-2)
      .map((f) => f.event.text);
    expect(extraTexts).toEqual([
      "/goat thread ask check build 5 true",
      "feedback_modal line one line two",
    ]);
  });
});

it("relays Discord DM refusals and rounded retry delays on both outbound paths", async () => {
  const ctx = await createBridgeTestContext();
  const tok = await ctx.mintHostToken({ accountId: "acct_d", sub: "acct_d", nodeId: "node_d" });
  await claimChannelBinding(ctx.db, "discord", "G_OWNED", "acct_d", "node_d", "conn_d", ctx.nowSec);
  await connectHostWs(ctx, tok);
  ctx.setFetchMock(async (input) => {
    if (String(input).endsWith("/channels/CH_OWNED")) {
      return Response.json({ id: "CH_OWNED", guild_id: "G_OWNED", type: 0 });
    }
    return Response.json({ code: 40003, retry_after: 7.25 }, { status: 400 });
  });
  for (const target of [
    { guildId: "G_OWNED", channelId: "CH_OWNED" },
    { action: "send_interaction_followup", externalScopeId: "G_OWNED", interactionToken: "interaction-fixture-01" },
  ]) {
    const res = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, { ...target, content: "hello" });
    expect(res.status).toBe(400);
    expect(await res.json()).toMatchObject({
      error: "discord_upstream_error", upstreamCode: 40003, retryAfterSecs: 8,
    });
  }
});
