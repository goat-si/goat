import { authenticateHostRequest, type AuthRuntime } from "./auth.ts";
import { isRecord, jsonResponse, parseJsonBody, readStringField } from "./crypto.ts";
import { discordId } from "./discordTools.ts";
import { BridgeError, type Env, type Platform } from "./types.ts";

const MAX_OUTBOUND_JSON_BYTES = 64 * 1024;

const DISCORD_BINARY_FIELDS = [
  "files",
  "attachments",
  "fileBytes",
  "fileBase64",
  "binary",
  "blob",
] as const;

const TELEGRAM_BINARY_FIELDS = [
  "files",
  "attachments",
  "document",
  "photo",
  "audio",
  "video",
  "voice",
  "video_note",
  "animation",
  "media",
  "fileBytes",
  "fileBase64",
  "binary",
] as const;

const TELEGRAM_ALLOWED_METHODS = new Set([
  "sendMessage",
  "sendMessageDraft",
  "editMessageText",
  "deleteMessage",
  "sendChatAction",
  "answerCallbackQuery",
  "getManagedBotToken",
]);

// `can_stop` stays out: its button answers with an update the bridge does not route, so it would do nothing.
const TELEGRAM_DRAFT_FIELDS: Readonly<Record<string, (value: unknown) => boolean>> = {
  chat_id: () => true, // Always replaced with the verified chat.
  draft_id: (value) => Number.isSafeInteger(value) && value !== 0,
  text: (value) => typeof value === "string",
  message_thread_id: (value) => Number.isSafeInteger(value) && Number(value) > 0,
  parse_mode: (value) => typeof value === "string",
  entities: (value) => Array.isArray(value),
};

/** Drafts exist only in private chats, whose ids are positive numbers. */
function assertTelegramDraft(chatId: string, payload: Record<string, unknown>): void {
  if (!/^[1-9]\d*$/.test(chatId)) {
    throw new BridgeError(400, "invalid_draft_chat", "sendMessageDraft is only supported in private chats");
  }
  const refused = Object.keys(payload).find(
    (key) => !Object.hasOwn(TELEGRAM_DRAFT_FIELDS, key) || !TELEGRAM_DRAFT_FIELDS[key]?.(payload[key]),
  );
  if (refused !== undefined || payload["draft_id"] === undefined) {
    throw new BridgeError(
      400,
      "invalid_draft_request",
      `sendMessageDraft has a missing, malformed or unsupported field '${refused ?? "draft_id"}'`,
    );
  }
}

/** Builds a Telegram Bot API 9.6 `ReplyKeyboardMarkup` with a `KeyboardButtonRequestManagedBot` button. */
function buildManagedBotRequestMarkup(params: {
  readonly requestId: number;
  readonly buttonText: string;
  readonly suggestedName?: string;
  readonly suggestedUsername?: string;
}): Record<string, unknown> {
  const requestManagedBot: Record<string, unknown> = {
    request_id: params.requestId,
    ...(params.suggestedName ? { suggested_name: params.suggestedName } : {}),
    ...(params.suggestedUsername ? { suggested_username: params.suggestedUsername } : {}),
  };
  return {
    keyboard: [
      [
        {
          text: params.buttonText,
          request_managed_bot: requestManagedBot,
        },
      ],
    ],
    resize_keyboard: true,
    one_time_keyboard: true,
  };
}

function rejectBinaryContentType(request: Request): void {
  const ct = (request.headers.get("content-type") ?? "").toLowerCase();
  if (
    ct.includes("multipart/form-data") ||
    ct.includes("application/octet-stream")
  ) {
    throw new BridgeError(
      422,
      "unsupported_managed_outbound_attachment",
      "Managed bridge outbound relay enforces 0 B file egress; binary uploads are forbidden",
    );
  }
}

function rejectBinaryFields(
  obj: Record<string, unknown>,
  fields: readonly string[],
): void {
  for (const field of fields) {
    const val = obj[field];
    if (val !== undefined && val !== null) {
      if (Array.isArray(val) && val.length === 0) {
        continue;
      }
      throw new BridgeError(
        422,
        "unsupported_managed_outbound_attachment",
        `Managed bridge outbound relay rejects binary/file field '${field}' (0 B file egress)`,
      );
    }
  }
}

