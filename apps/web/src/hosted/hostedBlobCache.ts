// Load outside the web entry and clear on host change or sign-out. Only MIME-checked
// assets up to 64 MiB fetched over Pen may become same-origin blob URLs.
import { HOSTED_ASSET_MAX_BYTES, HOSTED_HTTP_ORIGIN, hostedAssetHttp, registerHostedBlobCacheClear } from "./hostedHttp.ts";

/** Bounded blob LRU size (> combined upper cache capacities: assetUrls 256 + longLived 200 + surfaceIcons 256 = 712). */
const MAX_HOSTED_ASSET_BLOBS = 768;

// All entries with a cacheKey count toward the byte budget. Only unpinned ones can be evicted.
// Chat and avatar consumers retain path-based URLs without pinning and rely on the entry cap.
const MAX_HOSTED_KEYED_BLOB_BYTES = 384 * 1024 * 1024;

/** Client-side concurrency cap ahead of PenFetcher's 16-waiter queue to prevent `fetch-busy` errors under burst loads. */
const MAX_CONCURRENT_ASSET_FETCHES = 4;

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const ENCODED_TRAVERSAL_RE = /%(?:00|2f|5c)/i;

/**
 * Explicit non-wildcard MIME allowlist safe to place inside a same-origin `blob:` URL on the hosted origin.
 * Active document/script types (`text/html`, `image/svg+xml`, `application/xhtml+xml`, JS) are intentionally excluded
 * so navigating or opening a blob URL can never execute attacker-controlled HTML/SVG in the hosted web origin.
 */
const SAFE_HOSTED_BLOB_MIMES: ReadonlySet<string> = new Set([
  "image/png",
  "image/jpeg",
  "image/jpg",
  "image/gif",
  "image/webp",
  "image/avif",
  "image/bmp",
  "image/x-icon",
  "image/vnd.microsoft.icon",
  "video/mp4",
  "video/webm",
  "video/ogg",
  "audio/mpeg",
  "audio/mp3",
  "audio/wav",
  "audio/x-wav",
  "audio/ogg",
  "audio/webm",
  "audio/aac",
  "audio/flac",
  "audio/mp4",
  "audio/m4a",
  "audio/opus",
  "application/pdf",
  "text/plain",
  "application/octet-stream",
]);

/** The result of one hosted blob load. `cancelled` means every caller aborted before it started, or the epoch moved. */
export type HostedBlobResult =
  | { readonly status: "ok"; readonly url: string; readonly bytes: number }
  | { readonly status: "offline" }
  | { readonly status: "failed"; readonly reason: "http" | "type" | "too_large" | "empty" | "invalid" }
  | { readonly status: "cancelled" };

export interface HostedBlobOptions {
  // Media Studio keys by item, variant and content hash because each listing mints a new URL.
  readonly cacheKey?: string | undefined;
  /** Aborting drops this caller. The fetch is skipped only when every caller aborted before it took a slot. */
  readonly signal?: AbortSignal | undefined;
  /** "high" goes to the front of the queue (an item the person opened or asked to download). */
  readonly priority?: "normal" | "high" | undefined;
}

interface BlobEntry {
  readonly url: string;
  readonly bytes: number;
  readonly keyed: boolean;
}

interface InFlightFetch {
  readonly task: Promise<HostedBlobResult>;
  /** Callers that may still abort; a caller without a signal never leaves, so the fetch is never skipped. */
  subscribers: number;
  started: boolean;
  cancel: () => void;
  promote: () => void;
}

interface FetchWaiter {
  readonly grant: () => void;
}

const blobCache = new Map<string, BlobEntry>();
const pins = new Map<string, number>();
const inFlightFetches = new Map<string, InFlightFetch>();
const blobEvictListeners = new Set<(key: string) => void>();
let blobEpoch = 0;
let keyedBytes = 0;

let activeFetches = 0;
const waitQueue: FetchWaiter[] = [];

/** Takes a slot now (calls `grant` synchronously) or queues; the returned function removes a still-queued waiter. */
function requestFetchSlot(priority: "normal" | "high", grant: () => void): { cancel: () => boolean; promote: () => void } {
  if (activeFetches < MAX_CONCURRENT_ASSET_FETCHES) {
    activeFetches += 1;
    grant();
    return { cancel: () => false, promote: () => undefined };
  }
  const waiter: FetchWaiter = {
    grant: () => {
      activeFetches += 1;
      grant();
    },
  };
  if (priority === "high") waitQueue.unshift(waiter);
  else waitQueue.push(waiter);
  return {
    cancel: () => {
      const index = waitQueue.indexOf(waiter);
      if (index < 0) return false;
      waitQueue.splice(index, 1);
      return true;
    },
    promote: () => {
      const index = waitQueue.indexOf(waiter);
      if (index > 0) {
        waitQueue.splice(index, 1);
        waitQueue.unshift(waiter);
      }
    },
  };
}

function releaseFetchSlot(): void {
  activeFetches = Math.max(0, activeFetches - 1);
  const next = waitQueue.shift();
  if (next) next.grant();
}

