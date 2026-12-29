// Hosted windows use the connected host's E2EE Pen session. Other windows use hostHttpBase.
// Keep the blob cache out of the web entry and preload it when HostProvider registers a source.

/** The Pen service origin requests to the host are made against (hostedPenTransport.ts PEN_SERVICE_HTTP_ORIGIN). */
export const HOSTED_HTTP_ORIGIN = "http://goat2.pen";

export const HOSTED_ASSET_MAX_BYTES = 64 * 1024 * 1024;

export interface HostedHttp {
  readonly fetch: typeof fetch;
  readonly base: string;
}

let source: (() => typeof fetch | null) | null = null;
let assetSource: (() => typeof fetch | null) | null = null;

const blobClearListeners = new Set<() => void>();
const httpReadyListeners = new Set<() => void>();
let clearingBlobs = false;
/** Moves on every clear, so a blob request that waited for the cache module across a clear returns nothing. */
let clearGeneration = 0;
/** Revokes and empties the blob cache; set by hostedBlobCache.ts once it has loaded. */
let clearBlobCache: (() => void) | null = null;

export function registerHostedBlobCacheClear(clear: () => void): void {
  clearBlobCache = clear;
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
    clearGeneration += 1;
    clearBlobCache?.();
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
  // The hosted web will load blobs (avatars, chat assets, media): fetch the cache module now, beside the session setup,
  // so the first image does not wait for it. The desktop and the local web never register a source and never load it.
  if (next !== null) void import("./hostedBlobCache.ts").catch(() => undefined);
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

// Return null on disconnect, unsafe MIME, payloads over 64 MiB, session changes or cache load failure.
export async function fetchHostedAssetBlobUrl(relativeUrl: string): Promise<string | null> {
  const generation = clearGeneration;
  let cache: typeof import("./hostedBlobCache.ts");
  try {
    cache = await import("./hostedBlobCache.ts");
  } catch {
    return null;
  }
  // A clear (host change, sign-out) while the module loaded: this path belongs to the old session.
  if (generation !== clearGeneration) return null;
  const result = await cache.loadHostedAssetBlob(relativeUrl);
  return result.status === "ok" ? result.url : null;
}