async function assertHostOwnsScope(
  env: Env,
  platform: Platform,
  externalScopeId: string,
  accountId: string,
  hostNodeId: string,
): Promise<void> {
  const row = await env.DB.prepare(
    "SELECT external_scope_id FROM channel_bindings " +
      "WHERE platform = ? AND external_scope_id = ? AND account_id = ? AND host_node_id = ? AND status = 'active'",
  )
    .bind(platform, externalScopeId, accountId, hostNodeId)
    .first<{ readonly external_scope_id: string }>();

  if (row === null) {
    throw new BridgeError(
      403,
      "scope_not_owned",
      `Host does not own active binding for ${platform}:${externalScopeId}`,
    );
  }
}

async function verifyDiscordChannelBelongsToGuild(
  env: Env,
  botToken: string,
  channelId: string,
  expectedGuildId: string,
  accountId: string,
  runtime: AuthRuntime,
): Promise<void> {
  const cached = await env.DB.prepare(
    "SELECT guild_id FROM discord_channel_guilds WHERE channel_id = ?",
  )
    .bind(channelId)
    .first<{ readonly guild_id: string }>();

  if (cached !== null) {
    if (cached.guild_id !== expectedGuildId) {
      throw new BridgeError(
        403,
        "channel_guild_mismatch",
        "Target Discord channel does not belong to the authorized guild",
      );
    }
    return;
  }

  const resp = await runtime.fetch(
    `https://discord.com/api/v10/channels/${encodeURIComponent(channelId)}`,
    {
      method: "GET",
      headers: {
        authorization: `Bot ${botToken}`,
        accept: "application/json",
      },
    },
  );
  if (!resp.ok) {
    throw new BridgeError(
      403,
      "channel_guild_mismatch",
      "Unable to verify Discord channel guild membership",
    );
  }
  const channelJson: unknown = await resp.json();
  if (!isRecord(channelJson)) {
    throw new BridgeError(403, "channel_guild_mismatch", "Invalid Discord channel lookup response");
  }
  const resolvedGuildId = readStringField(channelJson, "guild_id")?.trim() ?? "";
  const channelTypeRaw = channelJson["type"];
  const channelType = typeof channelTypeRaw === "number" ? channelTypeRaw : 0;

  if (resolvedGuildId.length > 0) {
    // The account can be deleted during the lookup: cache only for a server it still has bound.
    await env.DB.prepare(
      "INSERT INTO discord_channel_guilds (channel_id, guild_id, channel_type, verified_at) " +
        "SELECT ?, ?, ?, ? WHERE EXISTS " +
        "(SELECT 1 FROM channel_bindings WHERE platform = 'discord' AND external_scope_id = ? AND account_id = ?) " +
        "ON CONFLICT(channel_id) DO UPDATE SET guild_id = excluded.guild_id, channel_type = excluded.channel_type, verified_at = excluded.verified_at",
    )
      .bind(channelId, resolvedGuildId, channelType, runtime.nowSec(), resolvedGuildId, accountId)
      .run();
  }

  if (resolvedGuildId !== expectedGuildId) {
    throw new BridgeError(
      403,
      "channel_guild_mismatch",
      "Target Discord channel belongs to a different guild",
    );
  }
}

const DISCORD_INTERACTION_TOKEN_RE = /^[A-Za-z0-9._-]{16,512}$/;

/** The webhook calls that act on one interaction. Discord authenticates them by the interaction token alone. */
const DISCORD_INTERACTION_CALLS = new Map<
  string,
  { readonly method: "PATCH" | "POST" | "DELETE"; readonly path: string }
>([
  ["edit_interaction_original", { method: "PATCH", path: "/messages/@original" }],
  ["delete_interaction_original", { method: "DELETE", path: "/messages/@original" }],
  ["send_interaction_followup", { method: "POST", path: "" }],
]);

async function readUpstreamJson(response: Response): Promise<unknown> {
  const text = await response.text();
  try {
    return text.length > 0 ? JSON.parse(text) : null;
  } catch {
    return null;
  }
}

function scrubSecrets(raw: string, secrets: readonly string[]): string {
  let out = raw;
  for (const s of secrets) {
    if (s.length > 0) {
      out = out.replaceAll(s, "[REDACTED]");
    }
  }
  return out;
}

