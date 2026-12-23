import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { BotRowData } from "../host/store.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ComposerBotTarget } from "./composerDraftStore.ts";

const BOT_TARGET_MENTION_ID = "bot_1";

/** The record that makes the host write a bot-chat message into another bot's chat (bot_address.rs route_bot_target). */
export function botTargetRecord(target: ComposerBotTarget): ComposerContextRecord {
  return { kind: "bot", mentionId: BOT_TARGET_MENTION_ID, botId: target.botId, name: target.name };
}

/** The bot an unlogged message is addressed to, or null when it goes to the chat it was typed in. */
export function outboxBotTarget(entry: Pick<OutboxEntry, "contextRecords">): ComposerBotTarget | null {
  const record = entry.contextRecords?.find((candidate) => candidate.kind === "bot");
  return record?.kind === "bot" ? { botId: record.botId, name: record.name ?? record.botId } : null;
}

/** Whether this chat can address another bot. The host routes a message only between its own bots, so not from a chat on
 * another machine or a Pool's. */
export function chatAddressesBots(bot: BotRowData): boolean {
  return bot.card?.machine === undefined && bot.poolProfile === undefined && bot.expectedPoolOwner === undefined;
}

/** Another bot than the chat's own, or null: a draft addressed to its own chat's bot is an ordinary message. */
export function otherBotTarget(target: ComposerBotTarget | null, chatBotId: string): ComposerBotTarget | null {
  return target !== null && target.botId !== chatBotId ? target : null;
}

/** A session command acts on one bot's session. Addressed to another bot it would reach it as words, or reset this one. */
export function isSessionCommand(text: string): boolean {
  return /^\/(?:clear|compact)$/i.test(text.trim());
}
