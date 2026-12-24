// ART-UX (owner 2026-12-08): the hosted web's HTTP to the connected host over its E2EE Pen session (HostedPenTransport
// httpFetch / assetHttpFetch). HostProvider registers the source when it runs hosted; everywhere else there is none,
// and callers use the host's own HTTP origin (hostHttpBase) as before.

/** The Pen service origin requests to the host are made against (hostedPenTransport.ts PEN_SERVICE_HTTP_ORIGIN). */
export const HOSTED_HTTP_ORIGIN = "http://goat2.pen";

/** Maximum asset payload buffered into a browser Blob URL over the hosted Pen tunnel (64 MiB). */
export const HOSTED_ASSET_MAX_BYTES = 64 * 1024 * 1024;

/** Bounded blob LRU size (> combined upper cache capacities: assetUrls 256 + longLived 200 + surfaceIcons 256 = 712). */
const MAX_HOSTED_ASSET_BLOBS = 768;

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

export interface HostedHttp {
  readonly fetch: typeof fetch;
  readonly base: string;
}

let source: (() => typeof fetch | null) | null = null;
let assetSource: (() => typeof fetch | null) | null = null;

const blobCache = new Map<string, string>();
const inFlightFetches = new Map<string, Promise<string | null>>();
const blobClearListeners = new Set<() => void>();
const httpReadyListeners = new Set<() => void>();
let blobEpoch = 0;
let clearingBlobs = false;

let activeFetches = 0;
const waitQueue: Array<() => void> = [];

function acquireFetchSlot(): Promise<void> {
  if (activeFetches < MAX_CONCURRENT_ASSET_FETCHES) {
    activeFetches += 1;
    return Promise.resolve();
  }
  return new Promise<void>((resolve) => {
    waitQueue.push(() => {
      activeFetches += 1;
      resolve();
    });
  });
}