// Preserve the upstream refusal so the owning host can schedule its durable outbox.
// The bridge never retries a send. The host wire format uses whole seconds.
function discordFailure(response: Response, body: unknown, secrets: readonly string[]): Response {
  const error = isRecord(body) ? body : {};
  const code = error["code"];
  const bodyDelay = error["retry_after"];
  const headerDelay = Number(response.headers.get("retry-after"));
  const seconds = Math.max(
    typeof bodyDelay === "number" && Number.isFinite(bodyDelay) ? bodyDelay : 0,
    Number.isFinite(headerDelay) ? headerDelay : 0,
  );
  return jsonResponse(
    {
      error: "discord_upstream_error",
      upstreamStatus: response.status,
      ...(typeof code === "number" && Number.isSafeInteger(code) ? { upstreamCode: code } : {}),
      ...(seconds > 0 && (code === 40003 || response.status === 429)
        ? { retryAfterSecs: Math.min(300, Math.ceil(seconds)) }
        : {}),
      detail: scrubSecrets(readStringField(error, "message") ?? "Discord API error", secrets),
    },
    response.status >= 400 && response.status < 600 ? response.status : 502,
  );
}

/**
 * Null when GOAT's own bot wrote the message. Otherwise the answer to give back instead of deleting: a server can let the
 * shared bot delete anyone's messages, and a host must never reach those.
 */
async function refuseForeignDiscordMessage(
  messageUrl: string,
  channelId: string,
  messageId: string,
  clientId: string,
  botToken: string,
  runtime: AuthRuntime,
): Promise<Response | null> {
  const response = await runtime.fetch(messageUrl, {
    method: "GET",
    headers: { authorization: `Bot ${botToken}`, accept: "application/json" },
  });
  const message = await readUpstreamJson(response);
  if (!response.ok) {
    return discordFailure(response, message, [botToken]);
  }
  const author = isRecord(message) && isRecord(message["author"]) ? message["author"]["id"] : undefined;
  if (
    !isRecord(message) ||
    message["id"] !== messageId ||
    (message["channel_id"] !== undefined && message["channel_id"] !== channelId) ||
    typeof author !== "string"
  ) {
    throw new BridgeError(502, "invalid_discord_message", "Discord returned an unreadable message");
  }
  // A bot's user id is its application id.
  if (author !== clientId) {
    throw new BridgeError(403, "message_not_owned", "GOAT deletes only its own Discord messages");
  }
  return null;
}

