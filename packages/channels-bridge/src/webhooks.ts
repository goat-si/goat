import {
  constantTimeEqualText,
  hexEncode,
  hmacSha256,
  isRecord,
  jsonResponse,
  randomBase64Url,
  readBodyWithLimit,
  readStringField,
  verifyEd25519RawHexSignature,
} from "./crypto.ts";
import { verifyTelegramDeepLinkNonce } from "./oauth.ts";
import { claimChannelBinding } from "./oauthState.ts";
import {
  buildManagedBotInboundEvent,
  extractManagedBotServiceMessage,
  extractManagedBotUpdate,
} from "./telegramManagedBot.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
  type BridgeHostFrame,
  type ChannelBindingRow,
  type D1Database,
  type D1PreparedStatement,
  type Env,
  type NormalizedAttachmentRef,
  type NormalizedInboundEvent,
  type Platform,
} from "./types.ts";

const WEBHOOK_TIMESTAMP_WINDOW_SECS = 300;
const WEBHOOK_DEDUP_TTL_SECS = 24 * 3600;
const PENDING_WEBHOOK_DELIVERY_TTL_SECS = 24 * 3600;
const TELEGRAM_HANDOFF_TTL_SECS = 300;

export interface WebhookRuntime {
  readonly nowSec: () => number;
}

type DeliverableBridgeHostFrame = Extract<BridgeHostFrame, { readonly deliveryId: string }>;

async function isWebhookDedupRecorded(db: D1Database, dedupKey: string): Promise<boolean> {
  const row = await db
    .prepare("SELECT dedup_key FROM webhook_dedup WHERE dedup_key = ?")
    .bind(dedupKey)
    .first<{ readonly dedup_key: string }>();
  return row !== null;
}

function prepareStrictWebhookDedup(
  db: D1Database,
  dedupKey: string,
  platform: Platform,
  nowSec: number,
): D1PreparedStatement {
  return db
    .prepare("INSERT INTO webhook_dedup (dedup_key, platform, expires_at) VALUES (?, ?, ?)")
    .bind(dedupKey, platform, nowSec + WEBHOOK_DEDUP_TTL_SECS);
}

async function lookupActiveBinding(
  db: D1Database,
  platform: Platform,
  externalScopeId: string,
): Promise<ChannelBindingRow | null> {
  return db
    .prepare(
      "SELECT platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at " +
        "FROM channel_bindings WHERE platform = ? AND external_scope_id = ? AND status = 'active'",
    )
    .bind(platform, externalScopeId)
    .first<ChannelBindingRow>();
}

async function lookupAnyBinding(
  db: D1Database,
  platform: Platform,
  externalScopeId: string,
): Promise<ChannelBindingRow | null> {
  return db
    .prepare(
      "SELECT platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at " +
        "FROM channel_bindings WHERE platform = ? AND external_scope_id = ?",
    )
    .bind(platform, externalScopeId)
    .first<ChannelBindingRow>();
}

function preparePendingWebhookDelivery(
  db: D1Database,
  hostNodeId: string,
  platform: Platform,
  frame: DeliverableBridgeHostFrame,
  nowSec: number,
): D1PreparedStatement {
  return db
    .prepare(
      "INSERT INTO pending_webhook_deliveries (delivery_id, node_id, platform, payload_json, created_at, expires_at) " +
        "VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(
      frame.deliveryId,
      hostNodeId,
      platform,
      JSON.stringify(frame),
      nowSec,
      nowSec + PENDING_WEBHOOK_DELIVERY_TTL_SECS,
    );
}

async function pushFrameToHostHub(
  env: Env,
  hostNodeId: string,
  frame: DeliverableBridgeHostFrame,
): Promise<{ readonly delivered: boolean; readonly queued: boolean }> {
  try {
    const id = env.HOST_HUB.idFromName(hostNodeId);
    const stub = env.HOST_HUB.get(id);
    const resp = await stub.fetch("https://host-hub/deliver", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(frame),
    });
    if (resp.status === 200) {
      return { delivered: true, queued: false };
    }
  } catch {
    // Row is already durably persisted in pending_webhook_deliveries; DO alarm/reconnect will drain it.
  }
  return { delivered: false, queued: true };
}

