// Where the items of a long list stand, and which of them are on screen. Every item of a layout has the same size, so this
// is arithmetic: no item is measured and a scroll position is exact.

/** grid: cards. list: one line each. side: two lines each, in the sidebar beside an open artifact. */
export type ItemsLayout = "grid" | "list" | "side";

export interface ItemsGeometry {
  readonly columns: number;
  readonly width: number;
  readonly height: number;
  readonly gap: number;
}

const CARD_MIN = 216;
const CARD_GAP = 12;
/** A card's title and meta lines, below its preview. */
const CARD_TEXT = 50;
/** Rows drawn above and below the visible ones. */
const OVERSCAN = 1;

export function itemsGeometry(layout: ItemsLayout, width: number): ItemsGeometry {
  if (layout === "list") return { columns: 1, width, height: 40, gap: 0 };
  if (layout === "side") return { columns: 1, width, height: 48, gap: 2 };
  const columns = Math.max(1, Math.floor((width + CARD_GAP) / (CARD_MIN + CARD_GAP)));
  const card = Math.floor((width - (columns - 1) * CARD_GAP) / columns);
  return { columns, width: card, height: Math.round(card * 0.58) + CARD_TEXT, gap: CARD_GAP };
}

export function itemPlace(geometry: ItemsGeometry, index: number): { readonly top: number; readonly left: number } {
  return { top: Math.floor(index / geometry.columns) * (geometry.height + geometry.gap), left: (index % geometry.columns) * (geometry.width + geometry.gap) };
}

export function itemsHeight(geometry: ItemsGeometry, count: number): number {
  const rows = Math.ceil(count / geometry.columns);
  return rows === 0 ? 0 : rows * (geometry.height + geometry.gap) - geometry.gap;
}

/** The items to draw, from the first to before the last. */
export function itemsInView(geometry: ItemsGeometry, count: number, scrollTop: number, viewport: number): { readonly from: number; readonly to: number } {
  const stride = geometry.height + geometry.gap;
  const first = Math.max(0, Math.floor(scrollTop / stride) - OVERSCAN);
  const last = Math.ceil((scrollTop + viewport) / stride) + OVERSCAN;
  return { from: Math.min(count, first * geometry.columns), to: Math.min(count, last * geometry.columns) };
}

/** The scroll position that shows the item, moved as little as possible. */
export function scrollToItem(geometry: ItemsGeometry, index: number, scrollTop: number, viewport: number): number {
  const { top } = itemPlace(geometry, index);
  if (top < scrollTop) return top;
  return top + geometry.height > scrollTop + viewport ? top + geometry.height - viewport : scrollTop;
}

/** The places in the list of the most items that are still in the order they were seen in; the others moved. */
function inSeenOrder(order: readonly number[]): ReadonlySet<number> {
  const before = new Int32Array(order.length).fill(-1);
  // ends[n]: where the run of n + 1 rising numbers that ends lowest ends.
  const ends: number[] = [];
  order.forEach((seen, at) => {
    if (seen < 0) return;
    let from = 0;
    for (let to = ends.length; from < to;) {
      const middle = (from + to) >> 1;
      if ((order[ends[middle] ?? 0] ?? 0) < seen) from = middle + 1;
      else to = middle;
    }
    before[at] = ends[from - 1] ?? -1;
    ends[from] = at;
  });
  const kept = new Set<number>();
  for (let at = ends.at(-1) ?? -1; at >= 0; at = before[at] ?? -1) kept.add(at);
  return kept;
}

/**
 * What a list shows while the person is further down, so nothing on screen moves: items that came in between the ones
 * already seen wait, and so do seen ones that moved up from top (the place of the first item on screen) or below it.
 * seen has each key's place when the list was last scrolled. The items to keep are in use and never wait.
 */
export function holdArrivals<T extends { readonly key: string }>(items: readonly T[], seen: ReadonlyMap<string, number> | null, top: number, keep: readonly (string | null)[]): { readonly items: readonly T[]; readonly arrived: number } {
  if (seen === null) return { items, arrived: 0 };
  const order = items.map((item) => seen.get(item.key) ?? -1);
  const last = order.findLastIndex((place) => place >= 0);
  let highest = -1;
  const moved = order.some((place) => { if (place < 0) return false; if (place < highest) return true; highest = place; return false; });
  const stayed = moved ? inSeenOrder(order) : null;
  // The next item that stayed was seen before this one: this one moved up past it.
  let next = Infinity;
  const waits = order.map(() => false);
  for (let at = last; at >= 0; at -= 1) {
    const place = order[at] ?? -1;
    if (place < 0) waits[at] = true;
    else if (stayed === null || stayed.has(at)) next = place;
    else waits[at] = place >= top && place > next;
  }
  const shown = items.filter((item, at) => !waits[at] || keep.includes(item.key));
  return shown.length === items.length ? { items, arrived: 0 } : { items: shown, arrived: items.length - shown.length };
}

/** The item a key goes to from this one; null for a key that does not move. */
export function itemAfterKey(geometry: ItemsGeometry, count: number, index: number, key: string, viewport: number): number | null {
  const page = Math.max(1, Math.floor(viewport / (geometry.height + geometry.gap))) * geometry.columns;
  const step = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: geometry.columns, ArrowUp: -geometry.columns, PageDown: page, PageUp: -page, Home: -count, End: count }[key];
  if (step === undefined || count === 0 || (geometry.columns === 1 && (key === "ArrowLeft" || key === "ArrowRight"))) return null;
  const to = index + step;
  // Up from the first row stays; down from above a short last row goes to its end.
  if (key === "ArrowUp" && to < 0) return index;
  return Math.max(0, Math.min(count - 1, to));
}