function releaseFetchSlot(): void {
  activeFetches = Math.max(0, activeFetches - 1);
  const next = waitQueue.shift();
  if (next) next();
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

/** Registers a callback invoked whenever hosted asset blobs are revoked (host switch, sign-out, disconnect). */
export function onClearHostedAssetBlobs(listener: () => void): () => void {
  blobClearListeners.add(listener);
  return () => {
    blobClearListeners.delete(listener);
  };
}

/** Registers a callback invoked whenever the hosted Pen HTTP transport becomes open/ready after connect or reconnect. */
export function onHostedHttpReady(listener: () => void): () => void {
  httpReadyListeners.add(listener);
  return () => {
    httpReadyListeners.delete(listener);
  };
}

/** Notifies mounted asset hooks that the hosted Pen HTTP transport is open and ready to fetch blobs again. */
export function notifyHostedHttpReady(): void {
  for (const listener of httpReadyListeners) {
    try {
      listener();
    } catch {
      // Keep notification resilient across listeners.
    }
  }
}

/** Revokes all cached hosted asset `blob:` URLs and advances the epoch so stale in-flight fetches cannot populate it. */
export function clearHostedAssetBlobs(): void {
  if (clearingBlobs) return;
  clearingBlobs = true;
  try {
    blobEpoch += 1;
    inFlightFetches.clear();
    for (const blobUrl of blobCache.values()) {
      revokeUrlSafe(blobUrl);
    }
    blobCache.clear();
    for (const listener of blobClearListeners) {
      try {
        listener();
      } catch {
        // Keep cleanup resilient across listeners.
      }
    }
  } finally {
    clearingBlobs = false;
  }
}

/** Registered once by HostProvider for the hosted browser workspace; null clears it (tests). */
export function setHostedHttpSource(
  next: (() => typeof fetch | null) | null,
  nextAsset?: (() => typeof fetch | null) | null,
): void {
  clearHostedAssetBlobs();
  source = next;
  assetSource = nextAsset !== undefined ? nextAsset : next;
  if (next !== null && (next() !== null || (assetSource?.() ?? null) !== null)) {
    notifyHostedHttpReady();
  }
}

/** HTTP to the connected host through the tunnel, or null when this is not the hosted web or no session is open. */
export function hostedHttp(): HostedHttp | null {
  const fetcher = source?.() ?? null;
  return fetcher === null ? null : { fetch: fetcher, base: HOSTED_HTTP_ORIGIN };
}

/** HTTP to the connected host for larger media/asset payloads (up to 64 MiB), falling back to `hostedHttp()`. */
export function hostedAssetHttp(): HostedHttp | null {
  const fetcher = assetSource?.() ?? source?.() ?? null;
  return fetcher === null ? null : { fetch: fetcher, base: HOSTED_HTTP_ORIGIN };
}

/** Whether this window runs the hosted web (a source is registered), open session or not. */
export function isHostedWeb(): boolean {
  return source !== null;
}

/** Host-minted capability routes a hosted blob may come from: asset URLs, Media Studio library files, and durable bot avatars. */
const HOSTED_ASSET_PREFIXES: ReadonlyArray<string> = [
  "/api/assets/",
  "/api/media-gen/file/",
  "/api/bots/avatars/",
  "/api/appearance/themes/",
];

/** Normalizes and validates a host-relative `/api/assets/...`, `/api/media-gen/file/...`, or `/api/bots/avatars/...` path (rejecting traversal, schemes, or non-asset routes). */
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

/**
 * Fetches a host-minted `/api/assets/...` path over the open Pen E2EE session and returns a same-origin `blob:` URL
 * backed by a bounded LRU cache. Fails closed (`null`) when disconnected, on unsafe MIME types (e.g. HTML/SVG),
 * oversized payloads (> 64 MiB), or when the hosted session epoch changes mid-flight.
 */
export async function fetchHostedAssetBlobUrl(relativeUrl: string): Promise<string | null> {
  const normalizedPath = normalizeHostedAssetPath(relativeUrl);
  if (!normalizedPath) return null;

  const existing = blobCache.get(normalizedPath);
  if (existing !== undefined) {
    // Refresh LRU recency.
    blobCache.delete(normalizedPath);
    blobCache.set(normalizedPath, existing);
    return existing;
  }

  const http = hostedAssetHttp();
  if (!http) return null;
  if (typeof URL === "undefined" || typeof URL.createObjectURL !== "function") return null;

  const expectedEpoch = blobEpoch;
  const inFlightKey = `${expectedEpoch}:${normalizedPath}`;
  const existingTask = inFlightFetches.get(inFlightKey);
  if (existingTask) return existingTask;

  const holder: { task: Promise<string | null> | null } = { task: null };
  const task = (async (): Promise<string | null> => {
    await acquireFetchSlot();
    try {
      if (expectedEpoch !== blobEpoch) return null;
      const activeHttp = hostedAssetHttp();
      if (!activeHttp) return null;
      const response = await activeHttp.fetch(`${activeHttp.base}${normalizedPath}`, {
        method: "GET",
        cache: "no-store",
        credentials: "omit",
      });
      if (expectedEpoch !== blobEpoch || !response.ok) return null;

      const validatedMime = parseSafeHostedBlobMime(response.headers.get("content-type"));
      if (!validatedMime) return null;

      const contentLengthHeader = response.headers.get("content-length");
      if (contentLengthHeader !== null) {
        const declaredLength = Number(contentLengthHeader.trim());
        if (Number.isFinite(declaredLength) && declaredLength > HOSTED_ASSET_MAX_BYTES) {
          return null;
        }
      }

      const bytes = await response.arrayBuffer();
      if (expectedEpoch !== blobEpoch) return null;
      if (bytes.byteLength === 0 || bytes.byteLength > HOSTED_ASSET_MAX_BYTES) return null;

      const blob = new Blob([bytes], { type: validatedMime });
      const blobUrl = URL.createObjectURL(blob);
      if (expectedEpoch !== blobEpoch) {
        revokeUrlSafe(blobUrl);
        return null;
      }

      const prior = blobCache.get(normalizedPath);
      if (prior !== undefined && prior !== blobUrl) {
        revokeUrlSafe(prior);
      }
      blobCache.delete(normalizedPath);
      blobCache.set(normalizedPath, blobUrl);
      while (blobCache.size > MAX_HOSTED_ASSET_BLOBS) {
        const oldestKey = blobCache.keys().next().value;
        if (oldestKey === undefined) break;
        const oldestUrl = blobCache.get(oldestKey);
        blobCache.delete(oldestKey);
        if (oldestUrl !== undefined) revokeUrlSafe(oldestUrl);
      }
      return blobUrl;
    } catch {
      return null;
    } finally {
      releaseFetchSlot();
      if (holder.task !== null && inFlightFetches.get(inFlightKey) === holder.task) {
        inFlightFetches.delete(inFlightKey);
      }
    }
  })();
  holder.task = task;

  inFlightFetches.set(inFlightKey, task);
  return task;
}
