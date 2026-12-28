import {
  isRecord,
  jsonResponse,
  readBodyWithLimit,
  readStringField,
  verifyEd25519RawHexSignature,
} from "./crypto.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
  type D1PreparedStatement,
  type Env,
  type NormalizedAttachmentRef,
  type NormalizedInboundEvent,
} from "./types.ts";
import {
  WEBHOOK_TIMESTAMP_WINDOW_SECS,
  deliverToHostHub,
  isWebhookDedupRecorded,
  lookupActiveBinding,
  type WebhookRuntime,
} from "./webhookDelivery.ts";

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

const DISCORD_INTERACTION_MAX_OPTION_DEPTH = 8;
const DISCORD_NOT_CONNECTED =
  "GOAT is not connected to this Discord server or account yet. Connect Discord in GOAT Settings > Channels first.";
const DISCORD_USER_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;

function collectDiscordOptionTokens(options: unknown, depth: number, out: string[]): void {
  if (!Array.isArray(options) || depth > DISCORD_INTERACTION_MAX_OPTION_DEPTH) {
    return;
  }
  for (const item of options) {
    if (!isRecord(item)) {
      continue;
    }
    const optType = typeof item["type"] === "number" ? item["type"] : 0;
    // SUB_COMMAND_GROUP (2) or SUB_COMMAND (1): keep name and recurse into nested options.
    if (optType === 1 || optType === 2) {
      const subName = readStringField(item, "name")?.trim();
      if (subName !== undefined && subName.length > 0) {
        out.push(subName);
      }
      collectDiscordOptionTokens(item["options"], depth + 1, out);
      continue;
    }
    // Skip ATTACHMENT (11) raw snowflake IDs; metadata is carried in `attachments`.
    if (optType === 11) {
      continue;
    }
    const val = item["value"];
    if (typeof val === "string") {
      const trimmed = val.trim();
      if (trimmed.length > 0) {
        out.push(trimmed);
      }
    } else if (typeof val === "number" && Number.isFinite(val)) {
      out.push(String(val));
    } else if (typeof val === "boolean") {
      out.push(val ? "true" : "false");
    }
  }
}

function collectDiscordModalValues(components: unknown, depth: number, out: string[]): void {
  if (!Array.isArray(components) || depth > DISCORD_INTERACTION_MAX_OPTION_DEPTH) {
    return;
  }
  for (const item of components) {
    if (!isRecord(item)) {
      continue;
    }
    const val = readStringField(item, "value")?.trim();
    if (val !== undefined && val.length > 0) {
      out.push(val);
    }
    if (Array.isArray(item["components"])) {
      collectDiscordModalValues(item["components"], depth + 1, out);
    }
    // Discord Modal Label component (type 18) holds a single nested `component`.
    if (isRecord(item["component"])) {
      collectDiscordModalValues([item["component"]], depth + 1, out);
    }
  }
}

function extractDiscordInteractionText(
  interactionType: number,
  dataObj: Record<string, unknown> | null,
): string | undefined {
  if (dataObj === null) {
    return undefined;
  }
  if (interactionType === 2) {
    const commandName = readStringField(dataObj, "name")?.trim() ?? "";
    if (commandName.length === 0) {
      return undefined;
    }
    const tokens: string[] = [`/${commandName}`];
    collectDiscordOptionTokens(dataObj["options"], 0, tokens);
    return tokens.join(" ");
  }
  if (interactionType === 3) {
    const customId = readStringField(dataObj, "custom_id")?.trim() ?? "";
    const values = Array.isArray(dataObj["values"])
      ? dataObj["values"]
          .filter((v): v is string => typeof v === "string")
          .map((v) => v.trim())
          .filter((v) => v.length > 0)
      : [];
    const parts = [...(customId.length > 0 ? [customId] : []), ...values];
    return parts.length > 0 ? parts.join(" ") : undefined;
  }
  if (interactionType === 5) {
    const customId = readStringField(dataObj, "custom_id")?.trim() ?? "";
    const values: string[] = [];
    collectDiscordModalValues(dataObj["components"], 0, values);
    const parts = [...(customId.length > 0 ? [customId] : []), ...values];
    return parts.length > 0 ? parts.join(" ") : undefined;
  }
  return undefined;
}

function buildDiscordDeferralResponse(
  interactionType: number,
  commandName: string | undefined,
): Response {
  if (interactionType === 3) {
    return jsonResponse({ type: 6 });
  }
  if (interactionType === 2 && commandName?.trim().toLowerCase() === "link") {
    return jsonResponse({ type: 5, data: { flags: 64 } });
  }
  return jsonResponse({ type: 5 });
}