async function commitAtomicWebhookDelivery(
  env: Env,
  hostNodeId: string,
  platform: Platform,
  dedupKey: string,
  frame: DeliverableBridgeHostFrame,
  nowSec: number,
  extraStmts: readonly D1PreparedStatement[] = [],
): Promise<{ readonly duplicate: boolean; readonly delivered: boolean; readonly queued: boolean }> {
  try {
    await env.DB.batch([
      prepareStrictWebhookDedup(env.DB, dedupKey, platform, nowSec),
      ...extraStmts,
      preparePendingWebhookDelivery(env.DB, hostNodeId, platform, frame, nowSec),
    ]);
  } catch (err) {
    const msg = err instanceof Error ? err.message : "";
    if (msg.includes("UNIQUE") && msg.includes("webhook_dedup")) {
      return { duplicate: true, delivered: false, queued: false };
    }
    const alreadyRecorded = await isWebhookDedupRecorded(env.DB, dedupKey).catch(() => false);
    if (alreadyRecorded) {
      return { duplicate: true, delivered: false, queued: false };
    }
    throw new BridgeError(
      503,
      "delivery_unavailable",
      "Failed to atomically commit webhook delivery",
    );
  }
  const pushed = await pushFrameToHostHub(env, hostNodeId, frame);
  return { duplicate: false, delivered: pushed.delivered, queued: pushed.queued };
}

async function deliverToHostHub(
  env: Env,
  hostNodeId: string,
  event: NormalizedInboundEvent,
  nowSec: number,
  extraStmts: readonly D1PreparedStatement[] = [],
): Promise<{ readonly duplicate: boolean; readonly delivered: boolean; readonly queued: boolean }> {
  const deliveryId = randomBase64Url(18);
  return commitAtomicWebhookDelivery(
    env,
    hostNodeId,
    event.platform,
    event.dedupKey,
    { type: "inbound_event", deliveryId, event },
    nowSec,
    extraStmts,
  );
}

async function verifySlackSignature(
  request: Request,
  rawBody: string,
  env: Env,
  nowSec: number,
): Promise<void> {
  const secret = env.SLACK_SIGNING_SECRET?.trim() ?? "";
  if (secret.length === 0) {
    throw new BridgeError(503, "slack_unconfigured", "SLACK_SIGNING_SECRET is not configured");
  }
  const tsHeader = request.headers.get("x-slack-request-timestamp")?.trim() ?? "";
  const sigHeader = request.headers.get("x-slack-signature")?.trim() ?? "";
  if (tsHeader.length === 0 || sigHeader.length === 0) {
    throw new BridgeError(401, "invalid_signature", "Missing Slack signature headers");
  }
  if (!/^\d+$/.test(tsHeader)) {
    throw new BridgeError(401, "timestamp_out_of_window", "Invalid Slack timestamp");
  }
  const ts = Number.parseInt(tsHeader, 10);
  if (Math.abs(nowSec - ts) > WEBHOOK_TIMESTAMP_WINDOW_SECS) {
    throw new BridgeError(401, "timestamp_out_of_window", "Slack signature timestamp outside 300s window");
  }
  const mac = await hmacSha256(secret, `v0:${tsHeader}:${rawBody}`);
  const expected = `v0=${hexEncode(mac)}`;
  if (!constantTimeEqualText(sigHeader, expected)) {
    throw new BridgeError(401, "invalid_signature", "Invalid Slack request signature");
  }
}

function extractSlackAttachments(filesRaw: unknown): NormalizedAttachmentRef[] {
  if (!Array.isArray(filesRaw)) {
    return [];
  }
  const out: NormalizedAttachmentRef[] = [];
  for (const item of filesRaw) {
    if (!isRecord(item)) {
      continue;
    }
    const id = readStringField(item, "id");
    const fileName = readStringField(item, "name");
    const mimeType = readStringField(item, "mimetype");
    const directUrl =
      readStringField(item, "url_private_download") ?? readStringField(item, "url_private");
    const sizeRaw = item["size"];
    const sizeBytes = typeof sizeRaw === "number" && Number.isFinite(sizeRaw) ? sizeRaw : undefined;
    out.push({
      ...(id !== undefined ? { id } : {}),
      ...(fileName !== undefined ? { fileName } : {}),
      ...(mimeType !== undefined ? { mimeType } : {}),
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      ...(directUrl !== undefined ? { directUrl } : {}),
    });
  }
  return out;
}