export async function handleDiscordOutboundSend(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  rejectBinaryContentType(request);

  const body = await parseJsonBody<unknown>(request, MAX_OUTBOUND_JSON_BYTES);
  if (!isRecord(body)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  rejectBinaryFields(body, DISCORD_BINARY_FIELDS);

  const action = readStringField(body, "action")?.trim() || "send_message";
  const guildId = readStringField(body, "guildId")?.trim() ?? "";
  const externalScopeId = readStringField(body, "externalScopeId")?.trim() ?? "";

  const interactionCall = DISCORD_INTERACTION_CALLS.get(action);
  if (interactionCall !== undefined) {
    const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
    if (clientId.length === 0) {
      throw new BridgeError(503, "discord_unconfigured", "DISCORD_CLIENT_ID is not configured");
    }
    if (guildId.length > 0 && externalScopeId.length > 0 && guildId !== externalScopeId) {
      throw new BridgeError(400, "invalid_target", "Conflicting guildId and externalScopeId");
    }
    const scopeId = externalScopeId.length > 0 ? externalScopeId : guildId;
    if (scopeId.length === 0) {
      throw new BridgeError(400, "missing_target", "guildId or externalScopeId is required");
    }
    const rawAppId = body["applicationId"];
    if (rawAppId !== undefined && rawAppId !== null) {
      if (typeof rawAppId !== "string" || rawAppId.trim() !== clientId) {
        throw new BridgeError(400, "invalid_application_id", "applicationId does not match configured Discord app");
      }
    }
    const interactionToken = readStringField(body, "interactionToken")?.trim() ?? "";
    if (
      !DISCORD_INTERACTION_TOKEN_RE.test(interactionToken) ||
      interactionToken.includes("..")
    ) {
      throw new BridgeError(400, "invalid_interaction_token", "Missing or invalid Discord interaction token");
    }

    await assertHostOwnsScope(env, "discord", scopeId, identity.accountId, identity.nodeId);

    const content = readStringField(body, "content") ?? "";
    const payload: Record<string, unknown> = {
      content,
      allowed_mentions: isRecord(body["allowedMentions"])
        ? body["allowedMentions"]
        : { parse: [] },
    };
    if (Array.isArray(body["components"])) {
      payload["components"] = body["components"];
    }
    if (Array.isArray(body["embeds"])) {
      payload["embeds"] = body["embeds"];
    }
    if (action === "send_interaction_followup" && body["ephemeral"] === true) {
      payload["flags"] = 64;
    }

    const encodedClient = encodeURIComponent(clientId);
    const encodedToken = encodeURIComponent(interactionToken);
    // Discord interaction webhooks authenticate solely via interactionToken; omit Authorization: Bot.
    const upstreamResp = await runtime.fetch(
      `https://discord.com/api/v10/webhooks/${encodedClient}/${encodedToken}${interactionCall.path}`,
      interactionCall.method === "DELETE"
        ? { method: "DELETE" }
        : {
            method: interactionCall.method,
            headers: { "content-type": "application/json" },
            body: JSON.stringify(payload),
          },
    );

    if (upstreamResp.status === 204) {
      return jsonResponse({ ok: true });
    }
    const parsed = await readUpstreamJson(upstreamResp);
    if (!upstreamResp.ok) {
      return discordFailure(upstreamResp, parsed, [interactionToken, env.DISCORD_BOT_TOKEN?.trim() ?? ""]);
    }
    const msgId = isRecord(parsed) ? readStringField(parsed, "id") : undefined;
    return jsonResponse({
      ok: true,
      ...(msgId !== undefined ? { messageId: msgId } : {}),
    });
  }

  const botToken = env.DISCORD_BOT_TOKEN?.trim() ?? "";
  if (botToken.length === 0) {
    throw new BridgeError(503, "discord_unconfigured", "DISCORD_BOT_TOKEN is not configured");
  }

  const channelId = readStringField(body, "channelId")?.trim() ?? "";
  if (guildId.length === 0 || channelId.length === 0) {
    throw new BridgeError(400, "missing_target", "guildId and channelId are required");
  }
  if (guildId.startsWith("user:")) {
    throw new BridgeError(
      400,
      "invalid_target",
      "Channel REST actions require a Discord guildId, not a user DM scope",
    );
  }

  const messageId = readStringField(body, "messageId")?.trim() ?? "";
  // A ".." segment would turn deleting a message into deleting its channel.
  if (action === "delete_message" && (!discordId(channelId) || !discordId(messageId))) {
    throw new BridgeError(400, "invalid_target", "delete_message requires Discord ids for channelId and messageId");
  }

  await assertHostOwnsScope(env, "discord", guildId, identity.accountId, identity.nodeId);
  await verifyDiscordChannelBelongsToGuild(env, botToken, channelId, guildId, identity.accountId, runtime);

  const encodedChannel = encodeURIComponent(channelId);
  let targetUrl: string;
  let method: "POST" | "PATCH" | "PUT" | "DELETE" = "POST";
  let upstreamBody: string | undefined;

  if (action === "typing") {
    targetUrl = `https://discord.com/api/v10/channels/${encodedChannel}/typing`;
  } else if (action === "send_message") {
    const content = readStringField(body, "content") ?? "";
    const payload: Record<string, unknown> = {
      content,
      allowed_mentions: isRecord(body["allowedMentions"])
        ? body["allowedMentions"]
        : { parse: [] },
    };
    if (Array.isArray(body["components"])) {
      payload["components"] = body["components"];
    }
    if (Array.isArray(body["embeds"])) {
      payload["embeds"] = body["embeds"];
    }
    const replyTo = readStringField(body, "replyToMessageId")?.trim();
    if (replyTo !== undefined && replyTo.length > 0) {
      payload["message_reference"] = { message_id: replyTo };
    }
    targetUrl = `https://discord.com/api/v10/channels/${encodedChannel}/messages`;
    upstreamBody = JSON.stringify(payload);
  } else if (action === "delete_message") {
    const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
    if (clientId.length === 0) {
      throw new BridgeError(503, "discord_unconfigured", "DISCORD_CLIENT_ID is not configured");
    }
    targetUrl = `https://discord.com/api/v10/channels/${channelId}/messages/${messageId}`;
    method = "DELETE";
    const refusal = await refuseForeignDiscordMessage(targetUrl, channelId, messageId, clientId, botToken, runtime);
    if (refusal !== null) return refusal;
  } else if (action === "edit_message") {
    if (messageId.length === 0) {
      throw new BridgeError(400, "missing_message_id", "messageId is required for edit_message");
    }
    const content = readStringField(body, "content") ?? "";
    targetUrl = `https://discord.com/api/v10/channels/${encodedChannel}/messages/${encodeURIComponent(messageId)}`;
    method = "PATCH";
    upstreamBody = JSON.stringify({
      content,
      allowed_mentions: { parse: [] },
      ...(Array.isArray(body["components"]) ? { components: body["components"] } : {}),
    });
  } else if (action === "add_reaction") {
    const emoji = readStringField(body, "emoji")?.trim() ?? "";
    if (messageId.length === 0 || emoji.length === 0) {
      throw new BridgeError(400, "missing_reaction_params", "messageId and emoji are required");
    }
    targetUrl = `https://discord.com/api/v10/channels/${encodedChannel}/messages/${encodeURIComponent(messageId)}/reactions/${encodeURIComponent(emoji)}/@me`;
    method = "PUT";
  } else {
    throw new BridgeError(400, "unsupported_action", `Unsupported Discord action '${action}'`);
  }

  const upstreamResp = await runtime.fetch(targetUrl, {
    method,
    headers: {
      authorization: `Bot ${botToken}`,
      ...(upstreamBody !== undefined ? { "content-type": "application/json" } : {}),
    },
    ...(upstreamBody !== undefined ? { body: upstreamBody } : {}),
  });

  if (upstreamResp.status === 204) {
    return jsonResponse({ ok: true });
  }
  const parsed = await readUpstreamJson(upstreamResp);
  if (!upstreamResp.ok) {
    return discordFailure(upstreamResp, parsed, [botToken]);
  }
  const msgId = isRecord(parsed) ? readStringField(parsed, "id") : undefined;
  return jsonResponse({
    ok: true,
    ...(msgId !== undefined ? { messageId: msgId } : {}),
  });
}

export async function handleTelegramOutboundSend(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  rejectBinaryContentType(request);

  const botToken = env.TELEGRAM_BOT_TOKEN?.trim() ?? "";
  if (botToken.length === 0) {
    throw new BridgeError(503, "telegram_unconfigured", "TELEGRAM_BOT_TOKEN is not configured");
  }

  const body = await parseJsonBody<unknown>(request, MAX_OUTBOUND_JSON_BYTES);
  if (!isRecord(body)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  rejectBinaryFields(body, TELEGRAM_BINARY_FIELDS);

  const chatId =
    typeof body["chatId"] === "number"
      ? String(body["chatId"])
      : readStringField(body, "chatId")?.trim() ?? "";
  const method = readStringField(body, "method")?.trim() ?? "";
  if (chatId.length === 0 || method.length === 0) {
    throw new BridgeError(400, "missing_target", "chatId and method are required");
  }

  if (
    method === "sendDocument" ||
    method === "sendPhoto" ||
    method === "sendAudio" ||
    method === "sendVideo" ||
    method === "sendVoice" ||
    method === "sendMediaGroup" ||
    method === "getFile"
  ) {
    throw new BridgeError(
      422,
      "unsupported_managed_outbound_attachment",
      `Telegram method '${method}' is unsupported in Managed mode (0 B file egress)`,
    );
  }
  if (!TELEGRAM_ALLOWED_METHODS.has(method)) {
    throw new BridgeError(400, "unsupported_method", `Unsupported Telegram method '${method}'`);
  }

  await assertHostOwnsScope(env, "telegram", chatId, identity.accountId, identity.nodeId);

  const payloadRaw = isRecord(body["payload"]) ? body["payload"] : {};
  rejectBinaryFields(payloadRaw, TELEGRAM_BINARY_FIELDS);

  if (method === "sendMessageDraft") {
    assertTelegramDraft(chatId, payloadRaw);
  }

  const upstreamPayload: Record<string, unknown> = { ...payloadRaw };
  if (method === "sendMessage" && isRecord(upstreamPayload["managed_bot_request"])) {
    if (chatId.startsWith("-")) {
      throw new BridgeError(
        400,
        "invalid_managed_bot_chat",
        "KeyboardButtonRequestManagedBot is only supported in private chats",
      );
    }
    const req = upstreamPayload["managed_bot_request"];
    const requestId = req["request_id"];
    const buttonText = readStringField(req, "button_text")?.trim() ?? "";
    if (typeof requestId !== "number" || !Number.isInteger(requestId) || buttonText.length === 0) {
      throw new BridgeError(
        400,
        "invalid_managed_bot_request",
        "managed_bot_request requires integer request_id and non-empty button_text",
      );
    }
    const suggestedName = readStringField(req, "suggested_name")?.trim();
    const suggestedUsername = readStringField(req, "suggested_username")?.trim();
    upstreamPayload["reply_markup"] = buildManagedBotRequestMarkup({
      requestId,
      buttonText,
      ...(suggestedName ? { suggestedName } : {}),
      ...(suggestedUsername ? { suggestedUsername } : {}),
    });
    delete upstreamPayload["managed_bot_request"];
  }
  if (method === "getManagedBotToken") {
    const userId = upstreamPayload["user_id"];
    if (typeof userId !== "number" || !Number.isInteger(userId) || userId <= 0) {
      throw new BridgeError(
        400,
        "invalid_managed_bot_user_id",
        "getManagedBotToken requires a positive integer payload.user_id",
      );
    }
    // Enforce per-bot ownership recorded when Telegram delivered the managed_bot webhook.
    await assertHostOwnsScope(
      env,
      "telegram",
      `managed_bot:${userId}`,
      identity.accountId,
      identity.nodeId,
    );
    delete upstreamPayload["chat_id"];
  } else if (method !== "answerCallbackQuery") {
    // Pin chat_id to the verified owned binding so payload cannot redirect to another chat.
    upstreamPayload["chat_id"] = chatId;
  }

  const upstreamResp = await runtime.fetch(
    `https://api.telegram.org/bot${encodeURIComponent(botToken)}/${method}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(upstreamPayload),
    },
  );
  const parsed: unknown = await upstreamResp.json().catch(() => null);
  if (!upstreamResp.ok || !isRecord(parsed) || parsed["ok"] !== true) {
    const desc = isRecord(parsed) ? readStringField(parsed, "description") ?? "Telegram API error" : "Telegram API error";
    const errorCodeRaw = isRecord(parsed) ? parsed["error_code"] : undefined;
    const errorCode =
      typeof errorCodeRaw === "number" && Number.isInteger(errorCodeRaw) ? errorCodeRaw : undefined;
    const paramsObj = isRecord(parsed) && isRecord(parsed["parameters"]) ? parsed["parameters"] : null;
    const retryAfterRaw = paramsObj !== null ? paramsObj["retry_after"] : undefined;
    const headerRetryRaw = upstreamResp.headers.get("retry-after")?.trim();
    const headerRetryNum =
      headerRetryRaw !== undefined && /^\d+$/.test(headerRetryRaw)
        ? Number.parseInt(headerRetryRaw, 10)
        : undefined;
    const retryAfterSecs =
      typeof retryAfterRaw === "number" && Number.isFinite(retryAfterRaw) && retryAfterRaw > 0
        ? Math.ceil(retryAfterRaw)
        : headerRetryNum !== undefined && headerRetryNum > 0
          ? headerRetryNum
          : undefined;
    const status = upstreamResp.status >= 400 && upstreamResp.status < 600 ? upstreamResp.status : 502;
    const encodedToken = encodeURIComponent(botToken);
    const redactedDetail = desc
      .replaceAll(botToken, "[REDACTED]")
      .replaceAll(encodedToken, "[REDACTED]");
    return jsonResponse(
      {
        error: "telegram_upstream_error",
        upstreamStatus: upstreamResp.status,
        ...(errorCode !== undefined ? { errorCode } : {}),
        ...(retryAfterSecs !== undefined ? { retryAfterSecs } : {}),
        detail: redactedDetail,
      },
      status,
      retryAfterSecs !== undefined ? { "retry-after": String(retryAfterSecs) } : undefined,
    );
  }

  if (method === "getManagedBotToken") {
    const managedToken = typeof parsed["result"] === "string" ? parsed["result"].trim() : "";
    if (managedToken.length === 0) {
      return jsonResponse(
        {
          error: "telegram_upstream_error",
          upstreamStatus: 502,
          detail: "getManagedBotToken returned an empty token",
        },
        502,
      );
    }
    return jsonResponse({
      ok: true,
      botToken: managedToken,
    });
  }

  const resultObj = isRecord(parsed["result"]) ? parsed["result"] : null;
  const msgId =
    resultObj !== null && typeof resultObj["message_id"] === "number"
      ? String(resultObj["message_id"])
      : undefined;
  return jsonResponse({
    ok: true,
    ...(msgId !== undefined ? { messageId: msgId } : {}),
  });
}
