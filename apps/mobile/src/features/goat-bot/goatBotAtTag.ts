import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import type { BotProfile } from "@goat2/contracts";

import type { GoatBotChatItem } from "./GoatBotUnreadMarker";

/** Minimal bot metadata needed by the top `@` bot tag bar and composer `@` trigger. */
export interface GoatBotTagTarget {
  readonly botId: string;
  readonly name: string;
  readonly role: "main" | "member";
  readonly avatar: string | null;
  readonly color?: string | null | undefined;
  readonly purpose?: string | null | undefined;
}

/** Lightweight reply metadata for `GoatBotFilesProvider` without cloning full row objects. */
export interface GoatBotFilesReplyEntry {
  readonly id: string;
  readonly text: string;
  readonly createdAt: string;
  readonly streaming: boolean;
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Canonical `@` mention token for a bot: strips leading `@`s, collapses whitespace to `-`,
 * preserves Unicode/Korean letters and numbers, and falls back to `botId` if empty.
 */
export function formatGoatBotAtHandle(name: string, fallbackId = "bot"): string {
  const cleaned = name
    .normalize("NFC")
    .trim()
    .replace(/^@+/, "")
    .replace(/\s+/g, "-")
    .replace(/[^\p{L}\p{N}_-]+/gu, "")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
  if (cleaned.length > 0) return cleaned;
  const fallback = fallbackId
    .normalize("NFC")
    .trim()
    .replace(/^@+/, "")
    .replace(/\s+/g, "-")
    .replace(/[^\p{L}\p{N}_-]+/gu, "");
  return fallback.length > 0 ? fallback : "bot";
}

/**
 * True when `text` already contains `@<handle>` on explicit token boundaries.
 * Avoids JS `\b` because `\b` fails on Hangul/CJK characters and hyphens.
 */
export function hasGoatBotAtTag(text: string, handle: string): boolean {
  const normalizedHandle = handle.normalize("NFC").trim().replace(/^@+/, "");
  if (normalizedHandle.length === 0) return false;
  const normalizedText = text.normalize("NFC");
  const pattern = new RegExp(
    `(?:^|[\\s(])@${escapeRegExp(normalizedHandle)}(?=$|[\\s,.:;!?\\)\\]])`,
    "iu",
  );
  return pattern.test(normalizedText);
}

/**
 * Prepends `@<handle> ` to an outgoing bot chat message when a bot is pinned at the top,
 * deduplicating if the draft already mentions `@<handle>`. Blank drafts stay blank unless
 * attachments are being sent (in which case `@<handle>` tags the attachment message).
 */
export function composeTaggedBotMessage(
  text: string,
  taggedBot: Pick<GoatBotTagTarget, "botId" | "name"> | null,
  hasAttachments = false,
): string {
  if (taggedBot === null) return text;
  const handle = formatGoatBotAtHandle(taggedBot.name, taggedBot.botId);
  if (text.trim().length === 0) {
    return hasAttachments ? `@${handle}` : text;
  }
  if (hasGoatBotAtTag(text, handle)) return text;
  return `@${handle} ${text.trimStart()}`;
}

/** Active, non-hidden bots suitable for composer `@` autocomplete suggestions. */
export function selectActiveRosterBots(
  rosterBots: ReadonlyArray<BotProfile>,
): ReadonlyArray<GoatBotTagTarget> {
  const active: Array<GoatBotTagTarget> = [];
  const seen = new Set<string>();
  for (const bot of rosterBots) {
    if (bot.state === "deleted" || bot.hidden === true) continue;
    const botId = String(bot.botId);
    if (seen.has(botId)) continue;
    seen.add(botId);
    const name = bot.name.trim() || botId;
    active.push({
      botId,
      name,
      role: bot.role,
      avatar: bot.avatar,
      color: bot.color,
      purpose: bot.purpose,
    });
  }
  return active;
}

/**
 * Bots shown in the top `@` Bot Tag Bar: requires at least 2 active bots so single-bot chats
 * keep maximum vertical space. Places other bots before the current chat's bot so 1-tap tagging
 * another bot is immediately reachable.
 */
export function selectTopTagBarBots(
  rosterBots: ReadonlyArray<BotProfile>,
  currentBotId: string | null,
): ReadonlyArray<GoatBotTagTarget> {
  const active = selectActiveRosterBots(rosterBots);
  if (active.length < 2) return [];
  if (currentBotId === null) return active;
  const others: Array<GoatBotTagTarget> = [];
  const current: Array<GoatBotTagTarget> = [];
  for (const bot of active) {
    if (bot.botId === currentBotId) current.push(bot);
    else others.push(bot);
  }
  return [...others, ...current];
}

/** Structural `LegendList` item type: strictly `item.kind`, never flips mid-stream. */
export function goatBotChatItemType(item: GoatBotChatItem): GoatBotChatItem["kind"] {
  return item.kind;
}

/**
 * Lightweight projection for `GoatBotFilesProvider`: keeps streaming rows with `streaming: true`
 * (so the provider records `state.streamed.add(reply.id)` before completion) without cloning full
 * `GoatBotRow` objects or passing mutating streaming text.
 */
export function buildGoatBotFilesReplies(
  rows: ReadonlyArray<GoatBotRow>,
  streamingReplyIds: ReadonlySet<string>,
): ReadonlyArray<GoatBotFilesReplyEntry> {
  const result: Array<GoatBotFilesReplyEntry> = [];
  for (const row of rows) {
    if (row.kind !== "bot") continue;
    const isStreaming = streamingReplyIds.has(row.id);
    result.push({
      id: row.id,
      text: isStreaming ? "" : row.text,
      createdAt: row.createdAt,
      streaming: isStreaming,
    });
  }
  return result;
}
