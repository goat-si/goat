// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/roster_layout.rs
// How the desktop sidebar lays bots out: the person's pins in their order, then the rest by what each bot is doing. The
// phones lay out differently on purpose; that layout is only in the Rust file.

/** One bot of the roster, in roster order. `key` is the id its pin is saved under. */
export interface DesktopRosterRow {
  readonly key: string;
  readonly isMain: boolean;
  readonly activity: "idle" | "working" | "needs_you";
}

export interface DesktopRoster {
  readonly pinnedKeys: readonly string[];
  /** Pinned bots behind Show more. */
  readonly foldedPinnedCount: number;
  readonly unpinnedKeys: readonly string[];
}

const rank = (row: DesktopRosterRow): number => (row.isMain ? 0 : row.activity === "needs_you" ? 1 : row.activity === "working" ? 2 : 3);

/** `pinnedLimit`: how many pinned tiles fit before Show more; null shows every one. */
export function layoutDesktopRoster(rows: readonly DesktopRosterRow[], pins: readonly string[], pinnedLimit: number | null = null): DesktopRoster {
  const listed = new Set(rows.map((row) => row.key));
  const chosen = new Set(pins);
  const pinned = [...chosen].filter((key) => listed.has(key));
  const pinnedKeys = pinned.slice(0, pinnedLimit ?? pinned.length);
  return {
    pinnedKeys,
    foldedPinnedCount: pinned.length - pinnedKeys.length,
    unpinnedKeys: rows.filter((row) => !chosen.has(row.key)).sort((a, b) => rank(a) - rank(b)).map((row) => row.key),
  };
}