export async function handleSlackEventsWebhook(
  request: Request,
  env: Env,
  runtime: WebhookRuntime,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const nowSec = runtime.nowSec();
  await verifySlackSignature(request, rawBody, env, nowSec);

  let payload: unknown;
  try {
    payload = JSON.parse(rawBody);
  } catch {
    throw new BridgeError(400, "invalid_json", "Invalid Slack event JSON");
  }
  if (!isRecord(payload)) {
    throw new BridgeError(400, "invalid_json", "Expected JSON object");
  }

  const envelopeType = readStringField(payload, "type") ?? "";
  if (envelopeType === "url_verification") {
    const challenge = readStringField(payload, "challenge") ?? "";
    return jsonResponse({ challenge });
  }

  const teamId = readStringField(payload, "team_id")?.trim() ?? "";
  const eventObj = isRecord(payload["event"]) ? payload["event"] : null;
  if (teamId.length === 0 || eventObj === null) {
    return jsonResponse({ ok: true, ignored: true });
  }

  const eventId = readStringField(payload, "event_id")?.trim() ?? "";
  const eventType = readStringField(eventObj, "type") ?? "";
  const channelId = readStringField(eventObj, "channel");
  const eventTs = readStringField(eventObj, "ts") ?? readStringField(eventObj, "event_ts") ?? "";
  const dedupKey =
    eventId.length > 0
      ? `slack:event:${eventId}`
      : `slack:msg:${teamId}:${channelId ?? "none"}:${eventTs}`;

  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return jsonResponse({ ok: true, duplicate: true });
  }

  const binding = await lookupActiveBinding(env.DB, "slack", teamId);
  if (eventType === "app_uninstalled" || eventType === "tokens_revoked") {
    const revokeStmt = env.DB.prepare(
      "UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? " +
        "WHERE platform = 'slack' AND external_scope_id = ? AND status = 'active'",
    ).bind(nowSec, teamId);

    if (binding !== null) {
      const delivery = await deliverToHostHub(
        env,
        binding.host_node_id,
        {
          platform: "slack",
          kind: eventType === "app_uninstalled" ? "app_uninstalled" : "tokens_revoked",
          externalScopeId: teamId,
          connectionId: binding.connection_id,
          dedupKey,
          attachments: [],
          receivedAt: nowSec,
        },
        nowSec,
        [revokeStmt],
      );
      if (delivery.duplicate) {
        return jsonResponse({ ok: true, duplicate: true });
      }
    } else {
      try {
        await env.DB.batch([prepareStrictWebhookDedup(env.DB, dedupKey, "slack", nowSec), revokeStmt]);
      } catch {
        if (await isWebhookDedupRecorded(env.DB, dedupKey).catch(() => false)) {
          return jsonResponse({ ok: true, duplicate: true });
        }
        throw new BridgeError(503, "delivery_unavailable", "Failed to persist Slack revocation");
      }
    }
    return jsonResponse({ ok: true, unbound: true });
  }

  if (binding === null) {
    return jsonResponse({ ok: true, routed: false });
  }

  const threadId = readStringField(eventObj, "thread_ts");
  const senderId = readStringField(eventObj, "user");
  const text = readStringField(eventObj, "text");
  const normalized: NormalizedInboundEvent = {
    platform: "slack",
    kind: "message",
    externalScopeId: teamId,
    connectionId: binding.connection_id,
    dedupKey,
    ...(channelId !== undefined ? { channelId } : {}),
    ...(threadId !== undefined ? { threadId } : {}),
    ...(eventTs.length > 0 ? { messageId: eventTs } : {}),
    ...(senderId !== undefined ? { senderId } : {}),
    ...(text !== undefined ? { text } : {}),
    attachments: extractSlackAttachments(eventObj["files"]),
    receivedAt: nowSec,
  };

  const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
  if (delivery.duplicate) {
    return jsonResponse({ ok: true, duplicate: true });
  }
  return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
}

export async function handleSlackInteractionsWebhook(
  request: Request,
  env: Env,
  runtime: WebhookRuntime,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const nowSec = runtime.nowSec();
  await verifySlackSignature(request, rawBody, env, nowSec);

  let payloadStr = rawBody;
  const contentType = (request.headers.get("content-type") ?? "").toLowerCase();
  if (contentType.includes("application/x-www-form-urlencoded")) {
    const params = new URLSearchParams(rawBody);
    payloadStr = params.get("payload") ?? "";
  }
  let payload: unknown;
  try {
    payload = JSON.parse(payloadStr);
  } catch {
    throw new BridgeError(400, "invalid_json", "Invalid Slack interaction payload");
  }
  if (!isRecord(payload)) {
    throw new BridgeError(400, "invalid_json", "Expected Slack interaction object");
  }

  const teamObj = isRecord(payload["team"]) ? payload["team"] : null;
  const teamId =
    (teamObj !== null ? readStringField(teamObj, "id")?.trim() : undefined) ??
    readStringField(payload, "team_id")?.trim() ??
    "";
  if (teamId.length === 0) {
    return jsonResponse({ ok: true, routed: false });
  }

  const triggerId = readStringField(payload, "trigger_id") ?? "";
  const actionTs = readStringField(payload, "action_ts") ?? "";
  const dedupKey = `slack:interaction:${teamId}:${triggerId || actionTs}`;
  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return jsonResponse({ ok: true, duplicate: true });
  }

  const binding = await lookupActiveBinding(env.DB, "slack", teamId);
  if (binding === null) {
    return jsonResponse({ ok: true, routed: false });
  }

  const channelObj = isRecord(payload["channel"]) ? payload["channel"] : null;
  const userObj = isRecord(payload["user"]) ? payload["user"] : null;
  const channelId = channelObj !== null ? readStringField(channelObj, "id") : undefined;
  const senderId = userObj !== null ? readStringField(userObj, "id") : undefined;
  const normalized: NormalizedInboundEvent = {
    platform: "slack",
    kind: "interaction",
    externalScopeId: teamId,
    connectionId: binding.connection_id,
    dedupKey,
    ...(channelId !== undefined ? { channelId } : {}),
    ...(senderId !== undefined ? { senderId } : {}),
    ...(triggerId.length > 0 ? { interactionId: triggerId } : {}),
    attachments: [],
    receivedAt: nowSec,
  };
  const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
  if (delivery.duplicate) {
    return jsonResponse({ ok: true, duplicate: true });
  }
  return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
}

