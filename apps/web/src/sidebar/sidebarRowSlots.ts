// The person's (or an agent's) arrangement of a two-line thread row: `layout.sidebarRowSlots`, ordered items per line.
// Pure: the row draws it (components/sidebar/SidebarRowSlotLines.tsx) and the Theme Studio edits it.

export const ROW_SLOT_LINES = ["top", "middle", "bottom"] as const;
export type RowSlotLine = (typeof ROW_SLOT_LINES)[number];

/** Every item and its options, the default option first. */
export const ROW_SLOT_ITEMS = {
  projectIcon: [],
  projectName: [],
  title: ["truncate", "wrap"],
  environment: ["wide", "compact"],
  branch: ["wide", "compact"],
  terminals: [],
  subagents: [],
  pullRequest: [],
  issues: [],
  agents: [],
  time: [],
  spacer: [],
} as const satisfies Readonly<Record<string, readonly string[]>>;
export type RowSlotItemId = keyof typeof ROW_SLOT_ITEMS;

export const MAX_ROW_SPACERS = 6;
/** Items this app has no value for. They stay in the arrangement for the apps that do. */
export const UNAVAILABLE_ROW_ITEMS: ReadonlySet<RowSlotItemId> = new Set(["issues"]);

export interface RowSlotItem {
  readonly id: RowSlotItemId;
  readonly option: string | null;
}

export interface RowSlots {
  readonly top: ReadonlyArray<RowSlotItem>;
  readonly middle: ReadonlyArray<RowSlotItem>;
  readonly bottom: ReadonlyArray<RowSlotItem>;
  readonly hidden: ReadonlyArray<RowSlotItem>;
  /** Lines that keep their height when nothing in them has a value. */
  readonly keep: ReadonlyArray<"middle" | "bottom">;
}

/** What GOAT draws without an arrangement, as one: where the editor starts. */
export const DEFAULT_ROW_SLOTS: RowSlots = {
  top: items("agents", "title", "terminals"),
  middle: items("projectName", "spacer", "pullRequest", "environment:compact"),
  bottom: [],
  hidden: items("projectIcon", "branch", "subagents", "time", "issues"),
  keep: [],
};

function items(...names: readonly string[]): ReadonlyArray<RowSlotItem> {
  return names.flatMap((name) => readItem(name) ?? []);
}

function readItem(raw: unknown): RowSlotItem | null {
  if (typeof raw !== "string") return null;
  const [name = "", option] = raw.split(":");
  if (!Object.hasOwn(ROW_SLOT_ITEMS, name)) return null;
  const id = name as RowSlotItemId;
  const options: readonly string[] = ROW_SLOT_ITEMS[id];
  return { id, option: options.find((known) => known === option) ?? options[0] ?? null };
}

/**
 * An arrangement of any shape as a complete one, or null when there is none. Unknown and repeated items are left out, and
 * the title always shows.
 */
export function readRowSlots(raw: unknown): RowSlots | null {
  if (typeof raw !== "object" || raw === null) return null;
  const source = raw as Readonly<Record<string, unknown>>;
  const seen = new Set<RowSlotItemId>();
  let spacers = 0;
  const line = (name: string): RowSlotItem[] => {
    const items = source[name];
    return (Array.isArray(items) ? items : []).flatMap((value) => {
      const item = readItem(value);
      if (!item) return [];
      if (item.id === "spacer") {
        spacers += 1;
        return name === "hidden" || spacers > MAX_ROW_SPACERS ? [] : [item];
      }
      if (seen.has(item.id) || (name === "hidden" && item.id === "title")) return [];
      seen.add(item.id);
      return [item];
    });
  };
  const lines = { top: line("top"), middle: line("middle"), bottom: line("bottom"), hidden: line("hidden") };
  if (seen.size === 0) return null;
  if (!seen.has("title")) lines.middle.unshift({ id: "title", option: "truncate" });
  const keep = Array.isArray(source["keep"]) ? source["keep"] : [];
  return { ...lines, keep: (["middle", "bottom"] as const).filter((name) => keep.includes(name)) };
}

/** The arrangement as the host stores it: a default option is left out. */
export function rowSlotsToLayout(slots: RowSlots): Readonly<Record<string, readonly string[]>> {
  const write = (items: ReadonlyArray<RowSlotItem>) =>
    items.map(({ id, option }) => (option && option !== ROW_SLOT_ITEMS[id][0] ? `${id}:${option}` : id));
  return {
    top: write(slots.top),
    middle: write(slots.middle),
    bottom: write(slots.bottom),
    hidden: write(slots.hidden),
    keep: slots.keep,
  };
}
