// Bot chat tabs (#4246): a bot's session thread is always its first tab; its open `chatTabs` follow in order. Each tab
// is a bot thread of the same bot with its own provider and model. These are the pure rules plus the person's active
// tab per bot, kept in localStorage so a reload opens the same chat. Contract: BotProfile.chatTabs, bot_chat_tab.
import { threadKey } from "../host/threadIdentity.ts";
import { useSyncExternalStore } from "react";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";

export interface BotChatTabRow {
  readonly threadId: string;
  readonly title: string;
  readonly primary: boolean;
  readonly running: boolean;
  readonly unread: boolean;
}

type TabsOf = Pick<BotProfile, "sessionThreadId" | "name"> & { readonly chatTabs?: BotProfile["chatTabs"] };

/** Chats a bot keeps open beside its first one. Closed chats never count (#6599). */
export const BOT_CHAT_TABS_OPEN_MAX = 32;
/** Closed chats listed; the host keeps no more than this many chats per bot (goat2-contracts BOT_CHAT_TABS_MAX). */
export const BOT_CHAT_TABS_HISTORY_MAX = 512;

/** Whether one more chat may be opened or reopened. A bot with more open than the limit keeps them all. */
export function canOpenBotChat(bot: TabsOf): boolean {
  return (bot.chatTabs ?? []).filter((t) => !t.closedAt).length < BOT_CHAT_TABS_OPEN_MAX;
}

export interface ClosedBotChatRow {
  readonly threadId: string;
  readonly title: string;
  /** RFC 3339; null when the host's time cannot be read. */
  readonly closedAt: string | null;
}

/** The bot's closed chats, the last closed first. */
export function closedBotChatRows(bot: TabsOf, cards: Readonly<Record<string, ThreadCard | undefined>>, machine?: ThreadCard["machine"]): ClosedBotChatRow[] {
  return (bot.chatTabs ?? [])
    .flatMap((tab) => (tab.closedAt ? [{ tab, at: Date.parse(tab.closedAt) }] : []))
    .sort((a, b) => (Number.isNaN(b.at) ? -Infinity : b.at) - (Number.isNaN(a.at) ? -Infinity : a.at) || 0)
    .slice(0, BOT_CHAT_TABS_HISTORY_MAX)
    .map(({ tab, at }) => ({
      threadId: tab.threadId,
      title: cards[threadKey(tab.threadId, machine)]?.title?.trim() || bot.name,
      closedAt: Number.isNaN(at) ? null : tab.closedAt ?? null,
    }));
}

/** The open chats in tab order: the session thread first, then the open chat tabs. */
export function openBotChats(bot: TabsOf): string[] {
  return [bot.sessionThreadId, ...(bot.chatTabs ?? []).filter((t) => !t.closedAt).map((t) => t.threadId)];
}

/** Whether the bot has a closed chat tab to reopen. */
export function hasClosedBotChat(bot: TabsOf): boolean {
  return (bot.chatTabs ?? []).some((t) => Boolean(t.closedAt));
}

/** The tab bar's rows. A tab's title is its thread's title; the first tab reads as the bot's name until it has one. */
export function botChatTabRows(bot: TabsOf, cards: Readonly<Record<string, ThreadCard | undefined>>, machine?: ThreadCard["machine"]): BotChatTabRow[] {
  return openBotChats(bot).map((threadId, i) => {
    const card = cards[threadKey(threadId, machine)];
    const title = card?.title?.trim() || bot.name;
    return {
      threadId,
      title,
      primary: i === 0,
      running: card?.status === "running" || card?.status === "queued",
      unread: card?.unread === true,
    };
  });
}

/** The chat to show: the remembered one while it is still open, else the session thread (old bots, closed tabs). */
export function activeBotChat(bot: TabsOf, remembered: string | null | undefined): string {
  return remembered && openBotChats(bot).includes(remembered) ? remembered : bot.sessionThreadId;
}

/** The tab beside `current` (wrapping), for Ctrl+Tab style moves and for where focus goes when a tab closes. */
export function adjacentBotChat(bot: TabsOf, current: string, direction: 1 | -1): string {
  const open = openBotChats(bot);
  const i = open.indexOf(current);
  if (i < 0) return bot.sessionThreadId;
  return open[(i + direction + open.length) % open.length] ?? bot.sessionThreadId;
}

/** Where focus goes when `closing` closes: the tab to its left (the first tab is never closed). */
export function chatAfterClose(bot: TabsOf, closing: string, active: string): string {
  if (closing !== active) return active;
  return openBotChats(bot).indexOf(closing) > 0 ? adjacentBotChat(bot, closing, -1) : bot.sessionThreadId;
}

const STORAGE_KEY = "goat2.botActiveChat.v1";
type Remembered = Readonly<Record<string, string>>;
let remembered: Remembered = readStored();
const listeners = new Set<() => void>();

function readStored(): Remembered {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return Object.fromEntries(Object.entries(parsed).filter((e): e is [string, string] => typeof e[1] === "string"));
  } catch {
    return {};
  }
}

/** Remember the chat the person is in for a bot (null forgets it: the session thread shows). */
export function rememberBotChat(botId: string, threadId: string | null): void {
  const next: Record<string, string> = { ...remembered };
  if (threadId) next[botId] = threadId;
  else delete next[botId];
  remembered = next;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Private mode or a full store: the choice lasts for this window only.
  }
  for (const l of listeners) l();
}

export function rememberedBotChat(botId: string): string | null {
  return remembered[botId] ?? null;
}

/** The remembered chat of a bot, re-rendering when it changes. */
export function useRememberedBotChat(botId: string): string | null {
  return useSyncExternalStore(
    (onChange) => {
      listeners.add(onChange);
      return () => listeners.delete(onChange);
    },
    () => rememberedBotChat(botId),
    () => null,
  );
}

export function useActiveBotChat(profile: BotProfile | undefined, machine?: ThreadCard["machine"]): string | null {
  const remembered = useRememberedBotChat(threadKey(profile?.botId ?? "", machine));
  return profile ? activeBotChat(profile, remembered) : null;
}