function buildDiscordEphemeralReply(content: string): Response {
  return jsonResponse({
    type: 4,
    data: {
      flags: 64,
      content,
    },
  });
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
  if (interactionType === 4) {
    return jsonResponse({ type: 8, data: { choices: [] } });
  }
  if (interactionType !== 2 && interactionType !== 3 && interactionType !== 5) {
    throw new BridgeError(400, "unsupported_interaction_type", "Unsupported Discord interaction type");
  }

  const interactionId = readStringField(payload, "id")?.trim() ?? "";
  if (interactionId.length === 0) {
    throw new BridgeError(400, "missing_interaction_id", "Discord interaction missing id");
  }
  const dataObj = isRecord(payload["data"]) ? payload["data"] : null;
  const commandName = dataObj !== null ? readStringField(dataObj, "name")?.trim() : undefined;

  const dedupKey = `discord:interaction:${interactionId}`;
  if (await isWebhookDedupRecorded(env.DB, dedupKey)) {
    return buildDiscordDeferralResponse(interactionType, commandName);
  }

  const guildId = readStringField(payload, "guild_id")?.trim() ?? "";
  const channelId = readStringField(payload, "channel_id")?.trim();
  const channelObj = isRecord(payload["channel"]) ? payload["channel"] : null;
  const channelTypeRaw = channelObj !== null ? channelObj["type"] : undefined;
  const channelName = channelObj !== null ? readStringField(channelObj, "name")?.trim() : undefined;
  const channelType = typeof channelTypeRaw === "number" ? channelTypeRaw : 0;

  const memberObj = isRecord(payload["member"]) ? payload["member"] : null;
  const memberUser = memberObj !== null && isRecord(memberObj["user"]) ? memberObj["user"] : null;
  const rootUser = isRecord(payload["user"]) ? payload["user"] : null;
  const userObj = memberUser ?? rootUser;
  const senderId = userObj !== null ? readStringField(userObj, "id")?.trim() : undefined;
  const senderName = userObj !== null ? readStringField(userObj, "username")?.trim() : undefined;

  let binding = null;
  let externalScopeId = "";
  const isDirectMessage = guildId.length === 0;
  const extraStmts: D1PreparedStatement[] = [];

  if (!isDirectMessage) {
    binding = await lookupActiveBinding(env.DB, "discord", guildId);
    externalScopeId = guildId;
    if (binding !== null && channelId !== undefined && channelId.length > 0) {
      extraStmts.push(
        env.DB.prepare(
          "INSERT INTO discord_channel_guilds (channel_id, guild_id, channel_type, verified_at) " +
            "VALUES (?, ?, ?, ?) " +
            "ON CONFLICT(channel_id) DO UPDATE SET guild_id = excluded.guild_id, channel_type = excluded.channel_type, verified_at = excluded.verified_at",
        ).bind(channelId, guildId, channelType, nowSec),
      );
    }
  } else {
    const contextRaw = payload["context"];
    const validBotDmContext = contextRaw === undefined || contextRaw === 1;
    const validBotDmChannel = channelTypeRaw === undefined || channelTypeRaw === 1;
    if (!validBotDmContext || !validBotDmChannel) {
      return buildDiscordEphemeralReply(
        "GOAT Discord slash commands are supported in servers and 1:1 direct messages with GOAT, not group DMs.",
      );
    }
    if (senderId !== undefined && DISCORD_USER_ID_RE.test(senderId)) {
      externalScopeId = `user:${senderId}`;
      binding = await lookupActiveBinding(env.DB, "discord", externalScopeId);
    }
  }

  if (binding === null) {
    return buildDiscordEphemeralReply(DISCORD_NOT_CONNECTED);
  }

  const interactionToken = readStringField(payload, "token");
  const applicationId = readStringField(payload, "application_id");
  const text = extractDiscordInteractionText(interactionType, dataObj);

  const normalized: NormalizedInboundEvent = {
    platform: "discord",
    kind: "interaction",
    externalScopeId,
    ...(guildId.length > 0 ? { guildId } : {}),
    isDirectMessage,
    connectionId: binding.connection_id,
    dedupKey,
    ...(channelId !== undefined ? { channelId } : {}),
    ...(channelName ? { channelName } : {}),
    ...(senderId !== undefined ? { senderId } : {}),
    ...(senderName !== undefined ? { senderName } : {}),
    ...(text !== undefined ? { text } : {}),
    interactionId,
    ...(interactionToken !== undefined ? { interactionToken } : {}),
    ...(applicationId !== undefined ? { applicationId } : {}),
    attachments: extractDiscordAttachments(payload),
    receivedAt: nowSec,
  };
  const delivery = await deliverToHostHub(env, binding, normalized, nowSec, extraStmts);
  if (delivery.unbound) {
    return buildDiscordEphemeralReply(DISCORD_NOT_CONNECTED);
  }

  return buildDiscordDeferralResponse(interactionType, commandName);
}
