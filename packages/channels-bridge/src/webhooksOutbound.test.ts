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
): Promise<Response> {
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", ctx.nowSec, body);
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
      method: "POST",
      headers: {
        "x-slack-request-timestamp": sig.timestamp,
        "x-slack-signature": sig.signature,
      },
      body,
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
    expect(
      (
        await handleFetch(
          new Request("https://channels.trygoat.ai/v1/host/connect", {
            method: "GET",
            headers: { authorization: `Bearer ${tok}` },
          }),
          ctx.env,
          ctx.runtime,
        )
      ).status,
    ).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_s")?.[0];

    // 1. url_verification
    const challengeBody = JSON.stringify({ type: "url_verification", challenge: "chal-xyz" });
    const chalSig = await signSlackRequest(secret, ctx.nowSec, challengeBody);
    const chalRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-slack-request-timestamp": chalSig.timestamp,
          "x-slack-signature": chalSig.signature,
        },
        body: challengeBody,
      }),
      ctx.env,
      ctx.runtime,
    );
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

    const staleSig = await signSlackRequest(secret, ctx.nowSec - 301, challengeBody);
    const staleRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": staleSig.timestamp,
          "x-slack-signature": staleSig.signature,
        },
        body: challengeBody,
      }),
      ctx.env,
      ctx.runtime,
    );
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
    const msgSig = await signSlackRequest(secret, ctx.nowSec, msgBody);
    const msgRes1 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": msgSig.timestamp,
          "x-slack-signature": msgSig.signature,
        },
        body: msgBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(msgRes1.status).toBe(200);
    const inboundFrames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(inboundFrames.length).toBe(1);
    if (inboundFrames[0]?.type === "inbound_event") {
      expect(inboundFrames[0].deliveryId.length).toBeGreaterThan(0);
      expect(inboundFrames[0].event.attachments[0]?.fileName).toBe("spec.pdf");
    }

    const msgRes2 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": msgSig.timestamp,
          "x-slack-signature": msgSig.signature,
        },
        body: msgBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect((await msgRes2.json() as { duplicate?: boolean }).duplicate).toBe(true);
    expect((ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? []).length).toBe(1);

    // 4. app_uninstalled automatically releases binding
    const uninstBody = JSON.stringify({
      type: "event_callback",
      team_id: "T_100",
      event_id: "Ev_UNINST",
      event: { type: "app_uninstalled" },
    });
    const uninstSig = await signSlackRequest(secret, ctx.nowSec, uninstBody);
    const uninstRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": uninstSig.timestamp,
          "x-slack-signature": uninstSig.signature,
        },
        body: uninstBody,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect((await uninstRes.json() as { unbound?: boolean }).unbound).toBe(true);
    expect(ctx.db.channelBindings.get("slack\u0000T_100")?.status).toBe("revoked");
  });

  it("verifies Discord Ed25519 interactions, handles PING, caches channel->guild, forwards ephemeral interactionToken, and blocks cross-guild injection (403) + binary egress (422)", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_d", sub: "acct_d", nodeId: "node_d" });
    await claimChannelBinding(ctx.db, "discord", "G_OWNED", "acct_d", "node_d", "conn_d", ctx.nowSec);

    await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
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

    const okSend = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ guildId: "G_OWNED", channelId: "CH_OWNED", content: "hello" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(okSend.status).toBe(200);

    // Cross-guild injection -> 403 channel_guild_mismatch
    const crossGuild = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ guildId: "G_OWNED", channelId: "CH_OTHER_GUILD", content: "pwn" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(crossGuild.status).toBe(403);
    expect((await crossGuild.json() as { error: string }).error).toBe("channel_guild_mismatch");

    // 0 B file egress: binary file payload rejected 422
    const binSend = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ guildId: "G_OWNED", channelId: "CH_OWNED", content: "hi", fileBase64: "AAAA" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(binSend.status).toBe(422);
    expect((await binSend.json() as { error: string }).error).toBe("unsupported_managed_outbound_attachment");
  });

  it("verifies Telegram secret token, redeems /start <nonce> atomically, emits metadata only with ZERO token leak, and enforces 0 B egress on outbound", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_t", sub: "acct_t", nodeId: "node_t" });
    const secretToken = ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "";

    await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    const ws = ctx.hubs.clientSockets.get("node_t")?.[0];

    // Wrong secret token -> 401
    const wrongSec = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": "wrong-secret" },
        body: JSON.stringify({ update_id: 1 }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(wrongSec.status).toBe(401);

    // Generate signed deep-link nonce
    const startRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-1", botId: "main" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    const { nonce } = (await startRes.json()) as { nonce: string };

    // Redeem /start <nonce> via verified Telegram webhook (chat_id derived solely from update!)
    const redeemUpdate = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": secretToken },
        body: JSON.stringify({
          update_id: 100,
          message: {
            message_id: 1,
            chat: { id: 987654321, type: "private" },
            from: { id: 987654321, username: "alice" },
            text: `/start ${nonce}`,
          },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(redeemUpdate.status).toBe(200);
    expect((await redeemUpdate.json() as { redeemed: boolean; chatId: string }).chatId).toBe("987654321");

    // Replaying /start <nonce> in a new update_id fails redemption
    const replayStart = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": secretToken },
        body: JSON.stringify({
          update_id: 101,
          message: {
            message_id: 2,
            chat: { id: 555555, type: "private" },
            text: `/start ${nonce}`,
          },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect((await replayStart.json() as { redeemed: boolean }).redeemed).toBe(false);

    // Inbound document forwards metadata ONLY (fileId, fileName, mimeType, sizeBytes) — NEVER bot token or file/bot URL!
    const docUpdate = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": secretToken },
        body: JSON.stringify({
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
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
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

    const sendOk = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({
          chatId: "987654321",
          method: "sendMessage",
          payload: { chat_id: "999999999", text: "hi" },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(sendOk.status).toBe(200);
    // chat_id pinned to owned 987654321, ignoring spoofed 999999999 inside payload!
    expect(JSON.parse(sentUpstreamPayload).chat_id).toBe("987654321");

    // Unowned chat -> 403 scope_not_owned
    const unownedSend = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ chatId: "77777777", method: "sendMessage", payload: { text: "pwn" } }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(unownedSend.status).toBe(403);

    // sendDocument & binary fields -> 422 unsupported_managed_outbound_attachment
    const docSend = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/send", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ chatId: "987654321", method: "sendDocument", payload: { document: "abc" } }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(docSend.status).toBe(422);
    expect((await docSend.json() as { error: string }).error).toBe("unsupported_managed_outbound_attachment");

    // Cross-account /start <nonce> cannot hijack chat 987654321 already owned by acct_t
    const tokAttacker = await ctx.mintHostToken({ accountId: "acct_attacker", sub: "acct_attacker", nodeId: "node_att" });
    const attStart = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tokAttacker}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-att" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    const { nonce: attNonce } = (await attStart.json()) as { nonce: string };
    const hijackRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": secretToken },
        body: JSON.stringify({
          update_id: 200,
          message: {
            message_id: 10,
            chat: { id: 987654321, type: "private" },
            text: `/start ${attNonce}`,
          },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(hijackRes.status).toBe(409);
    expect((await hijackRes.json() as { error: string }).error).toBe("scope_already_bound");
    expect(ctx.db.channelBindings.get("telegram\u0000987654321")?.account_id).toBe("acct_t");
  });

  it("queues inbound webhooks in pending_webhook_deliveries while host is offline and drains them in order upon reconnect", async () => {
    const ctx = await createBridgeTestContext();
    const slackSecret = ctx.env.SLACK_SIGNING_SECRET ?? "";
    const tgSecret = ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "";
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
    const sig1 = await signSlackRequest(slackSecret, ctx.nowSec, slackBody1);
    const res1 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
        method: "POST",
        headers: {
          "x-slack-request-timestamp": sig1.timestamp,
          "x-slack-signature": sig1.signature,
        },
        body: slackBody1,
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(res1.status).toBe(200);
    expect(await res1.json()).toEqual({ ok: true, delivered: false, queued: true });

    ctx.nowSec += 2;
    const tgRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": tgSecret },
        body: JSON.stringify({
          update_id: 9001,
          message: {
            message_id: 11,
            chat: { id: 445566, type: "private" },
            from: { id: 445566, username: "bob" },
            text: "second offline msg",
          },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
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
      seq: 0,
    });

    expect(ctx.db.pendingWebhookDeliveries.size).toBe(3);

    // Host reconnects and passes auth + revocation fence -> drains unexpired deliveries in order and deletes them.
    const connectRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(connectRes.status).toBe(200);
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
});
