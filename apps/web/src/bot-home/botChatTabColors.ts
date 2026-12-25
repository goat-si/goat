// The colour a person gave a bot chat's tab (#6571), kept in this browser's preferences by the chat's machine-scoped thread
// key. The host's tab list has no colour, so it does not follow the person to another device.
import { useSyncExternalStore } from "react";
import { createStoredValue } from "../lib/storedValue.ts";

export const BOT_TAB_COLORS = ["red", "orange", "yellow", "green", "teal", "blue", "purple", "pink"] as const;
export type BotTabColor = (typeof BOT_TAB_COLORS)[number];
type BotTabColors = Readonly<Record<string, BotTabColor>>;

/** Choices kept: two bots' full histories. The oldest choice goes first. */
export const BOT_TAB_COLORS_KEPT = 1024;

const isColor = (value: unknown): value is BotTabColor => BOT_TAB_COLORS.some((color) => color === value);

export function parseBotTabColors(raw: unknown): BotTabColors {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  return Object.fromEntries(Object.entries(raw).filter((entry): entry is [string, BotTabColor] => isColor(entry[1])));
}

export const botTabColorStore = createStoredValue<BotTabColors>("goat2.botChatTabColors.v1", parseBotTabColors);

/** Gives a chat's tab a colour; null takes it away. */
export function setBotTabColor(chatKey: string, color: BotTabColor | null): void {
  botTabColorStore.update((colors) => {
    const kept = Object.entries(colors).filter(([key]) => key !== chatKey);
    if (color !== null) kept.push([chatKey, color]);
    return Object.fromEntries(kept.slice(-BOT_TAB_COLORS_KEPT));
  });
}

export function useBotTabColors(): BotTabColors {
  return useSyncExternalStore(botTabColorStore.subscribe, botTabColorStore.get, botTabColorStore.get);
}
