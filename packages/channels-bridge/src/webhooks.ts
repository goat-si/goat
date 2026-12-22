import {
  isRecord,
  jsonResponse,
  readBodyWithLimit,
  readStringField,
} from "./crypto.ts";
import { handleSlackSlashCommandParams } from "./slackCommands.ts";
import { parseSlackClick, parseSlackSessionStopped } from "./slackAgentEvents.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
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

  const stopped = eventType === "agent_session_stopped" ? parseSlackSessionStopped(eventObj) : null;
  if (stopped !== null) {
    const delivery = await deliverToHostHub(
      env,
      binding.host_node_id,
      {
        platform: "slack",
        kind: "agent_session_stopped",
        externalScopeId: teamId,
        connectionId: binding.connection_id,
        dedupKey,
        ...stopped,
        attachments: [],
        receivedAt: nowSec,
      },
      nowSec,
    );
    if (delivery.duplicate) {
      return jsonResponse({ ok: true, duplicate: true });
    }
    return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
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
    ...parseSlackClick(payload),
    attachments: [],
    receivedAt: nowSec,
  };
  const delivery = await deliverToHostHub(env, binding.host_node_id, normalized, nowSec);
  if (delivery.duplicate) {
    return jsonResponse({ ok: true, duplicate: true });
  }
  return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
}
