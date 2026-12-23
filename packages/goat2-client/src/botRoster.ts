// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/roster_layout.rs
// Which bots a roster shows pinned, listed, folded and hidden. The phone and the desktop sidebar lay the same bots out
// differently on purpose; both layouts are rules of this file, so a client passes its rows and draws the answer.

/** Most bots a phone shows pinned, the main bot included. */
const PHONE_MAX_PINNED = 6;
/** Bots a phone pins before the person chose any. */
const PHONE_DEFAULT_PINNED = 3;
/** Unpinned bots a phone lists before Show all. */
const PHONE_COLLAPSED_UNPINNED = 6;

/** What a bot is doing, as its row, tile or room face shows it. */
export type BotActivity = "offline" | "idle" | "working" | "needs_you";

/** One bot of the roster, in roster order. `key` is the id pins and hidden bots are saved under. */
export interface BotRosterRow {
  readonly key: string;
  readonly isMain?: boolean;
  readonly activity?: BotActivity;
}

export interface BotRosterLayoutInput {
  /** phone: the main bot is always pinned, pins keep roster order. desktop: only the person's pins, in their order. */
  readonly style?: "phone" | "desktop";
  readonly rows: readonly BotRosterRow[];
  /** Null before the person chose. An empty list is a choice. */
  readonly pinnedKeys?: readonly string[] | null;
  readonly hiddenKeys?: readonly string[];
  /** phone: list every unpinned bot. desktop: show every pinned tile. */
  readonly showAll?: boolean;
  /** desktop: how many pinned tiles fit before Show more. */
  readonly pinnedLimit?: number | null;
}

/** A laid out roster. Every list holds row keys. */
export interface BotRosterSections {
  readonly defaultPinnedKeys: readonly string[];
  readonly pinnedKeys: readonly string[];
  /** Pinned bots behind Show more. */
  readonly foldedPinnedCount: number;
  readonly unpinnedKeys: readonly string[];
  readonly visibleUnpinnedKeys: readonly string[];
  /** Unpinned bots behind Show all. */
  readonly foldedUnpinnedCount: number;
  readonly hiddenKeys: readonly string[];
  readonly canPinMore: boolean;
  /** The unpinned list is long enough to fold. */
  readonly collapsible: boolean;
}

const keysOf = (rows: readonly BotRosterRow[]): string[] => rows.map((row) => row.key);

export function layoutBotRoster(input: BotRosterLayoutInput): BotRosterSections {
  const byKey = new Map<string, BotRosterRow>();
  for (const row of input.rows) if (row.key !== "" && !byKey.has(row.key)) byKey.set(row.key, row);
  const rows = [...byKey.values()];
  return input.style === "desktop" ? layoutDesktop(input, rows) : layoutPhone(input, rows);
}

function layoutPhone(input: BotRosterLayoutInput, rows: readonly BotRosterRow[]): BotRosterSections {
  // With several machines in one roster, only the first main bot is fixed.
  const main = rows.find((row) => row.isMain);
  const hidden = new Set(input.hiddenKeys);
  const isHidden = (row: BotRosterRow) => row !== main && hidden.has(row.key);
  const shown = keysOf(rows.filter((row) => !isHidden(row)));
  const defaultPinnedKeys = shown.slice(0, PHONE_DEFAULT_PINNED);
  const chosen = new Set(input.pinnedKeys ?? defaultPinnedKeys);
  const pinnedKeys = [...(main ? [main.key] : []), ...shown.filter((key) => key !== main?.key && chosen.has(key))].slice(0, PHONE_MAX_PINNED);
  const unpinnedKeys = shown.filter((key) => !pinnedKeys.includes(key));
  const visibleUnpinnedKeys = input.showAll ? unpinnedKeys : unpinnedKeys.slice(0, PHONE_COLLAPSED_UNPINNED);
  return {
    defaultPinnedKeys,
    pinnedKeys,
    foldedPinnedCount: 0,
    unpinnedKeys,
    visibleUnpinnedKeys,
    foldedUnpinnedCount: unpinnedKeys.length - visibleUnpinnedKeys.length,
    hiddenKeys: keysOf(rows.filter(isHidden)),
    canPinMore: pinnedKeys.length < PHONE_MAX_PINNED,
    collapsible: unpinnedKeys.length > PHONE_COLLAPSED_UNPINNED,
  };
}

/** The main bot first, then bots that need the person, then working ones. */
const desktopRank = (row: BotRosterRow): number => (row.isMain ? 0 : row.activity === "needs_you" ? 1 : row.activity === "working" ? 2 : 3);

function layoutDesktop(input: BotRosterLayoutInput, rows: readonly BotRosterRow[]): BotRosterSections {
  const hidden = new Set(input.hiddenKeys);
  const shown = rows.filter((row) => !hidden.has(row.key));
  const shownKeys = new Set(keysOf(shown));
  const chosen = new Set(input.pinnedKeys);
  const pinned = [...chosen].filter((key) => shownKeys.has(key));
  const pinnedKeys = input.showAll || input.pinnedLimit == null ? pinned : pinned.slice(0, Math.max(0, input.pinnedLimit));
  const unpinnedKeys = keysOf(shown.filter((row) => !chosen.has(row.key)).sort((a, b) => desktopRank(a) - desktopRank(b)));
  return {
    defaultPinnedKeys: [],
    pinnedKeys,
    foldedPinnedCount: pinned.length - pinnedKeys.length,
    unpinnedKeys,
    visibleUnpinnedKeys: unpinnedKeys,
    foldedUnpinnedCount: 0,
    hiddenKeys: keysOf(rows.filter((row) => hidden.has(row.key))),
    canPinMore: true,
    collapsible: false,
  };
}
