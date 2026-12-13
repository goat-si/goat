// Telegram Bot API 9.6 Managed Bots webhook helper (`managed_bot` and `message.managed_bot_created`).
import { isRecord, readStringField } from "./crypto.ts";
import type { NormalizedInboundEvent } from "./types.ts";

export interface ManagedBotWebhookPayload {
  readonly chatId: string;
  readonly senderId?: string;
  readonly senderName?: string;
  readonly messageId?: string;
  readonly managedBotId: string;
  readonly managedBotUsername?: string;
  readonly managedBotName?: string;
}

export function extractManagedBotUpdate(
  update: Record<string, unknown>,
): ManagedBotWebhookPayload | null {
  const managedBotObj = isRecord(update["managed_bot"]) ? update["managed_bot"] : null;
  if (managedBotObj === null) return null;
  const ownerUser = isRecord(managedBotObj["user"]) ? managedBotObj["user"] : null;
  const createdBot = isRecord(managedBotObj["bot"]) ? managedBotObj["bot"] : null;
  const ownerIdRaw = ownerUser !== null ? ownerUser["id"] : undefined;
  const botIdRaw = createdBot !== null ? createdBot["id"] : undefined;
  if (
    createdBot === null ||
    (typeof ownerIdRaw !== "number" && typeof ownerIdRaw !== "string") ||
    (typeof botIdRaw !== "number" && typeof botIdRaw !== "string")
  ) {
    return null;
  }
  const chatId = String(ownerIdRaw);
  const managedBotUsername = readStringField(createdBot, "username");
  const managedBotName = readStringField(createdBot, "first_name");
  const senderName = ownerUser !== null ? readStringField(ownerUser, "username") : undefined;
  return {
    chatId,
    senderId: chatId,
    ...(senderName !== undefined ? { senderName } : {}),
    managedBotId: String(botIdRaw),
    ...(managedBotUsername !== undefined ? { managedBotUsername } : {}),
    ...(managedBotName !== undefined ? { managedBotName } : {}),
  };
}

export function extractManagedBotServiceMessage(
  messageObj: Record<string, unknown>,
  chatId: string,
  senderId: string | undefined,
  senderName: string | undefined,
  messageId: string | undefined,
): ManagedBotWebhookPayload | null {
  const managedBotCreatedObj = isRecord(messageObj["managed_bot_created"])
    ? messageObj["managed_bot_created"]
    : null;
  if (managedBotCreatedObj === null) return null;
  const createdBot = isRecord(managedBotCreatedObj["bot"]) ? managedBotCreatedObj["bot"] : null;
  const botIdRaw = createdBot !== null ? createdBot["id"] : undefined;
  if (createdBot === null || (typeof botIdRaw !== "number" && typeof botIdRaw !== "string")) {
    return null;
  }
  const managedBotUsername = readStringField(createdBot, "username");
  const managedBotName = readStringField(createdBot, "first_name");
  return {
    chatId,
    ...(senderId !== undefined ? { senderId } : {}),
    ...(senderName !== undefined ? { senderName } : {}),
    ...(messageId !== undefined ? { messageId } : {}),
    managedBotId: String(botIdRaw),
    ...(managedBotUsername !== undefined ? { managedBotUsername } : {}),
    ...(managedBotName !== undefined ? { managedBotName } : {}),
  };
}

export function buildManagedBotInboundEvent(
  payload: ManagedBotWebhookPayload,
  connectionId: string,
  dedupKey: string,
  receivedAt: number,
): NormalizedInboundEvent {
  return {
    platform: "telegram",
    kind: "managed_bot_created",
    externalScopeId: payload.chatId,
    connectionId,
    dedupKey,
    channelId: payload.chatId,
    ...(payload.messageId !== undefined ? { messageId: payload.messageId } : {}),
    ...(payload.senderId !== undefined ? { senderId: payload.senderId } : {}),
    ...(payload.senderName !== undefined ? { senderName: payload.senderName } : {}),
    managedBotId: payload.managedBotId,
    ...(payload.managedBotUsername !== undefined
      ? { managedBotUsername: payload.managedBotUsername }
      : {}),
    ...(payload.managedBotName !== undefined ? { managedBotName: payload.managedBotName } : {}),
    attachments: [],
    receivedAt,
  };
}
