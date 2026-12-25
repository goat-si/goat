import { describe, expect, it } from "vitest";
import { handleFetch, handleScheduled } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import {
  createBridgeTestContext,
  signDiscordInteraction,
  signSlackRequest,
  type BridgeTestContext,
} from "./testing/harness.ts";
import { SqliteD1Database } from "./testing/sqliteD1.ts";
import { WS_CLOSE_REVOKED } from "./types.ts";

const GONE = "acct_gone";
const KEPT = "acct_kept";
const NODE = "node_gone";
const DISCORD_USER = "700000000000000001";
const DISCORD_GUILD = "800000000000000001";
const TELEGRAM_CHAT = 9_100_000_001;
const SLACK_TEAM = "T_GONE";
const ORIGIN = "https://channels.trygoat.ai";
const ACCOUNT_TABLES = [
  "channel_bindings",
  "pending_webhook_deliveries",
  "pending_oauth",
  "pending_deeplinks",
  "telegram_bound_handoffs",
  "discord_channel_guilds",
];

interface Bridge {
  readonly ctx: BridgeTestContext;
  readonly db: SqliteD1Database;
}

async function openBridge(): Promise<Bridge> {
  const db = await SqliteD1Database.open();
  const ctx = await createBridgeTestContext({ DB: db });
  await db
    .prepare("INSERT INTO revocation_sync_meta (id, epoch, last_event_id, last_synced_at, updated_at) VALUES (1, 'ep-1', 0, ?, ?)")
    .bind(ctx.nowSec, ctx.nowSec)
    .run();
  // Telegram notices and command registration are not under test.
  ctx.setFetchMock(async (input) => {
    const host = new URL(String(input)).hostname;
    return new Response("{}", { status: host.endsWith("trygoat.ai") ? 418 : 200 });
  });
  return { ctx, db };
}

const send = (ctx: BridgeTestContext, path: string, init: RequestInit): Promise<Response> =>
  handleFetch(new Request(ORIGIN + path, init), ctx.env, ctx.runtime);

async function slackMessage(ctx: BridgeTestContext, team: string, id: string): Promise<Response> {
  const body = JSON.stringify({
    type: "event_callback",
    team_id: team,
    event_id: id,
    event: { type: "message", channel: "C_1", ts: "1700000000.0001", user: "U_SLACK", text: "slack " + id },
  });
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", ctx.nowSec, body);
  return send(ctx, "/v1/channels/slack/events", {
    method: "POST",
    headers: { "x-slack-request-timestamp": sig.timestamp, "x-slack-signature": sig.signature },
    body,
  });
}

async function slackCommand(ctx: BridgeTestContext, id: string): Promise<Response> {
  const body = new URLSearchParams({
    command: "/new",
    team_id: SLACK_TEAM,
    channel_id: "C_1",
    user_id: "U_SLACK",
    trigger_id: id,
  }).toString();
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", ctx.nowSec, body);
  return send(ctx, "/v1/channels/slack/commands", {
    method: "POST",
    headers: { "x-slack-request-timestamp": sig.timestamp, "x-slack-signature": sig.signature },
    body,
  });
}

async function discordCommand(ctx: BridgeTestContext, id: string, guildId?: string): Promise<Response> {
  const user = { id: DISCORD_USER, username: "gone-user" };
  const body = JSON.stringify({
    id,
    type: 2,
    channel_id: guildId !== undefined ? "CH_GUILD" : "CH_DM",
    token: "interaction-token-" + id,
    application_id: "discord-client-id-123",
    data: { name: "goat", options: [{ name: "prompt", type: 3, value: "discord " + id }] },
    ...(guildId !== undefined ? { guild_id: guildId, member: { user } } : { user }),
  });
  const sig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec, body);
  return send(ctx, "/v1/channels/discord/interactions", {
    method: "POST",
    headers: { "x-signature-ed25519": sig.signature, "x-signature-timestamp": sig.timestamp },
    body,
  });
}

const telegramUpdate = (ctx: BridgeTestContext, update: Record<string, unknown>): Promise<Response> =>
  send(ctx, "/v1/channels/telegram/webhook", {
    method: "POST",
    headers: { "x-telegram-bot-api-secret-token": ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "" },
    body: JSON.stringify(update),
  });

