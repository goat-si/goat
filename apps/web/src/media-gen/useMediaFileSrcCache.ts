// Media Studio's hosted file state: one entry per library file (item id, variant, content hash) that tiles, the lightbox
// and the chat panel read through useSyncExternalStore. Loads go through loadHostedAssetBlob with that identity as the
// cache key, so a relist that re-mints every capability URL costs no request. Callers start and cancel loads from ref
// and observer callbacks (no React effects); a cancel skips a load that has not started yet. A clear (host change,
// sign-out) resets every entry, and entries still wanted load again once the hosted HTTP transport is ready. An entry
// the hosted cache evicts to stay within its budget (its blob URL is revoked) goes back to idle the same way.
import type { MediaLibraryItem } from "@goat2/client";
import {
  HOSTED_ASSET_MAX_BYTES,
  isHostedWeb,
  onClearHostedAssetBlobs,
  onHostedHttpReady,
} from "../hosted/hostedHttp.ts";
import {
  loadHostedAssetBlob,
  onEvictHostedAssetBlob,
  peekHostedAssetBlob,
  retainHostedAssetBlob,
  type HostedBlobResult,
} from "../hosted/hostedBlobCache.ts";
import { downloadMediaItem } from "./api.ts";

export type MediaVariant = "thumb" | "full";

export type MediaFileState =
  | { readonly kind: "idle" }
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly src: string }
  | { readonly kind: "failed"; readonly reason: "http" | "type" | "empty" | "invalid" | "missing" | "broken" }
  | { readonly kind: "offline" }
  | { readonly kind: "tooLarge"; readonly sizeBytes: number };

export const MEDIA_FILE_IDLE: MediaFileState = { kind: "idle" };
const LOADING: MediaFileState = { kind: "loading" };
const OFFLINE: MediaFileState = { kind: "offline" };

type MediaFileItem = Pick<MediaLibraryItem, "id" | "sha256" | "url" | "thumbUrl" | "sizeBytes" | "kind" | "fileName">;

/** Cache identity of one library file: stable across the capability URLs the host re-mints on every listing. */
export function mediaFileKey(item: Pick<MediaLibraryItem, "id" | "sha256">, variant: MediaVariant): string {
  return "media:" + item.id + ":" + variant + ":" + item.sha256;
}

/** The capability URL for a variant: images have a small preview; videos only have the full file. */
export function mediaVariantUrl(item: Pick<MediaLibraryItem, "url" | "thumbUrl">, variant: MediaVariant): string | null {
  return (variant === "thumb" ? item.thumbUrl : item.url) ?? null;
}

/** Whether the hosted web cannot carry this item's full file (the Pen asset path stops at 64 MiB). */
export function exceedsHostedMediaLimit(item: Pick<MediaLibraryItem, "sizeBytes">): boolean {
  return item.sizeBytes > HOSTED_ASSET_MAX_BYTES;
}

interface Entry {
  state: MediaFileState;
  generation: number;
  demand: number;
  url: () => string | null;
  priority: "normal" | "high";
  controller: AbortController | null;
  readonly listeners: Set<() => void>;
}

const entries = new Map<string, Entry>();
let wired = false;

function entryFor(key: string): Entry {
  let entry = entries.get(key);
  if (!entry) {
    entry = { state: MEDIA_FILE_IDLE, generation: 0, demand: 0, url: () => null, priority: "normal", controller: null, listeners: new Set() };
    entries.set(key, entry);
  }
  return entry;
}

function setState(entry: Entry, state: MediaFileState): void {
  if (entry.state === state) return;
  entry.state = state;
  for (const listener of [...entry.listeners]) listener();
}

/** Drops an idle entry nobody uses; a loaded one stays, so a remount or a resubscribe never loses its state. */
function prune(key: string, entry: Entry): void {
  if (entry.state.kind === "idle" && entry.demand === 0 && entry.listeners.size === 0 && entry.controller === null) {
    entries.delete(key);
  }
}

function stateOf(result: HostedBlobResult): MediaFileState | null {
  switch (result.status) {
    case "ok":
      return { kind: "ready", src: result.url };
    case "offline":
      return OFFLINE;
    case "cancelled":
      return null;
    case "failed":
      return result.reason === "too_large" ? { kind: "tooLarge", sizeBytes: HOSTED_ASSET_MAX_BYTES + 1 } : { kind: "failed", reason: result.reason };
  }
}

function start(key: string, entry: Entry): void {
  const cached = peekHostedAssetBlob(key);
  if (cached !== null) {
    if (entry.state.kind !== "ready" || entry.state.src !== cached) setState(entry, { kind: "ready", src: cached });
    return;
  }
  const url = entry.url();
  if (!url) {
    setState(entry, { kind: "failed", reason: "missing" });
    return;
  }
  entry.controller?.abort();
  const controller = new AbortController();
  entry.controller = controller;
  const generation = (entry.generation += 1);
  setState(entry, LOADING);
  void loadHostedAssetBlob(url, { cacheKey: key, signal: controller.signal, priority: entry.priority }).then((result) => {
    if (entry.controller === controller) entry.controller = null;
    if (entry.generation !== generation) return;
    const next = stateOf(result);
    if (next === null) setState(entry, MEDIA_FILE_IDLE);
    else setState(entry, next);
    prune(key, entry);
  });
}

