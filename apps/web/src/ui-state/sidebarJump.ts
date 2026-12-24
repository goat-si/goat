// Keyboard slots for Cmd+1..9 (inner sidebar) and Cmd+Option+1..9 (far-left rail), read from the DOM in visual order.
// Owner directive 2026-12-12: the rail keeps its layout; only its shortcuts moved off Cmd+1..9.

/** Marks a far-left rail destination with its 0-based keyboard slot (Workspace numbers them top to bottom). */
export const RAIL_SLOT_ATTR = "data-rail-slot";

/** Spaces rows at the top of the Threads sidebar (mux/SpacesSection.tsx). */
const SPACE_ROW_SELECTOR = "[data-sidebar-spaces] [data-space-row]";

/**
 * The list items of the inner sidebar in modes other than Threads and Bots, in DOM (visual) order. A new sidebar list
 * joins Cmd+1..9 by marking its rows with data-sidebar-jump.
 */
export const INNER_SIDEBAR_JUMP_SELECTOR = [
  "[data-sidebar-jump]",
  "button[data-artifact-row]",
  "button[data-inbox-item]",
  "button[data-inbox-card]",
  "button[data-routine-sidebar-item]",
  "button[data-pulls-sidebar-status-item]",
  "button[data-pulls-sidebar-project]",
  "[data-usage-sidebar] button.us-sb-row",
  "button[data-settings-section]",
].join(",");

type QueryDoc = Pick<Document, "querySelectorAll">;

function isUsable(el: HTMLElement): boolean {
  if (el.closest('[hidden], [inert], [aria-hidden="true"]') !== null) return false;
  if ((el as HTMLButtonElement).disabled === true) return false;
  return typeof el.checkVisibility !== "function" || el.checkVisibility({ visibilityProperty: true });
}

function usable(doc: QueryDoc | null | undefined, selector: string): HTMLElement[] {
  if (!doc) return [];
  return Array.from(doc.querySelectorAll<HTMLElement>(selector)).filter(isUsable);
}

/** The Spaces rows the Threads sidebar shows, top to bottom (Cmd+1.. before Pinned and Priority). */
export function visibleSpaceRows(doc: QueryDoc | null | undefined): HTMLElement[] {
  return usable(doc, SPACE_ROW_SELECTOR);
}

/**
 * The top-level sections' Collapse all / Expand all button, or null when the sections are not on screen (#7001).
 * An aria-hidden ancestor still counts: the open command palette puts that on the whole app while it lists its items,
 * and the keyboard path already rests behind an overlay.
 */
export function topSectionsToggle(doc: QueryDoc | null | undefined): HTMLElement | null {
  const shown = (el: HTMLElement) => el.closest("[hidden], [inert]") === null
    && (typeof el.checkVisibility !== "function" || el.checkVisibility({ visibilityProperty: true }));
  return Array.from(doc?.querySelectorAll<HTMLElement>("[data-top-toggle-all]") ?? []).find(shown) ?? null;
}

/** The inner sidebar's list items in modes other than Threads and Bots. */
export function innerSidebarJumpItems(doc: QueryDoc | null | undefined): HTMLElement[] {
  return usable(doc, INNER_SIDEBAR_JUMP_SELECTOR);
}

/** The rail destination at a 0-based slot, or null when the rail has no such slot on screen. */
export function railSlotElement(doc: QueryDoc | null | undefined, index: number): HTMLElement | null {
  return usable(doc, `[${RAIL_SLOT_ATTR}="${index}"]`)[0] ?? null;
}

/** The rail destinations Cmd+Option+1..9 reaches right now, top to bottom (the command palette lists them). */
export function railSlotEntries(doc: QueryDoc | null | undefined): Array<{ readonly index: number; readonly name: string }> {
  const entries: Array<{ index: number; name: string }> = [];
  for (const el of usable(doc, `[${RAIL_SLOT_ATTR}]`)) {
    const index = Number(el.getAttribute(RAIL_SLOT_ATTR));
    const name = el.getAttribute("data-rail-slot-name") ?? "";
    if (Number.isInteger(index) && index >= 0 && index < 9 && name !== "") entries.push({ index, name });
  }
  return entries.toSorted((a, b) => a.index - b.index);
}

const SIDEBAR_THREAD_ORDER_SYMBOL = Symbol.for("goat2.sidebarThreadOrder");

/** True when ThreadSidebarList is currently mounted in the DOM. */
export function hasMountedSidebarThreadList(
  doc: Pick<Document, "querySelectorAll"> | null | undefined,
): boolean {
  if (!doc) return false;
  const querySelector = (doc as Partial<Document>).querySelector;
  return typeof querySelector === "function" && querySelector.call(doc, "[data-goat2-thread-list]") !== null;
}

/** Reads visible sidebar thread IDs in display order for Cmd+1..9 thread jumping (v1 THREAD_JUMP_KEYBINDING_COMMANDS). */
export function visibleSidebarThreadIds(doc: Pick<Document, "querySelectorAll"> | null | undefined): string[] {
  if (!doc) return [];
  const listRoot = (doc as Partial<Document>).querySelector?.<HTMLElement>("[data-goat2-thread-list]");
  const virtualOrder = listRoot
    ? (listRoot as unknown as Record<symbol, unknown>)[SIDEBAR_THREAD_ORDER_SYMBOL]
    : undefined;
  if (Array.isArray(virtualOrder)) {
    return virtualOrder.filter((id): id is string => typeof id === "string" && id.length > 0);
  }
  const rows = doc.querySelectorAll<HTMLElement>("[data-goat2-thread-list] [data-sidebar-row]");
  const ids: string[] = [];
  for (const row of rows) {
    const raw = row.getAttribute("data-sidebar-row");
    if (!raw || raw.endsWith(":more") || raw.startsWith("shelf:")) continue;
    const sep = raw.indexOf("::");
    const threadId = sep >= 0 ? raw.slice(sep + 2) : raw;
    if (threadId) ids.push(threadId);
  }
  return ids;
}
