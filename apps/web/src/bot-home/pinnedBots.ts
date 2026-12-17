// The bot sidebar's pure rules (PRD v3 A3, D3/D4): the pinned grid shows at most two rows before Show more, and the
// roster lists bots only (no threads, no Now strip), each pinned bot once in the grid.
import type { BotRowData } from "../host/store.ts";

/** Most tiles per row in the pinned grid (the default sidebar); a narrower sidebar wraps to fewer whole tiles (botHome.css). */
export const PINNED_COLUMNS = 4;
/** Rows of tiles shown before Show more (A3: a bounded grid). */
export const PINNED_ROWS = 2;
export const PINNED_CAP = PINNED_COLUMNS * PINNED_ROWS;

/** The pinned bots that still exist, in the person's order, and how many sit behind Show more. */
export function pinnedTiles(rows: readonly BotRowData[], pinned: readonly string[], expanded: boolean): { readonly shown: BotRowData[]; readonly hidden: number } {
  const all = pinned.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => r !== undefined);
  if (expanded || all.length <= PINNED_CAP) return { shown: all, hidden: 0 };
  return { shown: all.slice(0, PINNED_CAP), hidden: all.length - PINNED_CAP };
}

/** The roster: every bot not pinned, the main bot first, then bots that need the person, then working ones, else as listed. */
export function rosterRows(rows: readonly BotRowData[], pinned: readonly string[]): BotRowData[] {
  const rank = (r: BotRowData) => (r.role === "main" ? 0 : r.state === "needs-you" ? 1 : r.state === "working" ? 2 : 3);
  return rows
    .filter((r) => !pinned.includes(r.botId))
    .map((r, i) => ({ r, i }))
    .sort((a, b) => rank(a.r) - rank(b.r) || a.i - b.i)
    .map((x) => x.r);
}