function wire(): void {
  if (wired) return;
  wired = true;
  onClearHostedAssetBlobs(() => {
    // Every blob URL was just revoked. Entries go back to idle; wanted ones load again when the transport is ready
    // (a clear on host change runs before the new source is installed, so loading here would reach the old host).
    for (const [key, entry] of entries) {
      entry.generation += 1;
      entry.controller?.abort();
      entry.controller = null;
      setState(entry, MEDIA_FILE_IDLE);
      prune(key, entry);
    }
  });
  onHostedHttpReady(() => {
    for (const [key, entry] of entries) {
      if (entry.demand > 0 && (entry.state.kind === "idle" || entry.state.kind === "offline")) start(key, entry);
    }
  });
  onEvictHostedAssetBlob((key) => {
    // The blob URL this entry handed out was just revoked: forget it, and load again if someone still wants the file
    // (after the eviction pass, not inside it).
    const entry = entries.get(key);
    if (!entry || entry.state.kind !== "ready") return;
    entry.generation += 1;
    setState(entry, MEDIA_FILE_IDLE);
    if (entry.demand > 0) {
      queueMicrotask(() => {
        if (entry.demand > 0 && entry.state.kind === "idle" && entries.get(key) === entry) start(key, entry);
      });
    } else {
      prune(key, entry);
    }
  });
}

/** Subscribes to one file's state (useSyncExternalStore). */
export function subscribeMediaFile(key: string, listener: () => void): () => void {
  wire();
  const entry = entryFor(key);
  entry.listeners.add(listener);
  return () => {
    entry.listeners.delete(listener);
    prune(key, entry);
  };
}

/** One file's current state (useSyncExternalStore snapshot; stable until it changes). */
export function getMediaFileState(key: string): MediaFileState {
  return entries.get(key)?.state ?? MEDIA_FILE_IDLE;
}

/**
 * Says a consumer wants this file now (a tile near the viewport, an open lightbox). Starts a load when none is running
 * or done; the returned function withdraws, and the last withdrawal cancels a load that has not started yet.
 */
export function requestMediaFile(key: string, url: () => string | null, priority: "normal" | "high" = "normal"): () => void {
  wire();
  const entry = entryFor(key);
  entry.demand += 1;
  entry.url = url;
  if (priority === "high") entry.priority = "high";
  const kind = entry.state.kind;
  // A ready entry is reused only while the hosted cache still holds its blob URL. A clear or an eviction normally
  // resets the entry first; this check also covers a URL that left the cache any other way.
  const stale = entry.state.kind === "ready" && peekHostedAssetBlob(key) !== entry.state.src;
  if (stale || (kind !== "ready" && kind !== "loading" && kind !== "tooLarge")) {
    start(key, entry);
  }
  let withdrawn = false;
  return () => {
    if (withdrawn) return;
    withdrawn = true;
    entry.demand = Math.max(0, entry.demand - 1);
    if (entry.demand === 0) {
      entry.priority = "normal";
      if (entry.state.kind === "loading") {
        // Abort (skips the fetch if it has not started) and reset now, so a remount (React StrictMode) starts or
        // rejoins cleanly instead of waiting on a result this entry will ignore.
        entry.generation += 1;
        entry.controller?.abort();
        entry.controller = null;
        setState(entry, MEDIA_FILE_IDLE);
      }
    }
    prune(key, entry);
  };
}

/** Keeps the file's cached blob out of eviction while a consumer shows it. */
export function holdMediaFile(key: string): () => void {
  return retainHostedAssetBlob(key);
}

/** Retry after a failure: the next request (or this call while wanted) loads again with the item's current URL. */
export function retryMediaFile(key: string): void {
  const entry = entries.get(key);
  if (!entry) return;
  setState(entry, MEDIA_FILE_IDLE);
  if (entry.demand > 0) start(key, entry);
}

/**
 * A relist brought a new capability URL: a file that failed with the old one (an expired link, a host that went away)
 * tries once more with the new one while someone still wants it.
 */
export function retryFailedMediaFile(key: string): void {
  const entry = entries.get(key);
  if (entry && entry.state.kind === "failed" && entry.demand > 0) start(key, entry);
}

export class MediaTooLargeForWebError extends Error {
  constructor() {
    super("This file is larger than the web can carry.");
    this.name = "MediaTooLargeForWebError";
  }
}

/**
 * Downloads an item's full file. On the hosted web it goes through the 64 MiB asset path and reuses a cached original
 * (the JSON path that downloadMediaItem uses stops at 8 MiB: packages/pen-protocol/src/client/http1.ts); the desktop and
 * local web keep downloadMediaItem.
 */
export async function downloadMediaItemFile(item: MediaFileItem): Promise<void> {
  if (!isHostedWeb()) {
    await downloadMediaItem(item);
    return;
  }
  if (exceedsHostedMediaLimit(item)) throw new MediaTooLargeForWebError();
  const key = mediaFileKey(item, "full");
  const release = holdMediaFile(key);
  try {
    const result = await loadHostedAssetBlob(item.url ?? "", { cacheKey: key, priority: "high" });
    if (result.status === "failed" && result.reason === "too_large") throw new MediaTooLargeForWebError();
    if (result.status !== "ok") throw new Error("Download failed (" + result.status + ")");
    const anchor = document.createElement("a");
    anchor.href = result.url;
    anchor.download = item.fileName;
    anchor.rel = "noopener";
    document.body.append(anchor);
    anchor.click();
    anchor.remove();
  } finally {
    // The browser reads the blob after the click returns; keep it pinned a little longer.
    window.setTimeout(release, 30_000);
  }
}
