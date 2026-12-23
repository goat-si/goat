// The bot sidebar's pure rules (PRD v3 A3, D3/D4): the pinned grid shows at most two rows before Show more, and the
// roster lists bots only (no threads, no Now strip), each pinned bot once in the grid.
import { layoutBotRoster, type BotRosterSections } from "@goat2/client/bot-roster";
import type { BotRowData } from "../host/store.ts";

/** Most tiles per row in the pinned grid (the default sidebar); a narrower sidebar wraps to fewer whole tiles (botHome.css). */
export const PINNED_COLUMNS = 4;
/** Rows of tiles shown before Show more (A3: a bounded grid). */
export const PINNED_ROWS = 2;
/** A tile is never narrower than its 44 px face with the tile's border, padding and a little air. */
export const PINNED_TILE_MIN_PX = 52;
export const PINNED_GAP_PX = 4;

/**
 * Tiles per row in a pinned grid this wide, as botHome.css lays them out (a quarter of the row, at least
 * PINNED_TILE_MIN_PX); the full PINNED_COLUMNS before the grid is measured.
 */
export function pinnedColumns(gridWidth: number): number {
  if (!(gridWidth > 0)) return PINNED_COLUMNS;
  const fit = Math.floor((gridWidth + PINNED_GAP_PX) / (PINNED_TILE_MIN_PX + PINNED_GAP_PX));
  return Math.max(1, Math.min(PINNED_COLUMNS, fit));
}

const ACTIVITY = { "needs-you": "needs_you", working: "working", idle: "idle" } as const;

const layout = (rows: readonly BotRowData[], pinned: readonly string[], grid?: { readonly showAll: boolean; readonly pinnedLimit: number }): BotRosterSections =>
  layoutBotRoster({ ...grid, style: "desktop", rows: rows.map((r) => ({ key: r.botId, isMain: r.role === "main", activity: ACTIVITY[r.state] })), pinnedKeys: pinned });

function rowsOf(rows: readonly BotRowData[], keys: readonly string[]): BotRowData[] {
  const byId = new Map(rows.map((r) => [r.botId, r]));
  return keys.flatMap((key) => byId.get(key) ?? []);
}

/** The pinned bots that still exist, in the person's order, and how many sit behind Show more (PINNED_ROWS rows of `columns`). */
export function pinnedTiles(rows: readonly BotRowData[], pinned: readonly string[], expanded: boolean, columns: number = PINNED_COLUMNS): { readonly shown: BotRowData[]; readonly hidden: number } {
  const { pinnedKeys, foldedPinnedCount } = layout(rows, pinned, { showAll: expanded, pinnedLimit: columns * PINNED_ROWS });
  return { shown: rowsOf(rows, pinnedKeys), hidden: foldedPinnedCount };
}

/** The roster: every bot not pinned, the main bot first, then bots that need the person, then working ones, else as listed. */
export function rosterRows(rows: readonly BotRowData[], pinned: readonly string[]): BotRowData[] {
  return rowsOf(rows, layout(rows, pinned).unpinnedKeys);
}
