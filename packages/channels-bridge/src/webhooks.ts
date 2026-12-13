import {
  isRecord,
  jsonResponse,
  readBodyWithLimit,
  readStringField,
  verifyEd25519RawHexSignature,
} from "./crypto.ts";
import { handleSlackSlashCommandParams } from "./slackCommands.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
  type D1PreparedStatement,
  type Env,
  type ExecutionContextLike,
  type NormalizedAttachmentRef,
  type NormalizedInboundEvent,
} from "./types.ts";
import {
  deliverToHostHub,
  isWebhookDedupRecorded,
  lookupActiveBinding,
  prepareStrictWebhookDedup,
  verifySlackSignature,
  WEBHOOK_TIMESTAMP_WINDOW_SECS,
  type WebhookRuntime,
} from "./webhookDelivery.ts";

export { handleTelegramWebhook } from "./telegramWebhook.ts";
export type { WebhookRuntime };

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

  if (eventType !== "message" && eventType !== "app_mention") {
    return jsonResponse({ ok: true, ignored: true });
  }
  const subtype = readStringField(eventObj, "subtype");
  const botId = readStringField(eventObj, "bot_id");
  const appId = readStringField(eventObj, "app_id");
  if (
    eventObj["hidden"] === true ||
    botId !== undefined ||
    (eventObj["bot_profile"] !== undefined && eventObj["bot_profile"] !== null) ||
    appId !== undefined ||
    subtype === "bot_message" ||
    (subtype !== undefined && subtype !== "file_share")
  ) {
    return jsonResponse({ ok: true, ignored: true });
  }

  const threadId = readStringField(eventObj, "thread_ts");
  const clientMsgId = readStringField(eventObj, "client_msg_id");
  const channelType = readStringField(eventObj, "channel_type");
  const senderId = readStringField(eventObj, "user");
  const text = readStringField(eventObj, "text");
  const normalized: NormalizedInboundEvent = {
    platform: "slack",
    kind: "message",
    externalScopeId: teamId,
    connectionId: binding.connection_id,
    dedupKey,
    ...(eventType.length > 0 ? { eventType } : {}),
    ...(channelType !== undefined ? { channelType } : {}),
    ...(channelId !== undefined ? { channelId } : {}),
    ...(threadId !== undefined ? { threadId } : {}),
    ...(eventTs.length > 0 ? { messageId: eventTs } : {}),
    ...(clientMsgId !== undefined ? { clientMsgId } : {}),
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
  ctx?: ExecutionContextLike,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const nowSec = runtime.nowSec();
  await verifySlackSignature(request, rawBody, env, nowSec);

  let payloadStr = rawBody;
  const contentType = (request.headers.get("content-type") ?? "").toLowerCase();
  if (contentType.includes("application/x-www-form-urlencoded")) {
    const params = new URLSearchParams(rawBody);
    if (!params.has("payload") && params.has("command")) {
      return handleSlackSlashCommandParams(params, request, env, nowSec, ctx);
    }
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
