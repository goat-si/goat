import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import {
  createBridgeTestContext,
  signSlackRequest,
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
    const tok = await ctx.mintHostToken({
      accountId: "acc_atomic",
      sub: "acc_atomic",
      nodeId: "node_atomic",
    });
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    await claimChannelBinding(
      ctx.db,
      "slack",
      "T_ATOM",
      "acc_atomic",
      "node_atomic",
      "slack-atom",
      ctx.nowSec,
    );

    const batches: (readonly string[])[] = [];
    ctx.db.onBatchExecuted = (sqls) => {
      batches.push(sqls);
    };

    // Simulate interruption/crash inside batch right after webhook_dedup INSERT.
    let failOnce = true;
    ctx.db.failQueryPredicate = (sql) => {
      if (failOnce && sql.startsWith("INSERT INTO pending_webhook_deliveries ")) {
        failOnce = false;
        return true;
      }
      return false;
    };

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
    const tok = await ctx.mintHostToken({
      accountId: "acc_tg_race",
      sub: "acc_tg_race",
      nodeId: "node_tg_race",
    });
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
    let failOnce = true;
    ctx.db.failQueryPredicate = (sql) => {
      if (failOnce && sql.startsWith("INSERT INTO pending_webhook_deliveries ")) {
        failOnce = false;
        return true;
      }
      return false;
    };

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
    const bodyA = (await resA.json()) as {
      readonly redeemed?: boolean;
      readonly reason?: string;
      readonly chatId?: string;
    };
    const bodyB = (await resB.json()) as {
      readonly redeemed?: boolean;
      readonly reason?: string;
      readonly chatId?: string;
    };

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