function revokeUrlSafe(url: string): void {
  try {
    if (typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(url);
    }
  } catch {
    // Ignore revocation failures in test environments without object URL support.
  }
}

function dropEntry(key: string): void {
  const entry = blobCache.get(key);
  if (!entry) return;
  blobCache.delete(key);
  if (entry.keyed) keyedBytes -= entry.bytes;
  revokeUrlSafe(entry.url);
}

function evictOverBudget(): void {
  const evicted: string[] = [];
  // Entry cap: oldest unpinned entries of any kind (unchanged for path-keyed callers, which never pin).
  if (blobCache.size > MAX_HOSTED_ASSET_BLOBS) {
    for (const key of [...blobCache.keys()]) {
      if (blobCache.size <= MAX_HOSTED_ASSET_BLOBS) break;
      if (!pins.has(key)) {
        dropEntry(key);
        evicted.push(key);
      }
    }
  }
  // Byte budget: oldest unpinned keyed entries only.
  if (keyedBytes > MAX_HOSTED_KEYED_BLOB_BYTES) {
    for (const [key, entry] of [...blobCache.entries()]) {
      if (keyedBytes <= MAX_HOSTED_KEYED_BLOB_BYTES) break;
      if (entry.keyed && !pins.has(key)) {
        dropEntry(key);
        evicted.push(key);
      }
    }
  }
  for (const key of evicted) {
    for (const listener of blobEvictListeners) {
      try {
        listener(key);
      } catch {
        // Keep eviction resilient across listeners.
      }
    }
  }
}

/** Drop remembered URLs when budget eviction revokes them. */
export function onEvictHostedAssetBlob(listener: (key: string) => void): () => void {
  blobEvictListeners.add(listener);
  return () => {
    blobEvictListeners.delete(listener);
  };
}

/** Revokes every cached `blob:` URL and advances the epoch so stale in-flight fetches cannot populate the cache. */
function clearBlobCache(): void {
  blobEpoch += 1;
  inFlightFetches.clear();
  for (const entry of blobCache.values()) {
    revokeUrlSafe(entry.url);
  }
  blobCache.clear();
  keyedBytes = 0;
}

registerHostedBlobCacheClear(clearBlobCache);

// Pin even before loading finishes. Release once. Host changes and sign-out revoke even pinned URLs.
export function retainHostedAssetBlob(key: string): () => void {
  pins.set(key, (pins.get(key) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const next = (pins.get(key) ?? 1) - 1;
    if (next <= 0) pins.delete(key);
    else pins.set(key, next);
  };
}

export function peekHostedAssetBlob(key: string): string | null {
  const entry = blobCache.get(key);
  if (!entry) return null;
  blobCache.delete(key);
  blobCache.set(key, entry);
  return entry.url;
}

/** Host-minted capability routes a hosted blob may come from: asset URLs, Media Studio library files, durable bot avatars and theme backgrounds. */
const HOSTED_ASSET_PREFIXES: ReadonlyArray<string> = [
  "/api/assets/",
  "/api/media-gen/file/",
  "/api/bots/avatars/",
  "/api/appearance/themes/",
];

/** Normalizes and validates a host-relative path under HOSTED_ASSET_PREFIXES (rejecting traversal, schemes, or non-asset routes). */
export function normalizeHostedAssetPath(rawPath: string): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed) || ENCODED_TRAVERSAL_RE.test(trimmed)) return null;
  if (!HOSTED_ASSET_PREFIXES.some((p) => trimmed.startsWith(p)) || trimmed.startsWith("//") || trimmed.includes("\\")) return null;
  try {
    const parsed = new URL(trimmed, HOSTED_HTTP_ORIGIN);
    if (parsed.origin !== HOSTED_HTTP_ORIGIN) return null;
    if (!HOSTED_ASSET_PREFIXES.some((p) => parsed.pathname.startsWith(p))) return null;
    const segments = parsed.pathname.split("/");
    if (segments.some((seg) => seg === "..")) return null;
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return null;
  }
}

/** Returns the normalized safe MIME type if allowed for hosted `blob:` URLs, or null if unsafe/unlisted. */
export function parseSafeHostedBlobMime(rawContentType: string | null | undefined): string | null {
  if (typeof rawContentType !== "string") return null;
  const mime = rawContentType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  return SAFE_HOSTED_BLOB_MIMES.has(mime) ? mime : null;
}

