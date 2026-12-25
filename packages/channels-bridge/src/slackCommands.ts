import { jsonResponse, readBodyWithLimit, sha256Base64Url } from "./crypto.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
  type Env,
  type ExecutionContextLike,
  type NormalizedInboundEvent,
} from "./types.ts";
import {
  deliverToHostHub,
  isWebhookDedupRecorded,
  lookupActiveBinding,
  verifySlackSignature,
  type WebhookRuntime,
} from "./webhookDelivery.ts";

const SLACK_COMMAND_PUSH_TIMEOUT_MS = 1200;
const SLACK_NOT_CONNECTED =
  "This Slack workspace is not connected to GOAT. Open Settings > Channels > Slack in GOAT to connect it.";

function ephemeralSlackReply(text: string): Response {
  return jsonResponse({ response_type: "ephemeral", text }, 200);
}

export async function handleSlackSlashCommandParams(
  params: URLSearchParams,
  request: Request,
  env: Env,
  nowSec: number,
  ctx?: ExecutionContextLike,
): Promise<Response> {
  const command = (params.get("command") ?? "").trim();
  if (!command.startsWith("/") || command.length < 2) {
    throw new BridgeError(400, "invalid_command", "Missing or invalid Slack slash command");
  }

  const teamId = (params.get("team_id") ?? "").trim();
  const channelId = (params.get("channel_id") ?? "").trim();
  const userId = (params.get("user_id") ?? "").trim();
  const userName = (params.get("user_name") ?? "").trim();
  const text = (params.get("text") ?? "").trim();
  const triggerId = (params.get("trigger_id") ?? "").trim();
  const responseUrl = (params.get("response_url") ?? "").trim();
  const tsHeader = (request.headers.get("x-slack-request-timestamp") ?? "").trim();

  if (teamId.length === 0 || channelId.length === 0 || userId.length === 0) {
    return ephemeralSlackReply("Missing Slack workspace, channel, or user context for this command.");
  }

  let dedupKey: string;
  let messageRef: string;
  if (triggerId.length > 0) {
    dedupKey = `slack:command:${teamId}:${triggerId}`;
    messageRef = triggerId;
  } else {
    // response_url is a bearer capability token: hash only inside the preimage, never store plaintext.
    const digest = await sha256Base64Url(
      JSON.stringify([tsHeader, responseUrl, channelId, userId, command, text]),
    );
    dedupKey = `slack:command:${teamId}:h:${digest}`;
    messageRef = `cmd-${digest.slice(0, 16)}`;
  }

  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return ephemeralSlackReply("Command already received.");
  }

  const binding = await lookupActiveBinding(env.DB, "slack", teamId);
  if (binding === null) {
    return ephemeralSlackReply(SLACK_NOT_CONNECTED);
  }

  const commandText = text.length > 0 ? `${command} ${text}` : command;
  const normalized: NormalizedInboundEvent = {
    platform: "slack",
    kind: "slash_command",
    externalScopeId: teamId,
    connectionId: binding.connection_id,
    dedupKey,
    channelId,
    senderId: userId,
    ...(userName.length > 0 ? { senderName: userName } : {}),
    text: commandText,
    interactionId: messageRef,
    messageId: messageRef,
    attachments: [],
    receivedAt: nowSec,
  };

  const delivery = await deliverToHostHub(env, binding, normalized, nowSec, [], {
    pushTimeoutMs: SLACK_COMMAND_PUSH_TIMEOUT_MS,
    ...(ctx !== undefined ? { waitUntil: (p) => ctx.waitUntil(p) } : {}),
  });
  if (delivery.duplicate) {
    return ephemeralSlackReply("Command already received.");
  }
  if (delivery.unbound) {
    return ephemeralSlackReply(SLACK_NOT_CONNECTED);
  }
  if (delivery.delivered || delivery.timedOut) {
    return ephemeralSlackReply(`Received \`${command}\` — forwarding to GOAT…`);
  }
  return ephemeralSlackReply(`Queued \`${command}\` for GOAT (host offline). It will run once GOAT reconnects.`);
}

export async function handleSlackCommandsWebhook(
  request: Request,
  env: Env,
  runtime: WebhookRuntime,
  ctx?: ExecutionContextLike,
): Promise<Response> {
  const rawBody = await readBodyWithLimit(request, MAX_WEBHOOK_BODY_BYTES);
  const nowSec = runtime.nowSec();
  await verifySlackSignature(request, rawBody, env, nowSec);
  const params = new URLSearchParams(rawBody);
  return handleSlackSlashCommandParams(params, request, env, nowSec, ctx);
}
