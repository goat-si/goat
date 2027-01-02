// A bot's closed chats and the limit on its open ones (#6599), for the tab bar. Apart from botChatTabs.ts, which every page
// loads before its first frame.
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { TabsOf } from "./botChatTabs.ts";

/** Chats a bot keeps open beside its first one. Closed chats never count (#6599). */
export const BOT_CHAT_TABS_OPEN_MAX = 32;
/** Closed chats listed; the host keeps no more than this many chats per bot (goat2-contracts BOT_CHAT_TABS_MAX). */
export const BOT_CHAT_TABS_HISTORY_MAX = 512;

/** Whether one more chat may be opened or reopened. A bot with more open than the limit keeps them all. */
export function canOpenBotChat(
  bot: TabsOf,
  cards?: Readonly<Record<string, ThreadCard | undefined>>,
  machine?: ThreadCard["machine"],
): boolean {
  const hasCards = cards !== undefined && Object.keys(cards).length > 0;
  return (bot.chatTabs ?? []).filter((t) => !t.closedAt && (!hasCards || Boolean(cards[threadKey(t.threadId, machine)]))).length < BOT_CHAT_TABS_OPEN_MAX;
}

export interface ClosedBotChatRow {
  readonly threadId: string;
  readonly title: string;
  /** RFC 3339; null when the host's time cannot be read. */
  readonly closedAt: string | null;
}

/** The bot's closed chats, the last closed first (later tab index first on a tie, matching host last_closed_chat). */
export function closedBotChatRows(bot: TabsOf, cards: Readonly<Record<string, ThreadCard | undefined>>, machine?: ThreadCard["machine"]): ClosedBotChatRow[] {
  return (bot.chatTabs ?? [])
    .flatMap((tab, i) => (tab.closedAt ? [{ tab, i, at: Date.parse(tab.closedAt) }] : []))
    .sort((a, b) => (Number.isNaN(b.at) ? -Infinity : b.at) - (Number.isNaN(a.at) ? -Infinity : a.at) || b.i - a.i)
    .slice(0, BOT_CHAT_TABS_HISTORY_MAX)
    .map(({ tab, at }) => ({
      threadId: tab.threadId,
      title: cards[threadKey(tab.threadId, machine)]?.title?.trim() || bot.name,
      closedAt: Number.isNaN(at) ? null : tab.closedAt ?? null,
    }));
}