const telegramMessage = (ctx: BridgeTestContext, updateId: number, text = "telegram " + updateId): Promise<Response> =>
  telegramUpdate(ctx, {
    update_id: updateId,
    message: {
      message_id: updateId,
      chat: { id: TELEGRAM_CHAT, type: "private", first_name: "Gone" },
      from: { id: TELEGRAM_CHAT, username: "gone-user" },
      text,
    },
  });

const managedBotCreated = (ctx: BridgeTestContext, updateId: number): Promise<Response> =>
  telegramUpdate(ctx, {
    update_id: updateId,
    managed_bot: { user: { id: TELEGRAM_CHAT, username: "gone-user" }, bot: { id: 5550001, username: "GoneBot" } },
  });

function deletion(ctx: BridgeTestContext, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    sub: GONE,
    reason: "account_deleted",
    revokedAt: new Date(ctx.nowSec * 1000).toISOString(),
    expiresAt: new Date((ctx.nowSec + 3600) * 1000).toISOString(),
    ...extra,
  };
}

const pushRevocation = (ctx: BridgeTestContext, event: Record<string, unknown>): Promise<Response> =>
  send(ctx, "/v1/internal/revocations/push", {
    method: "POST",
    headers: { "x-goat-revocation-authorization": "Bearer " + ctx.env.REVOCATION_PUSH_SECRET },
    body: JSON.stringify(event),
  });

function serveFeed(ctx: BridgeTestContext, events: readonly Record<string, unknown>[]): void {
  ctx.setFetchMock(async (input) => {
    const url = new URL(String(input));
    if (url.pathname !== "/v1/revocations/feed") return new Response("", { status: 418 });
    const after = Number(url.searchParams.get("afterEventId"));
    return Response.json({
      epoch: "ep-1",
      latestEventId: events.length,
      events: events.map((ev, i) => ({ epoch: "ep-1", eventId: i + 1, ...ev })).filter((ev) => ev.eventId > after),
    });
  });
}

async function bindEverything({ ctx, db }: Bridge): Promise<void> {
  const claim = (platform: "slack" | "discord" | "telegram", scope: string, account = GONE, node = NODE) =>
    claimChannelBinding(db, platform, scope, account, node, "conn-" + platform, ctx.nowSec);
  await claim("slack", SLACK_TEAM);
  await claim("discord", DISCORD_GUILD);
  await claim("discord", "user:" + DISCORD_USER);
  await claim("telegram", String(TELEGRAM_CHAT));
  // Another account on the same machine.
  await claim("slack", "T_KEPT", KEPT);
}

async function queueEverything({ ctx }: Bridge): Promise<void> {
  const responses = [
    await slackMessage(ctx, SLACK_TEAM, "Ev_1"),
    await slackCommand(ctx, "trigger-1"),
    await discordCommand(ctx, "INT_1", DISCORD_GUILD),
    await discordCommand(ctx, "INT_2"),
    await telegramMessage(ctx, 1),
    await managedBotCreated(ctx, 2),
    await slackMessage(ctx, "T_KEPT", "Ev_KEPT"),
  ];
  expect(responses.map((r) => r.status)).toEqual(responses.map(() => 200));
}

/** Every table that still holds data of the deleted account. */
function leftovers(db: SqliteD1Database): string[] {
  const needles = [GONE, SLACK_TEAM, DISCORD_USER, DISCORD_GUILD, String(TELEGRAM_CHAT), "gone-user"];
  const channelData = needles.flatMap((needle) => db.tablesContaining(needle)).filter((t) => ACCOUNT_TABLES.includes(t));
  // The person's own IDs must be in no table at all.
  const personal = [DISCORD_USER, String(TELEGRAM_CHAT), "gone-user"].flatMap((needle) => db.tablesContaining(needle));
  return [...new Set([...channelData, ...personal])].sort();
}

const queuedFor = (db: SqliteD1Database): string[] =>
  db.rows("pending_webhook_deliveries").map((row) => String(row["payload_json"]));

