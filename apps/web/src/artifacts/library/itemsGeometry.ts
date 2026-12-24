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

/**
 * What a list shows while the person is further down: items that came in between the ones already seen wait, so nothing
 * on screen moves. The items to keep are in use and never wait.
 */
export function holdArrivals<T extends { readonly key: string }>(items: readonly T[], seen: ReadonlySet<string> | null, keep: readonly (string | null)[]): { readonly items: readonly T[]; readonly arrived: number } {
  if (seen === null) return { items, arrived: 0 };
  const last = items.findLastIndex((item) => seen.has(item.key));
  const shown = items.filter((item, i) => i > last || seen.has(item.key) || keep.includes(item.key));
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