async function runHostedBlobFetch(normalizedPath: string, key: string, keyed: boolean, expectedEpoch: number): Promise<HostedBlobResult> {
  if (expectedEpoch !== blobEpoch) return { status: "cancelled" };
  const activeHttp = hostedAssetHttp();
  if (!activeHttp) return { status: "offline" };
  try {
    const response = await activeHttp.fetch(`${activeHttp.base}${normalizedPath}`, {
      method: "GET",
      cache: "no-store",
      credentials: "omit",
    });
    if (expectedEpoch !== blobEpoch) return { status: "cancelled" };
    if (!response.ok) return { status: "failed", reason: "http" };

    const validatedMime = parseSafeHostedBlobMime(response.headers.get("content-type"));
    if (!validatedMime) return { status: "failed", reason: "type" };

    const contentLengthHeader = response.headers.get("content-length");
    if (contentLengthHeader !== null) {
      const declaredLength = Number(contentLengthHeader.trim());
      if (Number.isFinite(declaredLength) && declaredLength > HOSTED_ASSET_MAX_BYTES) {
        return { status: "failed", reason: "too_large" };
      }
    }

    const bytes = await response.arrayBuffer();
    if (expectedEpoch !== blobEpoch) return { status: "cancelled" };
    if (bytes.byteLength === 0) return { status: "failed", reason: "empty" };
    if (bytes.byteLength > HOSTED_ASSET_MAX_BYTES) return { status: "failed", reason: "too_large" };

    const blob = new Blob([bytes], { type: validatedMime });
    const blobUrl = URL.createObjectURL(blob);
    if (expectedEpoch !== blobEpoch) {
      revokeUrlSafe(blobUrl);
      return { status: "cancelled" };
    }

    const prior = blobCache.get(key);
    if (prior !== undefined && prior.url !== blobUrl) dropEntry(key);
    blobCache.set(key, { url: blobUrl, bytes: bytes.byteLength, keyed });
    if (keyed) keyedBytes += bytes.byteLength;
    evictOverBudget();
    return { status: "ok", url: blobUrl, bytes: bytes.byteLength };
  } catch {
    // A transport error after the session dropped reads as offline; anything else is a failed load.
    return hostedAssetHttp() ? { status: "failed", reason: "http" } : { status: "offline" };
  }
}

function startHostedBlobFetch(
  normalizedPath: string,
  key: string,
  keyed: boolean,
  priority: "normal" | "high",
  inFlightKey: string,
): InFlightFetch {
  const expectedEpoch = blobEpoch;
  let resolveTask: (result: HostedBlobResult) => void = () => undefined;
  const task = new Promise<HostedBlobResult>((resolve) => {
    resolveTask = resolve;
  });
  const flight: InFlightFetch = { task, subscribers: 0, started: false, cancel: () => undefined, promote: () => undefined };
  inFlightFetches.set(inFlightKey, flight);
  const finish = (result: HostedBlobResult) => {
    if (inFlightFetches.get(inFlightKey) === flight) inFlightFetches.delete(inFlightKey);
    resolveTask(result);
  };
  const slot = requestFetchSlot(priority, () => {
    flight.started = true;
    void runHostedBlobFetch(normalizedPath, key, keyed, expectedEpoch).then((result) => {
      releaseFetchSlot();
      finish(result);
    });
  });
  flight.cancel = () => {
    if (!flight.started && slot.cancel()) finish({ status: "cancelled" });
  };
  flight.promote = slot.promote;
  return flight;
}

// Fetch host-minted paths over the Pen session. Distinguish offline, unsafe MIME, size and HTTP
// failures from cancellation when all callers abort before dispatch or the session changes.
export function loadHostedAssetBlob(relativeUrl: string, options: HostedBlobOptions = {}): Promise<HostedBlobResult> {
  const normalizedPath = normalizeHostedAssetPath(relativeUrl);
  if (!normalizedPath) return Promise.resolve({ status: "failed", reason: "invalid" });
  const keyed = typeof options.cacheKey === "string" && options.cacheKey !== "";
  const key = keyed ? (options.cacheKey as string) : normalizedPath;

  const existing = peekHostedAssetBlob(key);
  if (existing !== null) {
    const entry = blobCache.get(key);
    return Promise.resolve({ status: "ok", url: existing, bytes: entry?.bytes ?? 0 });
  }

  if (!hostedAssetHttp()) return Promise.resolve({ status: "offline" });
  if (typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return Promise.resolve({ status: "failed", reason: "invalid" });
  }
  const signal = options.signal;
  if (signal?.aborted) return Promise.resolve({ status: "cancelled" });

  const priority = options.priority ?? "normal";
  const inFlightKey = `${blobEpoch}:${key}`;
  const flight = inFlightFetches.get(inFlightKey) ?? startHostedBlobFetch(normalizedPath, key, keyed, priority, inFlightKey);
  if (priority === "high") flight.promote();
  if (!signal) {
    // A caller that cannot abort keeps the fetch alive for good.
    flight.subscribers = Number.POSITIVE_INFINITY;
    return flight.task;
  }
  flight.subscribers += 1;
  return new Promise<HostedBlobResult>((resolve) => {
    let left = false;
    const onAbort = () => {
      if (left) return;
      left = true;
      flight.subscribers -= 1;
      if (flight.subscribers <= 0) flight.cancel();
      resolve({ status: "cancelled" });
    };
    signal.addEventListener("abort", onAbort, { once: true });
    void flight.task.then((result) => {
      signal.removeEventListener("abort", onAbort);
      if (!left) {
        left = true;
        resolve(result);
      }
    });
  });
}