function extractDiscordAttachments(interaction: Record<string, unknown>): NormalizedAttachmentRef[] {
  const dataObj = isRecord(interaction["data"]) ? interaction["data"] : null;
  const resolved = dataObj !== null && isRecord(dataObj["resolved"]) ? dataObj["resolved"] : null;
  const attachmentsObj = resolved !== null && isRecord(resolved["attachments"]) ? resolved["attachments"] : null;
  if (attachmentsObj === null) {
    return [];
  }
  const out: NormalizedAttachmentRef[] = [];
  for (const val of Object.values(attachmentsObj)) {
    if (!isRecord(val)) {
      continue;
    }
    const id = readStringField(val, "id");
    const fileName = readStringField(val, "filename");
    const mimeType = readStringField(val, "content_type");
    const directUrl = readStringField(val, "url");
    const sizeRaw = val["size"];
    const sizeBytes = typeof sizeRaw === "number" && Number.isFinite(sizeRaw) ? sizeRaw : undefined;
    out.push({
      ...(id !== undefined ? { id } : {}),
      ...(fileName !== undefined ? { fileName } : {}),
      ...(mimeType !== undefined ? { mimeType } : {}),
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      ...(directUrl !== undefined ? { directUrl } : {}),
    });
  }
  return out;
}

export async function handleDiscordInteractionsWebhook(
  request: Request,
  env: Env,
  runtime: WebhookRuntime,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const nowSec = runtime.nowSec();

  const pubKeyHex = env.DISCORD_PUBLIC_KEY?.trim() ?? "";
  if (pubKeyHex.length === 0) {
    throw new BridgeError(503, "discord_unconfigured", "DISCORD_PUBLIC_KEY is not configured");
  }
  const sigHex = request.headers.get("x-signature-ed25519")?.trim() ?? "";
  const tsHeader = request.headers.get("x-signature-timestamp")?.trim() ?? "";
  if (sigHex.length === 0 || tsHeader.length === 0) {
    throw new BridgeError(401, "invalid_signature", "Missing Discord signature headers");
  }
  if (!/^\d+$/.test(tsHeader)) {
    throw new BridgeError(401, "timestamp_out_of_window", "Invalid Discord signature timestamp");
  }
  const ts = Number.parseInt(tsHeader, 10);
  if (Math.abs(nowSec - ts) > WEBHOOK_TIMESTAMP_WINDOW_SECS) {
    throw new BridgeError(401, "timestamp_out_of_window", "Discord signature timestamp outside 300s window");
  }
  const validSig = await verifyEd25519RawHexSignature(pubKeyHex, `${tsHeader}${rawBody}`, sigHex);
  if (!validSig) {
    throw new BridgeError(401, "invalid_signature", "Invalid Discord Ed25519 signature");
  }

  let payload: unknown;
  try {
    payload = JSON.parse(rawBody);
  } catch {
    throw new BridgeError(400, "invalid_json", "Invalid Discord interaction JSON");
  }
  if (!isRecord(payload)) {
    throw new BridgeError(400, "invalid_json", "Expected Discord interaction object");
  }

  const interactionType = payload["type"];
  if (interactionType === 1) {
    return jsonResponse({ type: 1 });
  }

  const interactionId = readStringField(payload, "id")?.trim() ?? "";
  if (interactionId.length === 0) {
    throw new BridgeError(400, "missing_interaction_id", "Discord interaction missing id");
  }
  const dedupKey = `discord:interaction:${interactionId}`;
  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return jsonResponse({ type: interactionType === 3 ? 6 : 5 });
  }

  const guildId = readStringField(payload, "guild_id")?.trim() ?? "";
  const channelId = readStringField(payload, "channel_id")?.trim();
  const channelObj = isRecord(payload["channel"]) ? payload["channel"] : null;
  const channelTypeRaw = channelObj !== null ? channelObj["type"] : undefined;
  const channelType = typeof channelTypeRaw === "number" ? channelTypeRaw : 0;

  const extraStmts: D1PreparedStatement[] = [];
  if (channelId !== undefined && channelId.length > 0 && guildId.length > 0) {
    extraStmts.push(
      env.DB.prepare(
        "INSERT INTO discord_channel_guilds (channel_id, guild_id, channel_type, verified_at) " +
          "VALUES (?, ?, ?, ?) " +
          "ON CONFLICT(channel_id) DO UPDATE SET guild_id = excluded.guild_id, channel_type = excluded.channel_type, verified_at = excluded.verified_at",
      ).bind(channelId, guildId, channelType, nowSec),
    );
  }

  if (guildId.length > 0) {
    const binding = await lookupActiveBinding(env.DB, "discord", guildId);
    if (binding !== null) {
      const memberObj = isRecord(payload["member"]) ? payload["member"] : null;
      const memberUser = memberObj !== null && isRecord(memberObj["user"]) ? memberObj["user"] : null;
      const rootUser = isRecord(payload["user"]) ? payload["user"] : null;
      const userObj = memberUser ?? rootUser;
      const senderId = userObj !== null ? readStringField(userObj, "id") : undefined;
      const senderName = userObj !== null ? readStringField(userObj, "username") : undefined;
      const interactionToken = readStringField(payload, "token");
      const applicationId = readStringField(payload, "application_id");
      const dataObj = isRecord(payload["data"]) ? payload["data"] : null;
      const commandName = dataObj !== null ? readStringField(dataObj, "name") : undefined;

      const normalized: NormalizedInboundEvent = {
        platform: "discord",
        kind: "interaction",
        externalScopeId: guildId,
        connectionId: binding.connection_id,
        dedupKey,
        ...(channelId !== undefined ? { channelId } : {}),
        ...(senderId !== undefined ? { senderId } : {}),
        ...(senderName !== undefined ? { senderName } : {}),
        ...(commandName !== undefined ? { text: `/${commandName}` } : {}),
        interactionId,
        ...(interactionToken !== undefined ? { interactionToken } : {}),
        ...(applicationId !== undefined ? { applicationId } : {}),
        attachments: extractDiscordAttachments(payload),
        receivedAt: nowSec,
      };
      await deliverToHostHub(env, binding.host_node_id, normalized, nowSec, extraStmts);
    } else if (extraStmts.length > 0) {
      await env.DB.batch(extraStmts);
    }
  }

  return jsonResponse({ type: interactionType === 3 ? 6 : 5 });
}

