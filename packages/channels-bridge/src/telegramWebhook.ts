import { ACCOUNT_DELETED_REASON, isAccountDeleted } from "./accountDeletion.ts";
import {
  constantTimeEqualText,
  hexEncode,
  hmacSha256,
  isRecord,
  jsonResponse,
  randomBase64Url,
  readBodyWithLimit,
  readStringField,
} from "./crypto.ts";
import { verifyTelegramDeepLinkNonce } from "./oauth.ts";
import { claimChannelBinding } from "./oauthState.ts";
import {
  buildManagedBotInboundEvent,
  extractManagedBotServiceMessage,
  extractManagedBotUpdate,
  type ManagedBotWebhookPayload,
} from "./telegramManagedBot.ts";
import {
  BridgeError,
  MAX_WEBHOOK_BODY_BYTES,
  type ChannelBindingRow,
  type Env,
  type NormalizedAttachmentRef,
  type NormalizedInboundEvent,
} from "./types.ts";
import {
  deliverToHostHub,
  isWebhookDedupRecorded,
  lookupActiveBinding,
  lookupAnyBinding,
  preparePendingWebhookDelivery,
  prepareStrictWebhookDedup,
  pushFrameToHostHub,
  type DeliverableBridgeHostFrame,
  type WebhookRuntime,
} from "./webhookDelivery.ts";

const TELEGRAM_HANDOFF_TTL_SECS = 300;

interface PendingDeepLinkRow {
  readonly nonce: string;
  readonly account_id: string;
  readonly host_node_id: string;
  readonly connection_id: string;
  readonly bot_id: string;
  readonly expires_at: number;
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

/** The name people see: many Telegram users have no username. */
function extractTelegramSenderName(fromObj: Record<string, unknown> | null): string | undefined {
  if (fromObj === null) {
    return undefined;
  }
  const username = readStringField(fromObj, "username")?.trim();
  if (username) {
    return username;
  }
  const fullName = [readStringField(fromObj, "first_name"), readStringField(fromObj, "last_name")]
    .map((part) => part?.trim())
    .filter((part) => part)
    .join(" ");
  return fullName || undefined;
}

async function sendTelegramBridgeNotice(
  env: Env,
  runtime: WebhookRuntime,
  chatId: string,
  text: string,
  throttle?: { readonly kind: string; readonly nowSec: number },
): Promise<void> {
  const botToken = env.TELEGRAM_BOT_TOKEN?.trim() ?? "";
  if (botToken.length === 0 || runtime.fetch === undefined || chatId.length === 0) {
    return;
  }
  if (throttle !== undefined) {
    const bucket = Math.floor(throttle.nowSec / 60);
    // Keyed hash: this chat is not connected (or no longer), so its ID is not stored.
    const chatHash = hexEncode(await hmacSha256(botToken, `telegram-notice:${chatId}`));
    const key = `telegram:notice:${throttle.kind}:${chatHash}:${bucket}`;
    try {
      await env.DB.prepare(
        "INSERT INTO webhook_dedup (dedup_key, platform, expires_at) VALUES (?, 'telegram', ?)",
      )
        .bind(key, throttle.nowSec + 120)
        .run();
    } catch {
      // Already sent this unauthenticated notice kind to this chat within the 60s window.
      return;
    }
  }
  try {
    const signal =
      typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
        ? AbortSignal.timeout(3_000)
        : undefined;
    const resp = await runtime.fetch(
      `https://api.telegram.org/bot${encodeURIComponent(botToken)}/sendMessage`,
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ chat_id: chatId, text }),
        ...(signal !== undefined ? { signal } : {}),
      },
    );
    await resp.body?.cancel().catch(() => undefined);
  } catch {
    // Best-effort confirmation/guidance reply: never fail a committed webhook 200 OK.
  }
}

