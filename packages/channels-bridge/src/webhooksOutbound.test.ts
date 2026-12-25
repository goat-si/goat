import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import { MAX_WEBHOOK_BODY_BYTES } from "./types.ts";
import {
  createBridgeTestContext,
  signDiscordInteraction,
  signSlackRequest,
  waitForCondition,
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

async function postSignedSlackEvent(
  ctx: BridgeTestContext,
  body: string,
  timestampSec = ctx.nowSec,
): Promise<Response> {
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", timestampSec, body);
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

describe("Pre-parse webhook cryptographic verification & 0 B egress outbound relay", () => {
  it("verifies Slack HMAC-SHA256, rejects stale/invalid/oversized payloads, dedups, relays metadata only, and auto-unbinds on app_uninstalled", async () => {
    const ctx = await createBridgeTestContext();
    const secret = ctx.env.SLACK_SIGNING_SECRET ?? "";
    const tok = await ctx.mintHostToken({ accountId: "acct_s", sub: "acct_s", nodeId: "node_s" });
    await claimChannelBinding(ctx.db, "slack", "T_100", "acct_s", "node_s", "conn_s", ctx.nowSec);

    // Connect host WS
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_s")?.[0];

    // 1. url_verification
    const challengeBody = JSON.stringify({ type: "url_verification", challenge: "chal-xyz" });
    const chalSig = await signSlackRequest(secret, ctx.nowSec, challengeBody);
    const chalRes = await postSignedSlackEvent(ctx, challengeBody);
    expect(chalRes.status).toBe(200);
    expect((await chalRes.json() as { challenge: string }).challenge).toBe("chal-xyz");

    // 2. Invalid sig -> 401, stale timestamp (> 300s) -> 401, > 512 KiB -> 413
    const badSigRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": chalSig.timestamp,
          "x-slack-signature": "v0=deadbeef",
        },
        body: challengeBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(badSigRes.status).toBe(401);

    const staleRes = await postSignedSlackEvent(ctx, challengeBody, ctx.nowSec - 301);
    expect(staleRes.status).toBe(401);

    const oversized = "x".repeat(MAX_WEBHOOK_BODY_BYTES + 10);
    const overRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: oversized,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(overRes.status).toBe(413);

    // 3. Valid message with file metadata forwarded once; duplicate event_id ignored
    const msgBody = JSON.stringify({
      type: "event_callback",
      team_id: "T_100",
      event_id: "Ev_001",
      event: {
        type: "message",
        channel: "C_1",
        user: "U_1",
        text: "check attachment",
        ts: "1700000000.000100",
        files: [
          {
            id: "F_1",
            name: "spec.pdf",
            mimetype: "application/pdf",
            size: 1024,
            url_private_download: "https://files.slack.com/files-pri/T_100-F_1/download/spec.pdf",
          },
        ],
      },
    });
    const msgRes1 = await postSignedSlackEvent(ctx, msgBody);
    expect(msgRes1.status).toBe(200);
    const inboundFrames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(inboundFrames.length).toBe(1);
    if (inboundFrames[0]?.type === "inbound_event") {
      expect(inboundFrames[0].deliveryId.length).toBeGreaterThan(0);
      expect(inboundFrames[0].event.attachments[0]?.fileName).toBe("spec.pdf");
    }

    const msgRes2 = await postSignedSlackEvent(ctx, msgBody);
    expect((await msgRes2.json() as { duplicate?: boolean }).duplicate).toBe(true);
    expect((ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? []).length).toBe(1);

    // 4. app_uninstalled automatically releases binding
    const uninstBody = JSON.stringify({
      type: "event_callback",
      team_id: "T_100",
      event_id: "Ev_UNINST",
      event: { type: "app_uninstalled" },
    });
    const uninstRes = await postSignedSlackEvent(ctx, uninstBody);
    expect((await uninstRes.json() as { unbound?: boolean }).unbound).toBe(true);
    expect(ctx.db.channelBindings.get("slack\u0000T_100")?.status).toBe("revoked");
  });

  it("verifies Discord Ed25519 interactions, handles PING, caches channel->guild, forwards ephemeral interactionToken, and blocks cross-guild injection (403) + binary egress (422)", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_d", sub: "acct_d", nodeId: "node_d" });
    await claimChannelBinding(ctx.db, "discord", "G_OWNED", "acct_d", "node_d", "conn_d", ctx.nowSec);

    await connectHostWs(ctx, tok);
    const ws = ctx.hubs.clientSockets.get("node_d")?.[0];

    // 1. PING type 1 -> { type: 1 }
    const pingBody = JSON.stringify({ type: 1 });
    const pingSig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec, pingBody);
    const pingRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
        method: "POST",
        headers: {
          "x-signature-ed25519": pingSig.signature,
          "x-signature-timestamp": pingSig.timestamp,
        },
        body: pingBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(pingRes.status).toBe(200);
    expect((await pingRes.json() as { type: number }).type).toBe(1);

    // Invalid signature & stale timestamp rejected 401
    expect(
      (
        await handleFetch(
          new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
            method: "POST",
            headers: { "x-signature-ed25519": "00".repeat(64), "x-signature-timestamp": pingSig.timestamp },
            body: pingBody,
          }),
          ctx.env,
          ctx.runtime,
        )
      ).status,
    ).toBe(401);

    const staleDiscSig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec - 350, pingBody);
    expect(
      (
        await handleFetch(
          new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
            method: "POST",
            headers: { "x-signature-ed25519": staleDiscSig.signature, "x-signature-timestamp": staleDiscSig.timestamp },
            body: pingBody,
          }),
          ctx.env,
          ctx.runtime,
        )
      ).status,
    ).toBe(401);

    // 2. Slash interaction caches (CH_OWNED, G_OWNED) and forwards ephemeral interactionToken (never bot token!)
    const interBody = JSON.stringify({
      id: "INT_1",
      type: 2,
      guild_id: "G_OWNED",
      channel_id: "CH_OWNED",
      application_id: "APP_1",
      token: "ephemeral-interaction-token-15m",
      data: { name: "ask" },
      member: { user: { id: "U_D1", username: "jun" } },
    });
    const interSig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec, interBody);
    const interRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
        method: "POST",
        headers: { "x-signature-ed25519": interSig.signature, "x-signature-timestamp": interSig.timestamp },
        body: interBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(interRes.status).toBe(200);
    expect(ctx.db.discordChannelGuilds.get("CH_OWNED")?.guild_id).toBe("G_OWNED");

    const deliveredText = JSON.stringify(ws?.receivedFrames ?? []);
    expect(deliveredText).toContain("ephemeral-interaction-token-15m");
    expect(deliveredText).not.toContain(ctx.env.DISCORD_BOT_TOKEN ?? "");

    // 3. Outbound send: cache hit succeeds, cross-guild channel injection (cache miss lookup) fails 403!
    ctx.setFetchMock(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://discord.com/api/v10/channels/CH_OTHER_GUILD") {
        return new Response(JSON.stringify({ id: "CH_OTHER_GUILD", guild_id: "G_VICTIM", type: 0 }), { status: 200 });
      }
      if (url === "https://discord.com/api/v10/channels/CH_OWNED/messages") {
        return new Response(JSON.stringify({ id: "MSG_99" }), { status: 200 });
      }
      return new Response("", { status: 418 });
    });

    const okSend = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      guildId: "G_OWNED",
      channelId: "CH_OWNED",
      content: "hello",
    });
    expect(okSend.status).toBe(200);

    // Cross-guild injection -> 403 channel_guild_mismatch
    const crossGuild = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      guildId: "G_OWNED",
      channelId: "CH_OTHER_GUILD",
      content: "pwn",
    });
    expect(crossGuild.status).toBe(403);
    expect((await crossGuild.json() as { error: string }).error).toBe("channel_guild_mismatch");

    // 0 B file egress: binary file payload rejected 422
    const binSend = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      guildId: "G_OWNED",
      channelId: "CH_OWNED",
      content: "hi",
      fileBase64: "AAAA",
    });
    expect(binSend.status).toBe(422);
    expect((await binSend.json() as { error: string }).error).toBe("unsupported_managed_outbound_attachment");
  });

  it("verifies Telegram secret token, redeems /start <nonce> atomically, emits metadata only with ZERO token leak, and enforces 0 B egress on outbound", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_t", sub: "acct_t", nodeId: "node_t" });

    await connectHostWs(ctx, tok);
    const ws = ctx.hubs.clientSockets.get("node_t")?.[0];

    // Wrong secret token -> 401
    expect((await postTelegramWebhook(ctx, { update_id: 1 }, "wrong-secret")).status).toBe(401);

    // Generate signed deep-link nonce
    const startRes = await postAuthedJson(ctx, "/v1/channels/telegram/deeplink/start", tok, {
      connectionId: "tg-1",
      botId: "main",
    });
    const { nonce } = (await startRes.json()) as { nonce: string };

    // Redeem /start <nonce> via verified Telegram webhook (chat_id derived solely from update!)
    const redeemUpdate = await postTelegramWebhook(ctx, {
      update_id: 100,
      message: {
        message_id: 1,
        chat: { id: 987654321, type: "private" },
        from: { id: 987654321, username: "alice" },
        text: `/start ${nonce}`,
      },
    });
    expect(redeemUpdate.status).toBe(200);
    expect((await redeemUpdate.json() as { redeemed: boolean; chatId: string }).chatId).toBe("987654321");

    // Replaying /start <nonce> in a new update_id fails redemption
    const replayStart = await postTelegramWebhook(ctx, {
      update_id: 101,
      message: {
        message_id: 2,
        chat: { id: 555555, type: "private" },
        text: `/start ${nonce}`,
      },
    });
    expect((await replayStart.json() as { redeemed: boolean }).redeemed).toBe(false);

    // Inbound document forwards metadata ONLY (fileId, fileName, mimeType, sizeBytes) — NEVER bot token or file/bot URL!
    const docUpdate = await postTelegramWebhook(ctx, {
      update_id: 102,
      message: {
        message_id: 3,
        chat: { id: 987654321, type: "private" },
        from: { id: 987654321, username: "alice" },
        caption: "here is a file",
        document: {
          file_id: "BQACAgIAAxkBAA",
          file_name: "report.pdf",
          mime_type: "application/pdf",
          file_size: 4096,
        },
      },
    });
    expect(docUpdate.status).toBe(200);

    const allWsJson = JSON.stringify(ws?.receivedFrames ?? []);
    expect(allWsJson).toContain("BQACAgIAAxkBAA");
    expect(allWsJson).toContain("report.pdf");
    expect(allWsJson).toContain("managedDownloadUnsupported");
    expect(allWsJson).not.toContain(ctx.env.TELEGRAM_BOT_TOKEN ?? "");
    expect(allWsJson).not.toContain("file/bot");

    // Outbound sendMessage pins chat_id and blocks file methods/payloads (0 B file egress!)
    let sentUpstreamPayload = "";
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.includes("/sendMessage")) {
        sentUpstreamPayload = String(init?.body ?? "");
        return new Response(JSON.stringify({ ok: true, result: { message_id: 55 } }), { status: 200 });
      }
      return new Response("", { status: 418 });
    });

    const sendOk = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "987654321",
      method: "sendMessage",
      payload: { chat_id: "999999999", text: "hi" },
    });
    expect(sendOk.status).toBe(200);
    // chat_id pinned to owned 987654321, ignoring spoofed 999999999 inside payload!
    expect(JSON.parse(sentUpstreamPayload).chat_id).toBe("987654321");

    // Unowned chat -> 403 scope_not_owned
    const unownedSend = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "77777777",
      method: "sendMessage",
      payload: { text: "pwn" },
    });
    expect(unownedSend.status).toBe(403);

    // sendDocument & binary fields -> 422 unsupported_managed_outbound_attachment
    const docSend = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "987654321",
      method: "sendDocument",
      payload: { document: "abc" },
    });
    expect(docSend.status).toBe(422);
    expect((await docSend.json() as { error: string }).error).toBe("unsupported_managed_outbound_attachment");

    // Cross-account /start <nonce> cannot hijack chat 987654321 already owned by acct_t
    const tokAttacker = await ctx.mintHostToken({ accountId: "acct_attacker", sub: "acct_attacker", nodeId: "node_att" });
    const attStart = await postAuthedJson(ctx, "/v1/channels/telegram/deeplink/start", tokAttacker, {
      connectionId: "tg-att",
    });
    const { nonce: attNonce } = (await attStart.json()) as { nonce: string };
    const hijackRes = await postTelegramWebhook(ctx, {
      update_id: 200,
      message: {
        message_id: 10,
        chat: { id: 987654321, type: "private" },
        text: `/start ${attNonce}`,
      },
    });
    expect(hijackRes.status).toBe(409);
    expect((await hijackRes.json() as { error: string }).error).toBe("scope_already_bound");
    expect(ctx.db.channelBindings.get("telegram\u0000987654321")?.account_id).toBe("acct_t");
  });

  it("queues inbound webhooks in pending_webhook_deliveries while host is offline and drains them in order upon reconnect", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_offline",
      sub: "acct_offline",
      nodeId: "node_offline",
    });

    await claimChannelBinding(ctx.db, "slack", "T_OFF", "acct_offline", "node_offline", "conn_s", ctx.nowSec);
    await claimChannelBinding(ctx.db, "telegram", "445566", "acct_offline", "node_offline", "conn_t", ctx.nowSec);

    // Host is offline: send two Slack events + one Telegram message while no WS is connected.
    const slackBody1 = JSON.stringify({
      type: "event_callback",
      team_id: "T_OFF",
      event_id: "Ev_OFF_1",
      event: {
        type: "message",
        channel: "C_OFF",
        user: "U_1",
        text: "first offline msg",
        ts: "1700000001.000100",
        files: [
          {
            id: "F_OFF_1",
            name: "offline.txt",
            mimetype: "text/plain",
            size: 128,
            url_private_download: "https://files.slack.com/files-pri/T_OFF-F_OFF_1/download/offline.txt",
          },
        ],
      },
    });
    const res1 = await postSignedSlackEvent(ctx, slackBody1);
    expect(res1.status).toBe(200);
    expect(await res1.json()).toEqual({ ok: true, delivered: false, queued: true });

    ctx.nowSec += 2;
    const tgRes = await postTelegramWebhook(ctx, {
      update_id: 9001,
      message: {
        message_id: 11,
        chat: { id: 445566, type: "private" },
        from: { id: 445566, username: "bob" },
        text: "second offline msg",
      },
    });
    expect(tgRes.status).toBe(200);
    expect(await tgRes.json()).toEqual({ ok: true, delivered: false, queued: true });

    // Seed an already-expired delivery for the same node to verify expired rows are skipped.
    ctx.db.pendingWebhookDeliveries.set("expired-delivery", {
      delivery_id: "expired-delivery",
      node_id: "node_offline",
      platform: "slack",
      payload_json: JSON.stringify({
        type: "inbound_event",
        event: {
          platform: "slack",
          kind: "message",
          externalScopeId: "T_OFF",
          connectionId: "conn_s",
          dedupKey: "slack:event:Ev_EXPIRED",
          text: "should never be delivered",
          attachments: [],
          receivedAt: ctx.nowSec - 100_000,
        },
      }),
      created_at: ctx.nowSec - 100_000,
      expires_at: ctx.nowSec - 1,
      account_id: "acct_offline",
      seq: 0,
    });

    expect(ctx.db.pendingWebhookDeliveries.size).toBe(3);

    // Host reconnects and passes auth + revocation fence -> drains unexpired deliveries in order and deletes them.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_offline")?.[0];
    expect(ws).toBeDefined();
    expect(ws?.receivedFrames[0]?.type).toBe("connected");

    const drained = (ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(drained.length).toBe(2);
    const ackIds: string[] = [];
    if (drained[0]?.type === "inbound_event" && drained[1]?.type === "inbound_event") {
      expect(drained[0].deliveryId.length).toBeGreaterThan(0);
      expect(drained[1].deliveryId.length).toBeGreaterThan(0);
      expect(drained[0].event.text).toBe("first offline msg");
      expect(drained[0].event.attachments[0]?.fileName).toBe("offline.txt");
      expect(drained[1].event.text).toBe("second offline msg");
      expect(drained[1].event.platform).toBe("telegram");
      ackIds.push(drained[0].deliveryId, drained[1].deliveryId);
    }

    // Rows remain in D1 until the host explicitly sends delivery_ack.
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(3);
    for (const deliveryId of ackIds) {
      ws?.send(JSON.stringify({ type: "delivery_ack", deliveryId }));
    }
    await waitForCondition(() => ctx.db.pendingWebhookDeliveries.size === 1);

    // Both acknowledged rows were deleted from D1 (only the expired row remains until GC).
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);
    expect(ctx.db.pendingWebhookDeliveries.has("expired-delivery")).toBe(true);
  });

  it("returns 503 delivery_unavailable and releases webhook_dedup when D1 enqueue fails offline so retries succeed after recovery", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_d1_fail",
      sub: "acct_d1_fail",
      nodeId: "node_d1_fail",
    });
    await claimChannelBinding(ctx.db, "slack", "T_D1FAIL", "acct_d1_fail", "node_d1_fail", "conn_d1", ctx.nowSec);

    const body = JSON.stringify({
      type: "event_callback",
      team_id: "T_D1FAIL",
      event_id: "Ev_D1_RETRY_1",
      event: {
        type: "message",
        channel: "C_D1",
        user: "U_D1",
        text: "must survive d1 outage",
        ts: "1700000100.000100",
      },
    });

    // Simulate D1 failure on pending_webhook_deliveries insert while host is offline.
    ctx.db.failQueryPredicate = (sql) => sql.startsWith("INSERT INTO pending_webhook_deliveries ");
    const failedRes = await postSignedSlackEvent(ctx, body);
    expect(failedRes.status).toBe(503);
    expect((await failedRes.json() as { error: string }).error).toBe("delivery_unavailable");
    expect(ctx.db.webhookDedup.has("slack:event:Ev_D1_RETRY_1")).toBe(false);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);

    // D1 recovers -> Slack retries the exact same event_id -> NOT suppressed as duplicate!
    ctx.db.failQueryPredicate = undefined;
    const retryRes = await postSignedSlackEvent(ctx, body);
    expect(retryRes.status).toBe(200);
    expect(await retryRes.json()).toEqual({ ok: true, delivered: false, queued: true });
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);

    // Host connects and receives the retried event.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_d1_fail")?.[0];
    const drained = (ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(drained.length).toBe(1);
    if (drained[0]?.type === "inbound_event") {
      expect(drained[0].event.text).toBe("must survive d1 outage");
      expect(drained[0].deliveryId.length).toBeGreaterThan(0);
    }
  });

  it("returns 202 from /deliver when live ws.send() throws, persists in pending_webhook_deliveries, and delivers on reconnect", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_ws_throw",
      sub: "acct_ws_throw",
      nodeId: "node_ws_throw",
    });
    await claimChannelBinding(ctx.db, "slack", "T_WSTHROW", "acct_ws_throw", "node_ws_throw", "conn_wt", ctx.nowSec);

    // Connect live host WS, then make server-side ws.send() throw on the next frame.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws1 = ctx.hubs.clientSockets.get("node_ws_throw")?.[0];
    expect(ws1?.peer).toBeDefined();
    if (ws1?.peer !== null && ws1?.peer !== undefined) {
      ws1.peer.throwOnSend = true;
    }

    const body = JSON.stringify({
      type: "event_callback",
      team_id: "T_WSTHROW",
      event_id: "Ev_WS_THROW_1",
      event: {
        type: "message",
        channel: "C_WT",
        user: "U_WT",
        text: "recover from send throw",
        ts: "1700000200.000100",
      },
    });
    const webhookRes = await postSignedSlackEvent(ctx, body);
    expect(webhookRes.status).toBe(200);
    expect(await webhookRes.json()).toEqual({ ok: true, delivered: false, queued: true });
    // DO /deliver MUST return 202 (never 200) when ws.send() throws.
    expect(ctx.hubs.deliverStatuses.at(-1)).toBe(202);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);
    expect((ws1?.receivedFrames ?? []).filter((f) => f.type === "inbound_event").length).toBe(0);

    // Host reconnects with a healthy socket and receives the persisted event.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws2 = ctx.hubs.clientSockets.get("node_ws_throw")?.[1];
    const drained = (ws2?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(drained.length).toBe(1);
    if (drained[0]?.type === "inbound_event") {
      expect(drained[0].event.text).toBe("recover from send throw");
      expect(drained[0].deliveryId.length).toBeGreaterThan(0);
    }
  });

  it("redelivers queued frames on reconnect until host sends explicit delivery_ack, then deletes from D1", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_ack",
      sub: "acct_ack",
      nodeId: "node_ack",
    });
    await claimChannelBinding(ctx.db, "slack", "T_ACK", "acct_ack", "node_ack", "conn_ack", ctx.nowSec);

    // Queue an event while host is offline.
    const body = JSON.stringify({
      type: "event_callback",
      team_id: "T_ACK",
      event_id: "Ev_ACK_1",
      event: {
        type: "message",
        channel: "C_ACK",
        user: "U_ACK",
        text: "at-least-once delivery",
        ts: "1700000300.000100",
      },
    });
    expect((await postSignedSlackEvent(ctx, body)).status).toBe(200);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);

    // 1st connect: receives frame with deliveryId, then disconnects BEFORE sending delivery_ack.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws1 = ctx.hubs.clientSockets.get("node_ack")?.[0];
    const firstBatch = (ws1?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(firstBatch.length).toBe(1);
    const firstDeliveryId =
      firstBatch[0]?.type === "inbound_event" ? firstBatch[0].deliveryId : "";
    expect(firstDeliveryId.length).toBeGreaterThan(0);
    expect(ctx.db.pendingWebhookDeliveries.has(firstDeliveryId)).toBe(true);

    // Crash/disconnect before ack -> row MUST remain in D1.
    ws1?.close(1006, "host_crash_before_ack");
    expect(ctx.db.pendingWebhookDeliveries.has(firstDeliveryId)).toBe(true);

    // 2nd connect: same deliveryId is redelivered -> host sends delivery_ack -> row deleted!
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws2 = ctx.hubs.clientSockets.get("node_ack")?.[1];
    const secondBatch = (ws2?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(secondBatch.length).toBe(1);
    if (secondBatch[0]?.type === "inbound_event") {
      expect(secondBatch[0].deliveryId).toBe(firstDeliveryId);
      expect(secondBatch[0].event.text).toBe("at-least-once delivery");
    }
    expect(ctx.db.pendingWebhookDeliveries.has(firstDeliveryId)).toBe(true);

    ws2?.send(JSON.stringify({ type: "delivery_ack", deliveryId: firstDeliveryId }));
    await waitForCondition(() => ctx.db.pendingWebhookDeliveries.size === 0);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);

    // 3rd connect: acknowledged row is NOT redelivered.
    ws2?.close(1000, "clean_shutdown");
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws3 = ctx.hubs.clientSockets.get("node_ack")?.[2];
    expect(ws3?.receivedFrames[0]?.type).toBe("connected");
    expect((ws3?.receivedFrames ?? []).filter((f) => f.type === "inbound_event").length).toBe(0);
  });

  it("persists before live ws.send() so a live host crashing before delivery_ack gets redelivered on reconnect until acked", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_live_crash",
      sub: "acct_live_crash",
      nodeId: "node_live_crash",
    });
    await claimChannelBinding(ctx.db, "slack", "T_LIVE", "acct_live_crash", "node_live_crash", "conn_live", ctx.nowSec);

    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws1 = ctx.hubs.clientSockets.get("node_live_crash")?.[0];

    const body = JSON.stringify({
      type: "event_callback",
      team_id: "T_LIVE",
      event_id: "Ev_LIVE_CRASH_1",
      event: {
        type: "message",
        channel: "C_LIVE",
        user: "U_LIVE",
        text: "must survive live crash",
        ts: "1700000400.000100",
      },
    });
    const res = await postSignedSlackEvent(ctx, body);
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true, delivered: true, queued: false });

    const liveFrames = (ws1?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(liveFrames.length).toBe(1);
    const deliveryId = liveFrames[0]?.type === "inbound_event" ? liveFrames[0].deliveryId : "";
    expect(deliveryId.length).toBeGreaterThan(0);
    // Row MUST already exist in pending_webhook_deliveries even after successful live ws.send()!
    expect(ctx.db.pendingWebhookDeliveries.has(deliveryId)).toBe(true);

    // Live host crashes before sending delivery_ack -> row remains persisted in D1.
    ws1?.close(1006, "live_host_crash");
    expect(ctx.db.pendingWebhookDeliveries.has(deliveryId)).toBe(true);

    // Host reconnects -> exact same deliveryId is redelivered -> deleted only after delivery_ack.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws2 = ctx.hubs.clientSockets.get("node_live_crash")?.[1];
    const replayed = (ws2?.receivedFrames ?? []).filter((f) => f.type === "inbound_event");
    expect(replayed.length).toBe(1);
    if (replayed[0]?.type === "inbound_event") {
      expect(replayed[0].deliveryId).toBe(deliveryId);
      expect(replayed[0].event.text).toBe("must survive live crash");
    }
    expect(ctx.db.pendingWebhookDeliveries.has(deliveryId)).toBe(true);

    ws2?.send(JSON.stringify({ type: "delivery_ack", deliveryId }));
    await waitForCondition(() => ctx.db.pendingWebhookDeliveries.size === 0);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);
  });

  it("redelivers unacked frames on the same live socket via alarm() after >30s and supports immediate delivery_nack retry", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_unstick",
      sub: "acct_unstick",
      nodeId: "node_unstick",
    });
    await claimChannelBinding(ctx.db, "slack", "T_UNSTICK", "acct_unstick", "node_unstick", "conn_u", ctx.nowSec);

    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_unstick")?.[0];
    const hub = ctx.hubs.hubs.get("node_unstick");
    expect(hub).toBeDefined();

    const body = JSON.stringify({
      type: "event_callback",
      team_id: "T_UNSTICK",
      event_id: "Ev_UNSTICK_1",
      event: {
        type: "message",
        channel: "C_U",
        user: "U_U",
        text: "retry on same live socket",
        ts: "1700000500.000100",
      },
    });
    expect((await postSignedSlackEvent(ctx, body)).status).toBe(200);
    const countInbound = (): number =>
      (ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event").length;
    expect(countInbound()).toBe(1);
    const firstFrame = ws?.receivedFrames.find((f) => f.type === "inbound_event");
    const deliveryId = firstFrame?.type === "inbound_event" ? firstFrame.deliveryId : "";
    expect(deliveryId.length).toBeGreaterThan(0);

    // Before 30s: alarm() does NOT duplicate an active in-flight frame.
    ctx.nowSec += 20;
    await hub?.alarm();
    expect(countInbound()).toBe(1);

    // After >30s without ack: alarm() clears stale in-flight entry and redelivers on the SAME live socket!
    ctx.nowSec += 15;
    await hub?.alarm();
    expect(countInbound()).toBe(2);
    const redelivered = (ws?.receivedFrames ?? []).filter((f) => f.type === "inbound_event")[1];
    if (redelivered?.type === "inbound_event") {
      expect(redelivered.deliveryId).toBe(deliveryId);
      expect(redelivered.event.text).toBe("retry on same live socket");
    }

    // delivery_nack immediately clears in-flight tracking so next ping retries without waiting 30s!
    ws?.send(JSON.stringify({ type: "delivery_nack", deliveryId }));
    ws?.send(JSON.stringify({ type: "ping" }));
    await waitForCondition(() => countInbound() === 3);
    expect(countInbound()).toBe(3);

    // Once delivery_ack arrives, row is deleted and future alarms stop redelivering.
    ws?.send(JSON.stringify({ type: "delivery_ack", deliveryId }));
    await waitForCondition(() => ctx.db.pendingWebhookDeliveries.size === 0);
    ctx.nowSec += 40;
    await hub?.alarm();
    expect(countInbound()).toBe(3);
  });

  it("preserves pending_deeplinks and returns 503 when Telegram /start <nonce> fails D1 pending_webhook_deliveries insert so retry succeeds", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({
      accountId: "acct_tg_dur",
      sub: "acct_tg_dur",
      nodeId: "node_tg_dur",
    });

    const startRes = await postAuthedJson(ctx, "/v1/channels/telegram/deeplink/start", tok, {
      connectionId: "tg-durable",
      botId: "main",
    });
    expect(startRes.status).toBe(200);
    const { nonce } = (await startRes.json()) as { nonce: string };
    expect(ctx.db.pendingDeepLinks.has(nonce)).toBe(true);

    const startPayload = {
      update_id: 7001,
      message: {
        message_id: 77,
        chat: { id: 33445566, type: "private", first_name: "Ada" },
        from: { id: 33445566, username: "ada" },
        text: `/start ${nonce}`,
      },
    };

    // Simulate D1 failure on pending_webhook_deliveries insert during /start <nonce>.
    ctx.db.failQueryPredicate = (sql) => sql.startsWith("INSERT INTO pending_webhook_deliveries ");
    const failedRes = await postTelegramWebhook(ctx, startPayload);
    expect(failedRes.status).toBe(503);
    expect((await failedRes.json() as { error: string }).error).toBe("delivery_unavailable");
    // pending_deeplinks MUST still be intact, nonce NOT spent, dedup released, orphan handoff cleaned up.
    expect(ctx.db.pendingDeepLinks.has(nonce)).toBe(true);
    expect(ctx.db.spentNonces.has(`tg-deeplink:${nonce}`)).toBe(false);
    expect(ctx.db.webhookDedup.has("telegram:update:7001")).toBe(false);
    expect(ctx.db.telegramBoundHandoffs.size).toBe(0);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);

    // D1 recovers -> Telegram retries the exact same update_id -> succeeds and persists handoff + delivery!
    ctx.db.failQueryPredicate = undefined;
    const retryRes = await postTelegramWebhook(ctx, startPayload);
    expect(retryRes.status).toBe(200);
    const retryJson = (await retryRes.json()) as {
      ok: boolean;
      redeemed: boolean;
      chatId: string;
      handoffCode: string;
      queued: boolean;
    };
    expect(retryJson.ok).toBe(true);
    expect(retryJson.redeemed).toBe(true);
    expect(retryJson.chatId).toBe("33445566");
    expect(retryJson.queued).toBe(true);
    expect(ctx.db.pendingDeepLinks.has(nonce)).toBe(false);
    expect(ctx.db.spentNonces.has(`tg-deeplink:${nonce}`)).toBe(true);
    expect(ctx.db.telegramBoundHandoffs.has(retryJson.handoffCode)).toBe(true);
    expect(ctx.db.pendingWebhookDeliveries.size).toBe(1);

    // Host connects, receives telegram_deeplink_bound, and acks it.
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_tg_dur")?.[0];
    const boundFrame = ws?.receivedFrames.find((f) => f.type === "telegram_deeplink_bound");
    expect(boundFrame).toBeDefined();
    if (boundFrame?.type === "telegram_deeplink_bound") {
      expect(boundFrame.nonce).toBe(nonce);
      expect(boundFrame.handoffCode).toBe(retryJson.handoffCode);
      expect(boundFrame.chatId).toBe("33445566");
      ws?.send(JSON.stringify({ type: "delivery_ack", deliveryId: boundFrame.deliveryId }));
      await waitForCondition(() => ctx.db.pendingWebhookDeliveries.size === 0);
      expect(ctx.db.pendingWebhookDeliveries.size).toBe(0);
    }
  });

  it("supports Telegram Bot API 9.6 Managed Bots: KeyboardButtonRequestManagedBot, managed_bot webhook, and getManagedBotToken", async () => {
    const ctx = await createBridgeTestContext();

    await claimChannelBinding(ctx.db, "telegram", "778899", "acct_mb", "node_mb", "conn_mb", ctx.nowSec);

    const tok = await ctx.mintHostToken({ accountId: "acct_mb", sub: "acct_mb", nodeId: "node_mb" });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);

    // 1. Outbound sendMessage with KeyboardButtonRequestManagedBot markup via managed_bot_request
    let seenSendBody: Record<string, unknown> | null = null;
    let seenGetTokenBody: Record<string, unknown> | null = null;
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      if (url.endsWith("/sendMessage")) {
        seenSendBody = body;
        return new Response(JSON.stringify({ ok: true, result: { message_id: 901 } }), { status: 200 });
      }
      if (url.endsWith("/getManagedBotToken")) {
        seenGetTokenBody = body;
        if (body["user_id"] === 987654) {
          return new Response(JSON.stringify({ ok: true, result: "987654:MANAGED_SECRET_TOKEN" }), { status: 200 });
        }
        return new Response(
          JSON.stringify({
            ok: false,
            description: `Bad Request: invalid managed bot for ${ctx.env.TELEGRAM_BOT_TOKEN}`,
          }),
          { status: 400 },
        );
      }
      return new Response("not found", { status: 404 });
    });

    const sendRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "778899",
      method: "sendMessage",
      payload: {
        text: "Create your bot:",
        managed_bot_request: {
          request_id: 17,
          button_text: "Create My GOAT Bot",
          suggested_name: "My GOAT Bot",
          suggested_username: "my_goat_managed_bot",
        },
      },
    });
    expect(sendRes.status).toBe(200);
    expect(seenSendBody).toMatchObject({
      chat_id: "778899",
      reply_markup: {
        keyboard: [
          [
            {
              text: "Create My GOAT Bot",
              request_managed_bot: {
                request_id: 17,
                suggested_name: "My GOAT Bot",
                suggested_username: "my_goat_managed_bot",
              },
            },
          ],
        ],
      },
    });

    // 2. Inbound Telegram `managed_bot` update delivers normalized `managed_bot_created` event to host
    const mbWebhookRes = await postTelegramWebhook(ctx, {
      update_id: 8801,
      managed_bot: {
        user: { id: 778899, is_bot: false, first_name: "Jun", username: "jun" },
        bot: { id: 987654, is_bot: true, first_name: "My GOAT Bot", username: "my_goat_managed_bot" },
      },
    });
    expect(mbWebhookRes.status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_mb")?.[0];
    const createdFrame = ws?.receivedFrames.find(
      (f) => f.type === "inbound_event" && f.event.kind === "managed_bot_created",
    );
    expect(createdFrame).toBeDefined();
    if (createdFrame?.type === "inbound_event") {
      expect(createdFrame.event.managedBotId).toBe("987654");
      expect(createdFrame.event.managedBotUsername).toBe("my_goat_managed_bot");
    }

    // 3. Outbound getManagedBotToken retrieves token without leaking manager token on error
    const tokRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "778899",
      method: "getManagedBotToken",
      payload: { user_id: 987654 },
    });
    expect(tokRes.status).toBe(200);
    expect(seenGetTokenBody).toEqual({ user_id: 987654 });
    expect(await tokRes.json()).toEqual({ ok: true, botToken: "987654:MANAGED_SECRET_TOKEN" });

    const errRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "778899",
      method: "getManagedBotToken",
      payload: { user_id: 111111 },
    });
    // Unowned managed bot ID 111111 is rejected BEFORE calling Telegram (403 scope_not_owned)
    expect(errRes.status).toBe(403);

    // 4. Cross-account IDOR protection: another authenticated host with its own Telegram chat
    //    cannot call getManagedBotToken for acct_mb's managed bot 987654!
    await claimChannelBinding(ctx.db, "telegram", "554433", "acct_other", "node_other", "conn_other", ctx.nowSec);
    const otherTok = await ctx.mintHostToken({ accountId: "acct_other", sub: "acct_other", nodeId: "node_other" });
    const hijackTokRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", otherTok, {
      chatId: "554433",
      method: "getManagedBotToken",
      payload: { user_id: 987654 },
    });
    expect(hijackTokRes.status).toBe(403);
    expect((await hijackTokRes.json() as { error: string }).error).toBe("scope_not_owned");

    // 5. Upstream Telegram error redacts manager token
    await claimChannelBinding(ctx.db, "telegram", "managed_bot:111111", "acct_mb", "node_mb", "conn_mb", ctx.nowSec);
    const upstreamErrRes = await postAuthedJson(ctx, "/v1/channels/telegram/send", tok, {
      chatId: "778899",
      method: "getManagedBotToken",
      payload: { user_id: 111111 },
    });
    expect(upstreamErrRes.status).toBe(400);
    const errJson = (await upstreamErrRes.json()) as { detail: string };
    expect(errJson.detail).not.toContain(ctx.env.TELEGRAM_BOT_TOKEN ?? "NEVER");
    expect(errJson.detail).toContain("[REDACTED]");
  });
});
