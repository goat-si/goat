import type { BotRowData } from "../host/store.ts";
import { pinnedTiles, rosterRows } from "../bot-home/pinnedBots.ts";

/** Use the sidebar's full pinned order, including tiles hidden behind Show more. */
export function botNavigationIds(rows: readonly BotRowData[], pinned: readonly string[]): string[] {
  return [...pinnedTiles(rows, pinned, true).shown, ...rosterRows(rows, pinned)].map((row) => row.botId);
}

/** The bot beside `current` in that order (wrapping); the first bot when none is open. Null without bots. */
export function stepBotId(ids: readonly string[], current: string | null, direction: 1 | -1): string | null {
  if (ids.length === 0) return null;
  const at = current === null ? -1 : ids.indexOf(current);
  if (at < 0) return ids[0] ?? null;
  return ids[(at + direction + ids.length) % ids.length] ?? null;
}
