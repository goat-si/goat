import type { RosterModel, RosterRow } from "./contract.ts";

/** Bounded pinned grid: main plus pinned members, 2 rows x 3 at most. */
export const MAX_PINNED_BOTS = 6;
/** Pinned count before the person pins or unpins anything on this computer. */
export const DEFAULT_PINNED_BOTS = 3;
/** Unpinned rows shown before Show more. */
export const COLLAPSED_UNPINNED_BOTS = 6;

export interface RosterSectionEntry {
  readonly id: string;
  readonly kind: "main" | "member";
}

export interface RosterSections<E extends RosterSectionEntry> {
  readonly defaultPinnedIds: ReadonlyArray<string>;
  readonly pinned: ReadonlyArray<E>;
  readonly unpinned: ReadonlyArray<E>;
  readonly visibleUnpinned: ReadonlyArray<E>;
  readonly hiddenCount: number;
  readonly canPinMore: boolean;
  /** More than COLLAPSED_UNPINNED_BOTS unpinned bots: Show more / Show less applies. */
  readonly collapsible: boolean;
}

/**
 * Splits the roster into the pinned grid and the list, in roster order: the main bot always leads the
 * grid, then the saved pins (or the first three bots before any choice), at most six; the rest are rows,
 * six of them until Show more. Both the React Native list and the native view use this split.
 */
export function rosterSections<E extends RosterSectionEntry>(
  entries: ReadonlyArray<E>,
  customPinnedIds: ReadonlyArray<string> | null,
  showAll: boolean,
): RosterSections<E> {
  const defaultPinnedIds = entries
    .slice(0, Math.min(DEFAULT_PINNED_BOTS, entries.length))
    .map((entry) => entry.id);
  const active = new Set(customPinnedIds ?? defaultPinnedIds);
  const pinned = entries
    .filter((entry) => entry.kind === "main" || active.has(entry.id))
    .slice(0, MAX_PINNED_BOTS);
  const pinnedIds = new Set(pinned.map((entry) => entry.id));
  const unpinned = entries.filter((entry) => !pinnedIds.has(entry.id));
  const visibleUnpinned = showAll ? unpinned : unpinned.slice(0, COLLAPSED_UNPINNED_BOTS);
  return {
    defaultPinnedIds,
    pinned,
    unpinned,
    visibleUnpinned,
    hiddenCount: Math.max(0, unpinned.length - visibleUnpinned.length),
    canPinMore: pinned.length < MAX_PINNED_BOTS,
    collapsible: unpinned.length > COLLAPSED_UNPINNED_BOTS,
  };
}

/** Line heights React Native gives the roster's text at font scale 1 (natural line ~1.2x, text-xs 17, text-sm 19). */
const LINE = { name14: 17, subtitle13: 16, chip13: 17, header13: 16, rowName16: 20, more14: 19 } as const;

function tileHeight(row: RosterRow, scale: number): number {
  let height = 66 + 10 + LINE.name14 * scale;
  if (row.showSubtitle) height += 2 + LINE.subtitle13 * scale;
  if (row.unpin !== null) height += 4 + Math.max(48, Math.ceil(LINE.chip13 * scale) + 10);
  return height;
}

function rowHeight(row: RosterRow, scale: number): number {
  const subtitle = row.status === "plain" ? LINE.subtitle13 * scale : LINE.chip13 * scale + 6;
  return Math.max(64, 24 + LINE.rowName16 * scale + 4 + subtitle);
}

/**
 * The height React Native reserves for the native roster before the view has measured itself. The view
 * replaces it with its own measured height (setStyleSize), so this only has to be close.
 */
export function estimateRosterHeight(model: RosterModel, width: number): number {
  const scale = model.fontScale > 0 ? model.fontScale : 1;
  const pinned = model.rows.filter((row) => row.section === "pinned");
  const listed = model.rows.filter((row) => row.section === "list");
  const content = Math.max(0, width - 32);
  const only = pinned.length === 1 && pinned[0]?.showSubtitle === true;
  const tileWidth = only ? Math.min(280, content) : Math.min(112, Math.max(96, content * 0.31));
  const perLine = Math.max(1, Math.floor(content / Math.max(1, tileWidth)));
  let height = 12 + 20;
  for (let start = 0; start < pinned.length; start += perLine) {
    const line = pinned.slice(start, start + perLine);
    height += Math.max(...line.map((row) => tileHeight(row, scale))) + (start > 0 ? 16 : 0);
  }
  if (listed.length > 0) {
    height += (model.listHeader === null ? 0 : LINE.header13 * scale + 4) + 16;
    for (const row of listed) height += rowHeight(row, scale);
    if (model.more !== null) height += 8 + Math.max(48, Math.ceil(LINE.more14 * scale) + 18);
  }
  return Math.ceil(height);
}
