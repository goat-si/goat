// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/roster_layout.rs
// How the desktop sidebar lays bots out: the person's pins in their order, then the main bot, then the rest newest first.
// The phones lay out differently on purpose; that layout is only in the Rust file.

/** One bot of the roster, in roster order. `key` is the id its pin is saved under. */
export interface DesktopRosterRow {
  readonly key: string;
  readonly isMain: boolean;
  /** When the bot last had a message or a run. Absent when unknown: such a bot comes last. */
  readonly lastActivityAtMs?: number;
}

export interface DesktopRoster {
  readonly pinnedKeys: readonly string[];
  /** Pinned bots behind Show more. */
  readonly foldedPinnedCount: number;
  readonly unpinnedKeys: readonly string[];
}

/** The main bot, then newest first. Equal times go by key, so the order never depends on which bot arrived first. */
function compareRows(a: DesktopRosterRow, b: DesktopRosterRow): number {
  if (a.isMain !== b.isMain) return a.isMain ? -1 : 1;
  const [aAt, bAt] = [a.lastActivityAtMs ?? -Infinity, b.lastActivityAtMs ?? -Infinity];
  if (aAt !== bAt) return bAt > aAt ? 1 : -1;
  return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
}

/** `pinnedLimit`: how many pinned tiles fit before Show more; null shows every one. */
export function layoutDesktopRoster(rows: readonly DesktopRosterRow[], pins: readonly string[], pinnedLimit: number | null = null): DesktopRoster {
  const listed = new Set(rows.map((row) => row.key));
  const chosen = new Set(pins);
  const pinned = [...chosen].filter((key) => listed.has(key));
  const pinnedKeys = pinned.slice(0, pinnedLimit ?? pinned.length);
  return {
    pinnedKeys,
    foldedPinnedCount: pinned.length - pinnedKeys.length,
    unpinnedKeys: rows.filter((row) => !chosen.has(row.key)).sort(compareRows).map((row) => row.key),
  };
}
