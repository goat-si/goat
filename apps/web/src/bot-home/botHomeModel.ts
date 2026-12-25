// Bot Home's pure rules: which bots lead the shelf, what the conversation list holds and in which order, and what a
// search finds. Pins, unread marks and shared conversations come from the host, so web, desktop and the phone apps show
// the same home. Everything here works on data already in memory.
import type { BotProfile, BotRoom, ThreadCard } from "@goat2/contracts-rs";
import { layoutDesktopRoster } from "@goat2/client/bot-roster";
import { botPreviewLine, type BotRowData } from "../host/cardSelectors.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { openBotChats } from "./botChatTabs.ts";

/** Bots the shelf shows before Show more. */
export const SHELF_MAX = 3;

type Cards = Readonly<Record<string, ThreadCard | undefined>>;

/** Pinned bots in the person's order (the host's pinOrderKey, then the time they were pinned). The main bot is not counted. */
export function pinnedBotIds(rows: readonly BotRowData[]): string[] {
  return rows
    .filter((row) => row.role !== "main" && row.card?.pinnedAt)
    .toSorted((a, b) => {
      const ka = a.card?.pinOrderKey ?? null, kb = b.card?.pinOrderKey ?? null;
      if (ka !== null && kb !== null && ka !== kb) return ka < kb ? -1 : 1;
      if ((ka === null) !== (kb === null)) return ka === null ? 1 : -1;
      return (a.card?.pinnedAt ?? "").localeCompare(b.card?.pinnedAt ?? "") || a.botId.localeCompare(b.botId);
    })
    .map((row) => row.botId);
}

/**
 * The shelf: the main bot, then the pinned ones. A home with a single bot has none, so its one conversation reads as a
 * conversation instead of an icon over an empty list.
 */
export function shelfRows(rows: readonly BotRowData[]): BotRowData[] {
  if (rows.length < 2) return [];
  const main = rows.filter((row) => row.role === "main");
  const pinned = pinnedBotIds(rows).flatMap((id) => rows.find((row) => row.botId === id) ?? []);
  return [...main, ...pinned];
}

/** When a conversation last moved. One without a readable time comes last. */
function activityMs(at: string | null): number {
  const ms = Date.parse(at ?? "");
  return Number.isNaN(ms) ? -Infinity : ms;
}

/** Every bot not left out: the main bot, then the one with the latest message or run (layoutDesktopRoster, shared with the core). */
export function rosterRows(rows: readonly BotRowData[], leftOut: readonly string[]): BotRowData[] {
  const layout = layoutDesktopRoster(rows.map((row) => {
    const at = activityMs(row.updatedAt);
    return { key: row.botId, isMain: row.role === "main", ...(at === -Infinity ? {} : { lastActivityAtMs: at }) };
  }), leftOut);
  const byId = new Map(rows.map((row) => [row.botId, row]));
  return layout.unpinnedKeys.flatMap((id) => byId.get(id) ?? []);
}

/** One open chat of a bot, beside its first one. */
export interface BotChatInfo {
  readonly botId: string;
  readonly threadId: string;
  readonly title: string;
  readonly line: string;
  readonly unread: boolean;
  readonly updatedAt: string | null;
}

/** Every open chat of these bots after their first, which the bot's own row stands for. */
export function moreBotChats(rows: readonly BotRowData[], bots: Readonly<Record<string, BotProfile | undefined>>, cards: Cards): BotChatInfo[] {
  return rows.flatMap((row) => {
    const profile = row.poolProfile ?? bots[row.botId];
    if (!profile) return [];
    return openBotChats(profile).slice(1).flatMap((threadId) => {
      const card = cards[threadKey(threadId, row.card?.machine)];
      return card ? [{ botId: row.botId, threadId, title: card.title.trim() || row.name, line: botPreviewLine(card), unread: card.unread === true, updatedAt: card.updatedAt }] : [];
    });
  });
}

/** The same chats with the same words, so the list draws again only when one of them changed. */
export const sameChats = (a: readonly BotChatInfo[], b: readonly BotChatInfo[]): boolean =>
  a.length === b.length && a.every((chat, i) => (Object.keys(chat) as (keyof BotChatInfo)[]).every((key) => chat[key] === b[i]?.[key]));