describe("account deletion (App Store 5.1.1(v), Google Play account deletion)", () => {
  it("erases every binding and queued delivery of the account, and only those, when the deletion is pushed", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    await queueEverything(bridge);
    // A binding the person disconnected before still names their chat.
    await db.prepare("UPDATE channel_bindings SET status = 'revoked' WHERE platform = 'telegram' AND external_scope_id = ?")
      .bind(String(TELEGRAM_CHAT)).run();
    expect(db.rows("channel_bindings")).toHaveLength(6);
    expect(db.rows("pending_webhook_deliveries")).toHaveLength(7);

    expect((await pushRevocation(ctx, deletion(ctx))).status).toBe(200);

    expect(leftovers(db)).toEqual([]);
    expect(db.rows("channel_bindings").map((row) => row["external_scope_id"])).toEqual(["T_KEPT"]);
    expect(queuedFor(db)).toHaveLength(1);
    expect(queuedFor(db)[0]).toContain("slack Ev_KEPT");
  });

  it("stores nothing from webhooks that arrive after the deletion", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    await pushRevocation(ctx, deletion(ctx));

    const slack = await slackMessage(ctx, SLACK_TEAM, "Ev_2");
    expect([slack.status, await slack.json()]).toEqual([200, { ok: true, routed: false }]);
    expect(((await (await slackCommand(ctx, "trigger-2")).json()) as { text: string }).text).toContain("not connected");
    for (const response of [await discordCommand(ctx, "INT_3", DISCORD_GUILD), await discordCommand(ctx, "INT_4")]) {
      expect(response.status).toBe(200);
      expect(((await response.json()) as { data: { content: string } }).data.content).toContain("not connected");
    }
    for (const response of [await telegramMessage(ctx, 3), await managedBotCreated(ctx, 4)]) {
      expect([response.status, await response.json()]).toEqual([200, { ok: true, routed: false }]);
    }
    expect(leftovers(db)).toEqual([]);
    expect(db.rows("pending_webhook_deliveries")).toEqual([]);
  });

  it("erases the account when the deletion arrives on the revocation feed", async () => {
    const bridge = await openBridge();
    await bindEverything(bridge);
    await queueEverything(bridge);
    serveFeed(bridge.ctx, [deletion(bridge.ctx)]);
    expect((await handleScheduled(bridge.ctx.env, bridge.ctx.runtime)).synced).toBe(true);
    expect(leftovers(bridge.db)).toEqual([]);
    expect(bridge.db.rows("pending_webhook_deliveries")).toHaveLength(1);
  });

  it("erases the account when the bridge reads the deletion after it expired, and keeps a later sign-in", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    await queueEverything(bridge);
    const event = deletion(ctx);
    serveFeed(ctx, [event]);
    ctx.nowSec += 7200;
    // Old bindings kept taking webhooks while the bridge was behind.
    await slackMessage(ctx, SLACK_TEAM, "Ev_LATE");
    await managedBotCreated(ctx, 70);
    await handleScheduled(ctx.env, ctx.runtime);
    expect(leftovers(db)).toEqual([]);

    // The same account ID signs in again and connects: replaying the feed from zero leaves that alone.
    await claimChannelBinding(db, "slack", SLACK_TEAM, GONE, NODE, "conn-slack", ctx.nowSec);
    await slackMessage(ctx, SLACK_TEAM, "Ev_NEW");
    await db.prepare("UPDATE revocation_sync_meta SET last_event_id = 0").run();
    await handleScheduled(ctx.env, ctx.runtime);
    expect(db.rows("channel_bindings").filter((row) => row["account_id"] === GONE)).toHaveLength(1);
    expect(queuedFor(db).filter((payload) => payload.includes("Ev_NEW"))).toHaveLength(1);
  });

  it("keeps channel data on any other revocation of the account", async () => {
    const bridge = await openBridge();
    await bindEverything(bridge);
    await queueEverything(bridge);
    await pushRevocation(bridge.ctx, deletion(bridge.ctx, { reason: "admin_revoke" }));
    expect(bridge.db.rows("channel_bindings")).toHaveLength(6);
    expect(bridge.db.rows("pending_webhook_deliveries")).toHaveLength(7);
  });

  it("erases deliveries queued before the queue named its account", async () => {
    const bridge = await openBridge();
    await bindEverything(bridge);
    await bridge.db
      .prepare(
        "INSERT INTO pending_webhook_deliveries (delivery_id, node_id, platform, payload_json, created_at, expires_at) VALUES " +
          "('old-slack', 'node_before', 'slack', '{\"event\":{\"externalScopeId\":\"T_GONE\"}}', 1, 9999999999), " +
          "('old-link', 'node_gone', 'telegram', '{\"chatId\":\"9100000001\"}', 1, 9999999999), " +
          "('old-kept', 'node_gone', 'slack', '{\"event\":{\"externalScopeId\":\"T_KEPT\"}}', 1, 9999999999)",
      )
      .run();
    await pushRevocation(bridge.ctx, deletion(bridge.ctx));
    // The other account's delivery waits for the same machine.
    expect(bridge.db.rows("pending_webhook_deliveries").map((row) => row["delivery_id"])).toEqual(["old-kept"]);
  });

  it("erases the account when the feed's deletion has no usable expiry", async () => {
    const bridge = await openBridge();
    await bindEverything(bridge);
    await queueEverything(bridge);
    serveFeed(bridge.ctx, [deletion(bridge.ctx, { expiresAt: "" })]);
    await handleScheduled(bridge.ctx.env, bridge.ctx.runtime);
    expect(leftovers(bridge.db)).toEqual([]);
  });

  it("does not cache a Discord channel again when the deletion lands during an outbound call", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    ctx.setFetchMock(async (input) =>
      String(input).startsWith("https://discord.com/")
        ? Response.json({ id: "CH_OUT", guild_id: DISCORD_GUILD, type: 0 })
        : new Response("", { status: 418 }),
    );
    const token = await ctx.mintHostToken({ accountId: GONE, sub: GONE, nodeId: NODE });
    db.interleave = {
      before: (sql) => sql.startsWith("INSERT INTO discord_channel_guilds"),
      run: async () => void (await pushRevocation(ctx, deletion(ctx))),
    };
    await send(ctx, "/v1/channels/discord/send", {
      method: "POST",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" },
      body: JSON.stringify({ action: "typing", guildId: DISCORD_GUILD, channelId: "CH_OUT" }),
    });
    expect(db.interleave).toBeUndefined();
    expect(leftovers(db)).toEqual([]);
  });

  it("does not leave a new Telegram bot bound when an expired deletion lands after the claim", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    serveFeed(ctx, [deletion(ctx)]);
    ctx.nowSec += 7200;
    db.interleave = {
      before: (sql) => sql.includes("INSERT INTO pending_webhook_deliveries"),
      run: async () => void (await handleScheduled(ctx.env, ctx.runtime)),
    };
    expect(await (await managedBotCreated(ctx, 71)).json()).toEqual({ ok: true, routed: false });
    expect(leftovers(db)).toEqual([]);
  });

  it.each([
    ["Slack message", (ctx: BridgeTestContext) => slackMessage(ctx, SLACK_TEAM, "Ev_RACE")],
    ["Slack command", (ctx: BridgeTestContext) => slackCommand(ctx, "trigger-race")],
    ["Discord server command", (ctx: BridgeTestContext) => discordCommand(ctx, "INT_RACE", DISCORD_GUILD)],
    ["Discord direct message", (ctx: BridgeTestContext) => discordCommand(ctx, "INT_RACE_DM")],
    ["Telegram message", (ctx: BridgeTestContext) => telegramMessage(ctx, 50)],
  ])("stores nothing from a %s that was being handled when the deletion landed", async (_name, webhook) => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    db.interleave = {
      before: (sql) => sql.includes("INSERT INTO pending_webhook_deliveries"),
      run: async () => void (await pushRevocation(ctx, deletion(ctx))),
    };
    const response = await webhook(ctx);
    expect(db.interleave).toBeUndefined();
    expect(response.status).toBe(200);
    expect(await response.text()).not.toMatch(/Queued|"queued":true|"type":5/);
    expect(leftovers(db)).toEqual([]);
    expect(db.rows("pending_webhook_deliveries")).toEqual([]);
  });

  it("does not bind a new Telegram bot when the deletion lands first", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    db.interleave = {
      before: (sql) => sql.startsWith("INSERT INTO channel_bindings"),
      run: async () => void (await pushRevocation(ctx, deletion(ctx))),
    };
    const response = await managedBotCreated(ctx, 51);
    expect([response.status, await response.json()]).toEqual([200, { ok: true, routed: false }]);
    expect(leftovers(db)).toEqual([]);
  });

  it("does not bind the account again through a Telegram link that was being opened", async () => {
    const { ctx, db } = await openBridge();
    const token = await ctx.mintHostToken({ accountId: GONE, sub: GONE, nodeId: NODE });
    const start = await send(ctx, "/v1/channels/telegram/deeplink/start", {
      method: "POST",
      headers: { authorization: "Bearer " + token },
      body: JSON.stringify({ connectionId: "conn-telegram" }),
    });
    const { nonce } = (await start.json()) as { nonce: string };
    db.interleave = {
      before: (sql) => sql.includes("INSERT INTO telegram_bound_handoffs"),
      run: async () => void (await pushRevocation(ctx, deletion(ctx))),
    };
    const response = await telegramMessage(ctx, 60, "/start " + nonce);
    expect(db.interleave).toBeUndefined();
    expect(response.status).toBe(200);
    expect(await response.json()).toMatchObject({ redeemed: false });
    expect(leftovers(db)).toEqual([]);
  });

  it.each([
    ["before the workspace is bound", "INSERT INTO channel_bindings"],
    ["after the workspace is bound", "INSERT INTO pending_oauth"],
  ])("does not finish a Slack sign-in when the deletion lands %s", async (_name, statement) => {
    const { ctx, db } = await openBridge();
    ctx.setFetchMock(async (input) =>
      String(input) === "https://slack.com/api/oauth.v2.access"
        ? Response.json({ ok: true, access_token: "xoxb-gone", team: { id: SLACK_TEAM, name: "Gone" } })
        : new Response("", { status: 418 }),
    );
    const token = await ctx.mintHostToken({ accountId: GONE, sub: GONE, nodeId: NODE });
    const init = await send(ctx, "/v1/channels/slack/oauth/init", {
      method: "POST",
      headers: { authorization: "Bearer " + token },
      body: JSON.stringify({ connectionId: "slack-oauth", hostState: "host-state-0123456789", callbackTarget: "manual" }),
    });
    const { authorizeUrl } = (await init.json()) as { authorizeUrl: string };
    const state = new URL(authorizeUrl).searchParams.get("state") ?? "";
    db.interleave = {
      before: (sql) => sql.startsWith(statement),
      run: async () => void (await pushRevocation(ctx, deletion(ctx))),
    };
    const callback = await send(ctx, "/v1/channels/slack/oauth/callback?code=c&state=" + encodeURIComponent(state), {});
    expect(db.interleave).toBeUndefined();
    expect(callback.status).toBe(403);
    expect(await callback.json()).toMatchObject({ error: "account_deleted" });
    expect(leftovers(db)).toEqual([]);
    expect(db.tablesContaining("xoxb-gone")).toEqual([]);
  });

  it("reads the deletion again when the purge fails, and never records it as done", async () => {
    const bridge = await openBridge();
    const { ctx, db } = bridge;
    await bindEverything(bridge);
    db.sqlite.exec("CREATE TRIGGER fail_purge BEFORE DELETE ON channel_bindings BEGIN SELECT RAISE(ABORT, 'boom'); END");
    serveFeed(ctx, [deletion(ctx)]);
    expect((await handleScheduled(ctx.env, ctx.runtime)).synced).toBe(false);
    expect(db.rows("revocations")).toEqual([]);
    db.sqlite.exec("DROP TRIGGER fail_purge");
    expect((await handleScheduled(ctx.env, ctx.runtime)).synced).toBe(true);
    expect(leftovers(db)).toEqual([]);
  });

  it("ends every host session of the account, whatever its entitlement's issue time", async () => {
    const { ctx } = await openBridge();
    const token = await ctx.mintHostToken({ accountId: GONE, sub: GONE, nodeId: NODE, iat: ctx.nowSec + 20 });
    const connect = () => send(ctx, "/v1/host/connect", { headers: { authorization: "Bearer " + token } });
    expect((await connect()).status).toBe(200);
    await pushRevocation(ctx, deletion(ctx));
    expect(ctx.hubs.clientSockets.get(NODE)?.[0]?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect((await connect()).status).toBe(401);
  });
});