async function deliverManagedBotCreated(
  env: Env,
  binding: ChannelBindingRow,
  managedBot: ManagedBotWebhookPayload,
  dedupKey: string,
  nowSec: number,
): Promise<Response> {
  try {
    await claimChannelBinding(
      env.DB,
      "telegram",
      `managed_bot:${managedBot.managedBotId}`,
      binding.account_id,
      binding.host_node_id,
      binding.connection_id,
      nowSec,
    );
  } catch (err) {
    if (err instanceof BridgeError && err.code === ACCOUNT_DELETED_REASON) {
      return jsonResponse({ ok: true, routed: false });
    }
    throw err;
  }
  const normalized = buildManagedBotInboundEvent(managedBot, binding.connection_id, dedupKey, nowSec);
  const delivery = await deliverToHostHub(env, binding, normalized, nowSec);
  if (delivery.unbound) {
    // The chat's binding went after the claim above, so the bot's binding goes too.
    await env.DB.prepare(
      "DELETE FROM channel_bindings WHERE platform = 'telegram' AND external_scope_id = ? AND account_id = ?",
    )
      .bind(`managed_bot:${managedBot.managedBotId}`, binding.account_id)
      .run();
    return jsonResponse({ ok: true, routed: false });
  }
  return jsonResponse(
    delivery.duplicate
      ? { ok: true, duplicate: true }
      : { ok: true, delivered: delivery.delivered, queued: delivery.queued },
  );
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
    return deliverManagedBotCreated(env, binding, managedBotPayload, dedupKey, nowSec);
  }
  if (isRecord(update["managed_bot"])) return jsonResponse({ ok: true, ignored: true });

  const messageObj = isRecord(update["message"]) ? update["message"] : null;
  const callbackQuery = isRecord(update["callback_query"]) ? update["callback_query"] : null;

  if (messageObj !== null) {
    const fromObj = isRecord(messageObj["from"]) ? messageObj["from"] : null;
    if (fromObj !== null && fromObj["is_bot"] === true) {
      return jsonResponse({ ok: true, ignored: true });
    }
    const chatObj = isRecord(messageObj["chat"]) ? messageObj["chat"] : null;
    const chatIdRaw = chatObj !== null ? chatObj["id"] : undefined;
    if (typeof chatIdRaw !== "number" && typeof chatIdRaw !== "string") {
      return jsonResponse({ ok: true, ignored: true });
    }
    const chatId = String(chatIdRaw);
    const chatType = chatObj !== null ? readStringField(chatObj, "type") : undefined;
    const isPrivateChat = chatType !== undefined ? chatType === "private" : !chatId.startsWith("-");
    const text = readStringField(messageObj, "text") ?? readStringField(messageObj, "caption") ?? "";

    // Single-transaction atomic /start <nonce> redemption deriving chat_id solely from verified Telegram update.
    const startMatch = /^\/start(?:@([A-Za-z0-9_]+))?\s+([A-Za-z0-9_-]{1,64})$/.exec(text.trim());
    const startTargetBot = startMatch?.[1];
    const configuredBotUsername = (env.TELEGRAM_BOT_USERNAME?.trim() ?? "").replace(/^@+/, "");
    const startTargetsThisBot =
      startTargetBot === undefined ||
      configuredBotUsername.length === 0 ||
      startTargetBot.toLowerCase() === configuredBotUsername.toLowerCase();
    if (startMatch !== null && startTargetsThisBot) {
      const nonce = startMatch[2] ?? "";
      const stateSecret = env.BRIDGE_STATE_SECRET?.trim() ?? "";
      const validNonceSig =
        stateSecret.length >= 16 && (await verifyTelegramDeepLinkNonce(stateSecret, nonce));
      if (!validNonceSig) {
        // If this chat is already bound to GOAT, forward /start <payload> to the host so
        // host-issued link codes (/start <CODE>) still work without being swallowed here.
        const existingActive = await lookupActiveBinding(env.DB, "telegram", chatId);
        if (existingActive === null) {
          if (isPrivateChat) {
            await sendTelegramBridgeNotice(
              env,
              runtime,
              chatId,
              "This GOAT connection link is invalid or expired. Start a new Telegram connection in GOAT Settings > Channels > Telegram.",
              { kind: "bad_nonce", nowSec },
            );
          }
          return jsonResponse({ ok: true, redeemed: false, reason: "invalid_nonce" });
        }
      } else {
        const spentNonceKey = `tg-deeplink:${nonce}`;
        const spentRow = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
          .bind(spentNonceKey)
          .first<{ readonly nonce: string }>();
        if (spentRow !== null) {
          if (isPrivateChat) {
            await sendTelegramBridgeNotice(
              env,
              runtime,
              chatId,
              "This GOAT connection link has already been used or expired. Start a new Telegram connection in GOAT Settings > Channels > Telegram.",
              { kind: "bad_nonce", nowSec },
            );
          }
          return jsonResponse({ ok: true, redeemed: false, reason: "nonce_replayed" });
        }
        const pending = await env.DB.prepare(
          "SELECT nonce, account_id, host_node_id, connection_id, bot_id, expires_at " +
            "FROM pending_deeplinks WHERE nonce = ? AND expires_at > ?",
        )
          .bind(nonce, nowSec)
          .first<PendingDeepLinkRow>();
        if (pending === null) {
          if (isPrivateChat) {
            await sendTelegramBridgeNotice(
              env,
              runtime,
              chatId,
              "This GOAT connection link has expired. Start a new Telegram connection in GOAT Settings > Channels > Telegram.",
              { kind: "bad_nonce", nowSec },
            );
          }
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
        //    another account concurrently claimed the chat, or the account was deleted;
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
                "(SELECT external_scope_id FROM channel_bindings WHERE platform = 'telegram' AND external_scope_id = ? AND account_id = ? AND host_node_id = ? AND status = 'active' AND version = ? " +
                "AND NOT EXISTS (SELECT 1 FROM revocations WHERE sub = channel_bindings.account_id AND reason = 'account_deleted')), " +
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
            preparePendingWebhookDelivery(
              env.DB,
              {
                platform: "telegram",
                external_scope_id: chatId,
                account_id: pending.account_id,
                host_node_id: pending.host_node_id,
              },
              "telegram",
              boundFrame,
              nowSec,
            ),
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
          if (await isAccountDeleted(env.DB, pending.account_id).catch(() => false)) {
            return jsonResponse({ ok: true, redeemed: false, reason: "nonce_not_found" });
          }
          const currentBinding = await lookupActiveBinding(env.DB, "telegram", chatId).catch(
            () => null,
          );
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
        await sendTelegramBridgeNotice(
          env,
          runtime,
          chatId,
          "Connected to GOAT! Send a message here to start chatting, or send /new to start a fresh conversation.",
        );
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
    }

    const binding = await lookupActiveBinding(env.DB, "telegram", chatId);
    if (binding === null) {
      if (isPrivateChat) {
        await sendTelegramBridgeNotice(
          env,
          runtime,
          chatId,
          "This Telegram chat is not connected to GOAT yet. Open GOAT Settings > Channels > Telegram to connect.",
          { kind: "unbound", nowSec },
        );
      }
      return jsonResponse({ ok: true, routed: false });
    }

    const chatTitle = extractTelegramChatTitle(chatObj, fromObj);
    const senderId =
      fromObj !== null && (typeof fromObj["id"] === "number" || typeof fromObj["id"] === "string")
        ? String(fromObj["id"])
        : undefined;
    const senderName = extractTelegramSenderName(fromObj);
    const msgId =
      typeof messageObj["message_id"] === "number" ? String(messageObj["message_id"]) : undefined;
    const threadId =
      typeof messageObj["message_thread_id"] === "number"
        ? String(messageObj["message_thread_id"])
        : undefined;

    const managedBotMsg = extractManagedBotServiceMessage(
      messageObj,
      chatId,
      senderId,
      fromObj !== null ? readStringField(fromObj, "username") : undefined,
      msgId,
    );
    if (managedBotMsg !== null) {
      if (!isPrivateChat) {
        return jsonResponse({ ok: true, ignored: true });
      }
      return deliverManagedBotCreated(env, binding, managedBotMsg, dedupKey, nowSec);
    }
    if (isRecord(messageObj["managed_bot_created"])) return jsonResponse({ ok: true, ignored: true });

    const normalized: NormalizedInboundEvent = {
      platform: "telegram",
      kind: "message",
      externalScopeId: chatId,
      connectionId: binding.connection_id,
      dedupKey,
      channelId: chatId,
      ...(chatTitle.length > 0 ? { chatTitle } : {}),
      ...(threadId !== undefined ? { threadId } : {}),
      ...(msgId !== undefined ? { messageId: msgId } : {}),
      ...(senderId !== undefined ? { senderId } : {}),
      ...(senderName !== undefined ? { senderName } : {}),
      ...(text.length > 0 ? { text } : {}),
      attachments: extractTelegramAttachments(messageObj),
      receivedAt: nowSec,
    };
    const delivery = await deliverToHostHub(env, binding, normalized, nowSec);
    if (delivery.duplicate) {
      return jsonResponse({ ok: true, duplicate: true });
    }
    return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
  }

  if (callbackQuery !== null) {
    const fromObj = isRecord(callbackQuery["from"]) ? callbackQuery["from"] : null;
    if (fromObj !== null && fromObj["is_bot"] === true) {
      return jsonResponse({ ok: true, ignored: true });
    }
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
    const senderId =
      fromObj !== null && (typeof fromObj["id"] === "number" || typeof fromObj["id"] === "string")
        ? String(fromObj["id"])
        : undefined;
    const senderName = extractTelegramSenderName(fromObj);
    const chatTitle = extractTelegramChatTitle(cbChat, fromObj);
    const cbId = readStringField(callbackQuery, "id");
    const cbData = readStringField(callbackQuery, "data");
    const cbThreadRaw = cbMsg !== null ? cbMsg["message_thread_id"] : undefined;
    const cbThreadId =
      typeof cbThreadRaw === "number" || typeof cbThreadRaw === "string"
        ? String(cbThreadRaw)
        : undefined;
    const cbMsgIdRaw = cbMsg !== null ? cbMsg["message_id"] : undefined;
    const cbMessageId =
      typeof cbMsgIdRaw === "number" || typeof cbMsgIdRaw === "string"
        ? String(cbMsgIdRaw)
        : undefined;
    const normalized: NormalizedInboundEvent = {
      platform: "telegram",
      kind: "interaction",
      externalScopeId: chatId,
      connectionId: binding.connection_id,
      dedupKey,
      channelId: chatId,
      ...(chatTitle.length > 0 ? { chatTitle } : {}),
      ...(cbThreadId !== undefined ? { threadId: cbThreadId } : {}),
      ...(cbMessageId !== undefined ? { messageId: cbMessageId } : {}),
      ...(senderId !== undefined ? { senderId } : {}),
      ...(senderName !== undefined ? { senderName } : {}),
      ...(cbId !== undefined ? { callbackQueryId: cbId } : {}),
      ...(cbData !== undefined ? { text: cbData } : {}),
      attachments: [],
      receivedAt: nowSec,
    };
    const delivery = await deliverToHostHub(env, binding, normalized, nowSec);
    if (delivery.duplicate) {
      return jsonResponse({ ok: true, duplicate: true });
    }
    return jsonResponse({ ok: true, delivered: delivery.delivered, queued: delivery.queued });
  }

  return jsonResponse({ ok: true, ignored: true });
}
