import type { ComposerContextRecord } from "@goat2/contracts-rs";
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