function extractTelegramAttachments(message: Record<string, unknown>): NormalizedAttachmentRef[] {
  const out: NormalizedAttachmentRef[] = [];
  const addMedia = (
    obj: Record<string, unknown>,
    defaultMime?: string,
    defaultName?: string,
  ): void => {
    const fileId = readStringField(obj, "file_id");
    if (fileId === undefined || fileId.length === 0) {
      return;
    }
    const fileName = readStringField(obj, "file_name") ?? defaultName;
    const mimeType = readStringField(obj, "mime_type") ?? defaultMime;
    const sizeRaw = obj["file_size"];
    const sizeBytes = typeof sizeRaw === "number" && Number.isFinite(sizeRaw) ? sizeRaw : undefined;
    // Managed Telegram NEVER constructs file/bot<TOKEN> URLs; metadata-only!
    out.push({
      fileId,
      ...(fileName !== undefined ? { fileName } : {}),
      ...(mimeType !== undefined ? { mimeType } : {}),
      ...(sizeBytes !== undefined ? { sizeBytes } : {}),
      managedDownloadUnsupported: true,
    });
  };

  if (isRecord(message["document"])) {
    addMedia(message["document"]);
  }
  if (Array.isArray(message["photo"]) && message["photo"].length > 0) {
    const largest = message["photo"][message["photo"].length - 1];
    if (isRecord(largest)) {
      addMedia(largest, "image/jpeg", "photo.jpg");
    }
  }
  if (isRecord(message["audio"])) {
    addMedia(message["audio"], "audio/mpeg");
  }
  if (isRecord(message["video"])) {
    addMedia(message["video"], "video/mp4");
  }
  if (isRecord(message["voice"])) {
    addMedia(message["voice"], "audio/ogg", "voice.ogg");
  }
  return out;
}

interface PendingDeepLinkRow {
  readonly nonce: string;
  readonly account_id: string;
  readonly host_node_id: string;
  readonly connection_id: string;
  readonly bot_id: string;
  readonly expires_at: number;
}

function extractTelegramChatTitle(
  chatObj: Record<string, unknown> | null,
  fromObj: Record<string, unknown> | null,
): string {
  const title = chatObj !== null ? readStringField(chatObj, "title")?.trim() : undefined;
  if (title !== undefined && title.length > 0) {
    return title;
  }
  const firstName =
    (chatObj !== null ? readStringField(chatObj, "first_name")?.trim() : undefined) ??
    (fromObj !== null ? readStringField(fromObj, "first_name")?.trim() : undefined);
  const lastName =
    (chatObj !== null ? readStringField(chatObj, "last_name")?.trim() : undefined) ??
    (fromObj !== null ? readStringField(fromObj, "last_name")?.trim() : undefined);
  const fullName = [firstName, lastName]
    .filter((part): part is string => part !== undefined && part.length > 0)
    .join(" ");
  if (fullName.length > 0) {
    return fullName;
  }
  const chatUsername = chatObj !== null ? readStringField(chatObj, "username")?.trim() : undefined;
  if (chatUsername !== undefined && chatUsername.length > 0) {
    return `@${chatUsername}`;
  }
  const fromUsername = fromObj !== null ? readStringField(fromObj, "username")?.trim() : undefined;
  if (fromUsername !== undefined && fromUsername.length > 0) {
    return `@${fromUsername}`;
  }
  return "";
}

