// Media Studio library helpers shared by Web and Mobile: filters, query strings, aspect ratios, balanced masonry
// columns and capability-URL freshness for `GET /api/media-gen/library` items.
import type { MediaKind, MediaLibraryItem } from "@goat2/contracts-rs";

export type MediaLibraryFilter = "all" | "images" | "videos" | "saved";

export const MEDIA_LIBRARY_FILTERS: ReadonlyArray<MediaLibraryFilter> = ["all", "images", "videos", "saved"];

/** Aspect ratios the studio offers, in picker order (a model may support fewer). */
export const MEDIA_STUDIO_RATIOS: ReadonlyArray<string> = ["1:1", "16:9", "9:16", "4:5", "3:2"];

export interface MediaLibraryQuery {
  readonly filter: MediaLibraryFilter;
  readonly cursor?: string | null | undefined;
  readonly limit?: number | undefined;
}

/** The query string (with its leading "?") for one library page. */
export function buildMediaLibraryQuery(query: MediaLibraryQuery): string {
  const params: string[] = [];
  const kind: MediaKind | null = query.filter === "images" ? "image" : query.filter === "videos" ? "video" : null;
  if (kind) params.push(`kind=${kind}`);
  if (query.filter === "saved") params.push("saved=true");
  if (query.cursor) params.push(`cursor=${encodeURIComponent(query.cursor)}`);
  if (query.limit !== undefined) params.push(`limit=${Math.max(1, Math.min(100, Math.floor(query.limit)))}`);
  return params.length > 0 ? `?${params.join("&")}` : "";
}

/** Whether an item belongs in a filter (used after a local save toggle or a fresh generation). */
export function mediaItemMatchesFilter(item: Pick<MediaLibraryItem, "kind" | "saved">, filter: MediaLibraryFilter): boolean {
  if (filter === "images") return item.kind === "image";
  if (filter === "videos") return item.kind === "video";
  if (filter === "saved") return item.saved;
  return true;
}

/** Width over height for a "W:H" ratio, else the pixel size, else 1. Clamped to a sane band for layout. */
export function mediaAspect(ratio?: string | null, width?: number | null, height?: number | null): number {
  let value = Number.NaN;
  if (width && height && width > 0 && height > 0) {
    value = width / height;
  } else if (ratio) {
    const match = /^\s*(\d+(?:\.\d+)?)\s*[:x/]\s*(\d+(?:\.\d+)?)\s*$/.exec(ratio);
    if (match) {
      const w = Number(match[1]);
      const h = Number(match[2]);
      if (w > 0 && h > 0) value = w / h;
    }
  }
  if (!Number.isFinite(value) || value <= 0) return 1;
  return Math.min(4, Math.max(0.25, value));
}

/**
 * Splits items into `columnCount` columns, placing each item in the currently shortest column (by summed height at
 * unit width), so columns end close together while keeping newest-first reading order across the top.
 */
export function balanceMasonryColumns<T>(
  items: ReadonlyArray<T>,
  columnCount: number,
  aspectOf: (item: T) => number,
): T[][] {
  const count = Math.max(1, Math.floor(columnCount));
  const columns: T[][] = Array.from({ length: count }, () => []);
  const heights = new Array<number>(count).fill(0);
  for (const item of items) {
    let target = 0;
    for (let i = 1; i < count; i += 1) {
      if ((heights[i] ?? 0) < (heights[target] ?? 0) - 1e-9) target = i;
    }
    columns[target]?.push(item);
    heights[target] = (heights[target] ?? 0) + 1 / Math.max(0.25, aspectOf(item));
  }
  return columns;
}

/** True when any item's capability URLs expire within `marginMs` (refetch the page to mint fresh ones). */
export function mediaLibraryUrlsStale(
  items: ReadonlyArray<Pick<MediaLibraryItem, "urlsExpireAtMs">>,
  nowMs: number,
  marginMs = 5 * 60_000,
): boolean {
  return items.some((item) => item.urlsExpireAtMs !== undefined && item.urlsExpireAtMs - nowMs <= marginMs);
}

/** Merges a fresher page into the current list by id, newest first, without duplicates. */
export function mergeMediaLibraryItems(
  current: ReadonlyArray<MediaLibraryItem>,
  incoming: ReadonlyArray<MediaLibraryItem>,
): MediaLibraryItem[] {
  const byId = new Map<string, MediaLibraryItem>();
  for (const item of current) byId.set(item.id, item);
  for (const item of incoming) byId.set(item.id, item);
  return [...byId.values()].sort((a, b) => b.createdAtMs - a.createdAtMs || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0));
}