/** The cards of the threads that hold shared conversations, out of all the cards there are. */
export const roomCards = (rooms: readonly BotRoom[], cards: Cards): Cards => Object.fromEntries(rooms.map((room) => [room.ownerThreadId, cards[room.ownerThreadId]]));
export const sameCards = (a: Cards, b: Cards): boolean => Object.keys(a).length === Object.keys(b).length && Object.entries(a).every(([id, card]) => b[id] === card);

/** A bot has something new when any of its open chats does. */
export function unreadBotIds(rows: readonly BotRowData[], chats: readonly BotChatInfo[]): Set<string> {
  return new Set([...rows.filter((row) => row.card?.unread === true).map((row) => row.botId), ...chats.filter((chat) => chat.unread).map((chat) => chat.botId)]);
}

export type HomeItem =
  | { readonly kind: "bot"; readonly key: string; readonly row: BotRowData; readonly at: string }
  | { readonly kind: "chat"; readonly key: string; readonly row: BotRowData; readonly chat: BotChatInfo; readonly at: string }
  | { readonly kind: "room"; readonly key: string; readonly room: BotRoom; readonly members: readonly BotRowData[]; readonly title: string; readonly line: string; readonly unread: boolean; readonly at: string };

/** Shared conversations whose bots this home knows. The title is the thread's own, else the bots' names. */
export function roomItems(rooms: readonly BotRoom[], rows: readonly BotRowData[], cards: Cards): HomeItem[] {
  return rooms.flatMap((room) => {
    const members = room.botIds.flatMap((id) => rows.find((row) => row.botId === id) ?? []);
    if (members.length < 2) return [];
    const card = cards[room.ownerThreadId];
    const own = members.some((row) => row.threadId === room.ownerThreadId);
    const names = members.map((row) => row.name).join(", ");
    return [{
      kind: "room" as const,
      key: "room:" + room.boardId,
      room,
      members,
      // A bot's own chat is titled after the bot, which would read as that bot's row.
      title: own ? names : card?.title.trim() || names,
      line: (card && !own ? botPreviewLine(card) : "") || names,
      unread: !own && card?.unread === true,
      at: room.lastEventAt ?? card?.updatedAt ?? "",
    }];
  });
}

/** The list, newest conversation first whatever each bot is doing. Bots on the shelf are not repeated. */
export function homeItems(rows: readonly BotRowData[], rooms: readonly HomeItem[]): HomeItem[] {
  const shelf = new Set(shelfRows(rows).map((row) => row.botId));
  const bots: HomeItem[] = rows.filter((row) => !shelf.has(row.botId)).map((row) => ({ kind: "bot", key: "bot:" + row.botId, row, at: row.updatedAt ?? "" }));
  return sortItems([...bots, ...rooms]);
}

/** Newest first. Equal times go by key, so the order never depends on which one arrived first. */
function sortItems(items: readonly HomeItem[]): HomeItem[] {
  return items
    .map((item) => ({ item, at: activityMs(item.at) }))
    .sort((a, b) => (a.at !== b.at ? (b.at > a.at ? 1 : -1) : a.item.key < b.item.key ? -1 : a.item.key > b.item.key ? 1 : 0))
    .map(({ item }) => item);
}

/** Everything a search can open: every bot (shelf included), a bot's other chats, and shared conversations. */
export function searchHome(query: string, rows: readonly BotRowData[], chats: readonly BotChatInfo[], rooms: readonly HomeItem[]): HomeItem[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [];
  const has = (...texts: readonly string[]) => texts.some((text) => text.toLowerCase().includes(needle));
  const bots = rows.filter((row) => has(row.name, row.purpose, row.line)).map((row): HomeItem => ({ kind: "bot", key: "bot:" + row.botId, row, at: row.updatedAt ?? "" }));
  const more = chats.filter((chat) => has(chat.title, chat.line)).flatMap((chat): HomeItem[] => {
    const row = rows.find((candidate) => candidate.botId === chat.botId);
    return row ? [{ kind: "chat", key: "chat:" + chat.threadId, row, chat, at: chat.updatedAt ?? "" }] : [];
  });
  return sortItems([...bots, ...more, ...rooms.filter((item) => item.kind === "room" && has(item.title, item.line, ...item.members.map((row) => row.name)))]);
}

/** Bots in the order the home shows them, for the previous and next bot shortcuts. */
export function homeBotOrder(rows: readonly BotRowData[]): string[] {
  const shelf = shelfRows(rows).map((row) => row.botId);
  return [...shelf, ...rosterRows(rows, shelf).map((row) => row.botId)];
}