export async function handleTelegramWebhook(
  request: Request,
  env: Env,
  runtime: WebhookRuntime,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const expectedSecret = env.TELEGRAM_WEBHOOK_SECRET?.trim() ?? "";
  if (expectedSecret.length === 0) {
    throw new BridgeError(503, "telegram_unconfigured", "TELEGRAM_WEBHOOK_SECRET is not configured");
  }
  const presentedSecret = request.headers.get("x-telegram-bot-api-secret-token") ?? "";
  if (presentedSecret.length === 0 || !constantTimeEqualText(presentedSecret, expectedSecret)) {
    throw new BridgeError(401, "invalid_secret_token", "Invalid Telegram webhook secret token");
  }

  let update: unknown;
  try {
    update = JSON.parse(rawBody);
  } catch {
    throw new BridgeError(400, "invalid_json", "Invalid Telegram update JSON");
  }
  if (!isRecord(update)) {
    throw new BridgeError(400, "invalid_json", "Expected Telegram update object");
  }

  const updateIdRaw = update["update_id"];
  if (typeof updateIdRaw !== "number" || !Number.isInteger(updateIdRaw)) {
    throw new BridgeError(400, "missing_update_id", "Telegram update missing integer update_id");
  }

  const nowSec = runtime.nowSec();
  const dedupKey = `telegram:update:${updateIdRaw}`;
  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return jsonResponse({ ok: true, duplicate: true });
  }

  const managedBotPayload = extractManagedBotUpdate(update);
  if (managedBotPayload !== null) {
    const binding = await lookupActiveBinding(env.DB, "telegram", managedBotPayload.chatId);
    if (binding === null) return jsonResponse({ ok: true, routed: false });
    await claimChannelBinding(
      env.DB,
      "telegram",
      `managed_bot:${managedBotPayload.managedBotId}`,
      binding.account_id,
      binding.host_node_id,
      binding.connection_id,
      nowSec,
    );
    const normalized = buildManagedBotInboundEvent(managedBotPayload, binding.connection_id, dedupKey, nowSec);
    const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
    return jsonResponse(delivery.duplicate ? { ok: true, duplicate: true } : { ok: true, delivered: delivery.delivered, queued: delivery.queued });
  }
  if (isRecord(update["managed_bot"])) return jsonResponse({ ok: true, ignored: true });

  const messageObj = isRecord(update["message"])
    ? update["message"]
    : isRecord(update["edited_message"])
      ? update["edited_message"]
      : null;
  const callbackQuery = isRecord(update["callback_query"]) ? update["callback_query"] : null;

  if (messageObj !== null) {
    const chatObj = isRecord(messageObj["chat"]) ? messageObj["chat"] : null;
    const chatIdRaw = chatObj !== null ? chatObj["id"] : undefined;
    if (typeof chatIdRaw !== "number" && typeof chatIdRaw !== "string") {
      return jsonResponse({ ok: true, ignored: true });
    }
    const chatId = String(chatIdRaw);
    const text = readStringField(messageObj, "text") ?? readStringField(messageObj, "caption") ?? "";

    // Single-transaction atomic /start <nonce> redemption deriving chat_id solely from verified Telegram update.
    const startMatch = /^\/start(?:@[A-Za-z0-9_]+)?\s+([A-Za-z0-9_-]{1,64})$/.exec(text.trim());
    if (startMatch !== null) {
      const nonce = startMatch[1] ?? "";
      const stateSecret = env.BRIDGE_STATE_SECRET?.trim() ?? "";
      const validNonceSig =
        stateSecret.length >= 16 && (await verifyTelegramDeepLinkNonce(stateSecret, nonce));
      if (!validNonceSig) {
        return jsonResponse({ ok: true, redeemed: false, reason: "invalid_nonce" });
      }
      const spentNonceKey = `tg-deeplink:${nonce}`;
      const spentRow = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
        .bind(spentNonceKey)
        .first<{ readonly nonce: string }>();
      if (spentRow !== null) {
        return jsonResponse({ ok: true, redeemed: false, reason: "nonce_replayed" });
      }
      const pending = await env.DB.prepare(
        "SELECT nonce, account_id, host_node_id, connection_id, bot_id, expires_at " +
          "FROM pending_deeplinks WHERE nonce = ? AND expires_at > ?",
      )
        .bind(nonce, nowSec)
        .first<PendingDeepLinkRow>();
      if (pending === null) {
        return jsonResponse({ ok: true, redeemed: false, reason: "nonce_not_found" });
      }

      const existingBinding = await lookupAnyBinding(env.DB, "telegram", chatId);
      if (
        existingBinding !== null &&
        existingBinding.status === "active" &&
        existingBinding.account_id !== pending.account_id
      ) {
        throw new BridgeError(
          409,
          "scope_already_bound",
          "Platform scope is already bound to another GOAT account",
        );
      }
      const nextVersion = existingBinding !== null ? existingBinding.version + 1 : 1;

      const fromObj = isRecord(messageObj["from"]) ? messageObj["from"] : null;
      const telegramUserId =
        fromObj !== null &&
        (typeof fromObj["id"] === "number" || typeof fromObj["id"] === "string")
          ? String(fromObj["id"])
          : "";
      const chatTitle = extractTelegramChatTitle(chatObj, fromObj);
      const botUsername = env.TELEGRAM_BOT_USERNAME?.trim() ?? "";
      const handoffCode = randomBase64Url(24);
      const handoffExpiresAt = nowSec + TELEGRAM_HANDOFF_TTL_SECS;

      const boundFrame: DeliverableBridgeHostFrame = {
        type: "telegram_deeplink_bound",
        deliveryId: randomBase64Url(18),
        platform: "telegram",
        connectionId: pending.connection_id,
        dedupKey,
        nonce,
        handoffCode,
        chatId,
        telegramUserId,
        chatTitle,
        botId: pending.bot_id,
        botUsername,
        bindingVersion: nextVersion,
        boundAt: nowSec,
      };

      const bindingStmt =
        existingBinding === null
          ? env.DB.prepare(
              "INSERT INTO channel_bindings " +
                "(platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at) " +
                "VALUES ('telegram', ?, ?, ?, ?, 'active', 1, ?, ?)",
            ).bind(
              chatId,
              pending.account_id,
              pending.host_node_id,
              pending.connection_id,
              nowSec,
              nowSec,
            )
          : env.DB.prepare(
              "UPDATE channel_bindings " +
                "SET account_id = ?, host_node_id = ?, connection_id = ?, status = 'active', version = version + 1, updated_at = ? " +
                "WHERE platform = 'telegram' AND external_scope_id = ? AND version = ? AND (account_id = ? OR status != 'active')",
            ).bind(
              pending.account_id,
              pending.host_node_id,
              pending.connection_id,
              nowSec,
              chatId,
              existingBinding.version,
              pending.account_id,
            );

      // Single atomic SQLite/D1 batch transaction:
      // 1) strict spent_nonces INSERT guarantees single winner across concurrent /start updates;
      // 2) strict webhook_dedup INSERT guarantees atomic dedup with delivery;
      // 3) binding INSERT/guarded UPDATE + NOT NULL subquery in telegram_bound_handoffs aborts if
      //    another account concurrently claimed the chat;
      // 4) pending_deeplinks delete + handoff + pending_webhook_deliveries commit all-or-nothing.
      try {
        await env.DB.batch([
          env.DB.prepare(
            "INSERT INTO spent_nonces (nonce, purpose, expires_at, spent_at) VALUES (?, ?, ?, ?)",
          ).bind(spentNonceKey, "telegram_deeplink", pending.expires_at + 3600, nowSec),
          prepareStrictWebhookDedup(env.DB, dedupKey, "telegram", nowSec),
          bindingStmt,
          env.DB.prepare("DELETE FROM pending_deeplinks WHERE nonce = ?").bind(nonce),
          env.DB.prepare(
            "INSERT INTO telegram_bound_handoffs " +
              "(handoff_code, nonce, account_id, host_node_id, connection_id, bot_id, chat_id, telegram_user_id, chat_title, bot_username, binding_version, bound_at, expires_at) " +
              "VALUES (?, ?, ?, ?, ?, ?, " +
              "(SELECT external_scope_id FROM channel_bindings WHERE platform = 'telegram' AND external_scope_id = ? AND account_id = ? AND host_node_id = ? AND status = 'active' AND version = ?), " +
              "?, ?, ?, ?, ?, ?)",
          ).bind(
            handoffCode,
            nonce,
            pending.account_id,
            pending.host_node_id,
            pending.connection_id,
            pending.bot_id,
            chatId,
            pending.account_id,
            pending.host_node_id,
            nextVersion,
            telegramUserId,
            chatTitle,
            botUsername,
            nextVersion,
            nowSec,
            handoffExpiresAt,
          ),
          preparePendingWebhookDelivery(env.DB, pending.host_node_id, "telegram", boundFrame, nowSec),
        ]);
      } catch {
        const nowSpent = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
          .bind(spentNonceKey)
          .first<{ readonly nonce: string }>()
          .catch(() => null);
        if (nowSpent !== null) {
          return jsonResponse({ ok: true, redeemed: false, reason: "nonce_replayed" });
        }
        if (await isWebhookDedupRecorded(env.DB, dedupKey).catch(() => false)) {
          return jsonResponse({ ok: true, duplicate: true });
        }
        const currentBinding = await lookupActiveBinding(env.DB, "telegram", chatId).catch(() => null);
        if (currentBinding !== null && currentBinding.account_id !== pending.account_id) {
          throw new BridgeError(
            409,
            "scope_already_bound",
            "Platform scope is already bound to another GOAT account",
          );
        }
        throw new BridgeError(
          503,
          "delivery_unavailable",
          "Failed to atomically commit Telegram binding and handoff",
        );
      }

      const delivery = await pushFrameToHostHub(env, pending.host_node_id, boundFrame);
      return jsonResponse({
        ok: true,
        redeemed: true,
        chatId,
        handoffCode,
        telegramUserId,
        chatTitle,
        delivered: delivery.delivered,
        queued: delivery.queued,
      });
    }

    const binding = await lookupActiveBinding(env.DB, "telegram", chatId);
    if (binding === null) {
      return jsonResponse({ ok: true, routed: false });
    }

    const fromObj = isRecord(messageObj["from"]) ? messageObj["from"] : null;
    const senderId =
      fromObj !== null && (typeof fromObj["id"] === "number" || typeof fromObj["id"] === "string")
        ? String(fromObj["id"])
        : undefined;
    const senderName = fromObj !== null ? readStringField(fromObj, "username") : undefined;
    const msgId =
      typeof messageObj["message_id"] === "number" ? String(messageObj["message_id"]) : undefined;
    const threadId =
      typeof messageObj["message_thread_id"] === "number"
        ? String(messageObj["message_thread_id"])
        : undefined;

    const managedBotMsg = extractManagedBotServiceMessage(messageObj, chatId, senderId, senderName, msgId);
    if (managedBotMsg !== null) {
      await claimChannelBinding(
        env.DB,
        "telegram",
        `managed_bot:${managedBotMsg.managedBotId}`,
        binding.account_id,
        binding.host_node_id,
        binding.connection_id,
        nowSec,
      );
      const normalized = buildManagedBotInboundEvent(managedBotMsg, binding.connection_id, dedupKey, nowSec);
      const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
      return jsonResponse(delivery.duplicate ? { ok: true, duplicate: true } : { ok: true, delivered: delivery.delivered, queued: delivery.queued });
    }
    if (isRecord(messageObj["managed_bot_created"])) return jsonResponse({ ok: true, ignored: true });

    const normalized: NormalizedInboundEvent = {
      platform: "telegram",
      kind: "message",
      externalScopeId: chatId,
      connectionId: binding.connection_id,
      dedupKey,
      channelId: chatId,
      ...(threadId !== undefined ? { threadId } : {}),
      ...(msgId !== undefined ? { messageId: msgId } : {}),
      ...(senderId !== undefined ? { senderId } : {}),
      ...(senderName !== undefined ? { senderName } : {}),
      ...(text.length > 0 ? { text } : {}),
      attachments: extractTelegramAttachments(messageObj),
      receivedAt: nowSec,
    };
    const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
    if (delivery.duplicate) {
      return jsonResponse({ ok: true, duplicate: true });
    }
    return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
  }

  if (callbackQuery !== null) {
    const cbMsg = isRecord(callbackQuery["message"]) ? callbackQuery["message"] : null;
    const cbChat = cbMsg !== null && isRecord(cbMsg["chat"]) ? cbMsg["chat"] : null;
    const chatIdRaw = cbChat !== null ? cbChat["id"] : undefined;
    if (typeof chatIdRaw !== "number" && typeof chatIdRaw !== "string") {
      return jsonResponse({ ok: true, ignored: true });
    }
    const chatId = String(chatIdRaw);
    const binding = await lookupActiveBinding(env.DB, "telegram", chatId);
    if (binding === null) {
      return jsonResponse({ ok: true, routed: false });
    }
    const fromObj = isRecord(callbackQuery["from"]) ? callbackQuery["from"] : null;
    const senderId =
      fromObj !== null && (typeof fromObj["id"] === "number" || typeof fromObj["id"] === "string")
        ? String(fromObj["id"])
        : undefined;
    const cbId = readStringField(callbackQuery, "id");
    const cbData = readStringField(callbackQuery, "data");
    const normalized: NormalizedInboundEvent = {
      platform: "telegram",
      kind: "interaction",
      externalScopeId: chatId,
      connectionId: binding.connection_id,
      dedupKey,
      channelId: chatId,
      ...(senderId !== undefined ? { senderId } : {}),
      ...(cbId !== undefined ? { callbackQueryId: cbId } : {}),
      ...(cbData !== undefined ? { text: cbData } : {}),
      attachments: [],
      receivedAt: nowSec,
    };
    const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
    if (delivery.duplicate) {
      return jsonResponse({ ok: true, duplicate: true });
    }
    return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
  }

  return jsonResponse({ ok: true, ignored: true });
}
