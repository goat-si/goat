// Seam (lane F / Wave 2C): replaces v1 apps/web/src/assets/assetUrls.ts @916b5cc.
// Mints short-lived asset URLs through GOAT 2's host RPCs (`create_asset_url` for thread attachments,
// `workspace_asset_url` for workspace/media files), with an in-memory TTL cache cleared on disconnect
// and subscriber notifications so Retry updates rendered media immediately without disconnect races.
// P3-F: a Files tab's viewer mints its images, PDFs and large-file pages here, with the tab's folder.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { useEffect, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { clearHostedAssetBlobs, onClearHostedAssetBlobs } from "../hosted/hostedHttp.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { filesThreadFolder } from "../files/hostFiles.ts";
import {
  isWaitingForDesktopHostHttpBase,
  mintAssetResourceUrl,
  type MintedAssetUrl,
} from "../timeline/assetUrl.ts";
import { useTimelineThreadId, useTimelineWorkspaceRoot } from "../timeline/threadContext.ts";

export type AssetUrlState = (
  | { readonly _tag: "Loading" }
  | { readonly _tag: "Failure"; readonly reason?: "missing-file-access"; readonly fileFailure?: string }
  | {
      readonly _tag: "Success";
      readonly url: string;
      readonly expiresAt: number;
      readonly sourcePath?: string;
      readonly imageDimensions?: { readonly width: number; readonly height: number };
      readonly fileRevision?: string;
    }
) & { readonly waiting?: boolean };

const LOADING: AssetUrlState = { _tag: "Loading" };
const UNAVAILABLE: AssetUrlState = { _tag: "Failure" };
const MIN_LIFE_MS = 60_000;
// A URL the host has just minted is valid by the host's clock. When the host clock runs behind this one (or the demo
// host's fixed clock), its expiresAt already looks past here: useAssetUrls would never show it and would mint again on
// every cache write (each write bumps the version its effect depends on), a loop that froze the page. Such a URL gets
// this much life on this clock, so it shows and is minted again at most once a minute.
const SKEW_GRACE_MS = 60_000;
const MAX_CACHED = 256;

type CacheEntry =
  | { readonly kind: "ok"; readonly value: MintedAssetUrl }
  | { readonly kind: "failed"; readonly fileFailure?: string };

const assetUrlCache = new Map<string, CacheEntry>();
const inFlightMints = new Map<string, Promise<MintedAssetUrl | null>>();
// Keys a mounted consumer shows, counted per consumer. Eviction skips them: evicting a shown key makes its consumer mint
// it again, which evicts the next shown key, an endless mint cycle once more than MAX_CACHED keys are on screen. The
// cache can then exceed MAX_CACHED by at most the number of keys on screen.
const heldKeys = new Map<string, number>();
const cacheListeners = new Set<() => void>();
let cacheVersion = 0;
let cacheEpoch = 0;
let lastObservedClient: unknown = null;
// Hooks snapshot the epoch through this call: React Compiler treats a module `let` read in a compiled closure as one
// value, so `const epoch = cacheEpoch` followed by `epoch !== cacheEpoch` would compile to an always-false check.
function currentCacheEpoch(): number {
  return cacheEpoch;
}
const noSubscribe = () => () => {};

function emitCacheChange(): void {
  cacheVersion += 1;
  for (const listener of cacheListeners) listener();
}

function subscribeCache(listener: () => void): () => void {
  cacheListeners.add(listener);
  return () => {
    cacheListeners.delete(listener);
  };
}

function getCacheVersion(): number {
  return cacheVersion;
}

function holdKeys(keys: ReadonlyArray<string>): () => void {
  for (const key of keys) heldKeys.set(key, (heldKeys.get(key) ?? 0) + 1);
  return () => {
    for (const key of keys) {
      const count = heldKeys.get(key) ?? 0;
      if (count <= 1) heldKeys.delete(key);
      else heldKeys.set(key, count - 1);
    }
  };
}

function evictOldestUnheld(justWritten: string): void {
  for (const candidate of assetUrlCache.keys()) {
    if (assetUrlCache.size <= MAX_CACHED) return;
    if (candidate === justWritten || heldKeys.has(candidate)) continue;
    assetUrlCache.delete(candidate);
  }
}

// Only what nothing on screen holds goes, so no consumer has to hear of it. The epoch stays: a read in flight still lands.
registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  for (const key of assetUrlCache.keys()) if (!heldKeys.has(key)) assetUrlCache.delete(key);
});

function clearAssetUrlCacheEntries(): void {
  cacheEpoch += 1;
  inFlightMints.clear();
  const hadEntries = assetUrlCache.size > 0;
  assetUrlCache.clear();
  if (hadEntries) {
    emitCacheChange();
  }
}

onClearHostedAssetBlobs(() => {
  clearAssetUrlCacheEntries();
});

/** Clears cached asset URLs and advances the cache epoch so stale in-flight mints cannot repopulate it. */
export function clearAssetUrlCache(): void {
  clearAssetUrlCacheEntries();
  clearHostedAssetBlobs();
}

/** Test/diagnostic helper returning the number of cached entries currently stored. */
export function getAssetUrlCacheSize(): number {
  return assetUrlCache.size;
}

const connectionSubscribers = new WeakMap<HostClient, (listener: () => void) => () => void>();

/** Subscribes to a client's connection for a reader of cached URLs. A connection that closes, or another client, retires
 * every cached URL: the host that minted them may be gone. */
function connectionSubscriberFor(client: HostClient): (listener: () => void) => () => void {
  const existing = connectionSubscribers.get(client);
  if (existing) return existing;
  const isOpen = () => client.getSnapshot().connection === "open";
  const subscribe = (listener: () => void) => {
    let open = isOpen();
    if (!open || (lastObservedClient !== null && lastObservedClient !== client)) clearAssetUrlCache();
    lastObservedClient = client;
    return client.subscribe(() => {
      const next = isOpen();
      if (open && !next) clearAssetUrlCache();
      open = next;
      listener();
    });
  };
  connectionSubscribers.set(client, subscribe);
  return subscribe;
}

function resourceCacheKey(
  environmentId: EnvironmentId,
  resource: AssetResource,
  threadId: string | null,
  cwd: string | null,
  revision?: string | null,
): string {
  // Native app icons are machine-global, and a project logo belongs to its workspace, not to the open thread.
  if (resource._tag === "native-app-icon" || resource._tag === "project-favicon") {
    return JSON.stringify([environmentId, "", "", revision ?? "", resource]);
  }
  return JSON.stringify([environmentId, threadId ?? "", cwd ?? "", revision ?? "", resource]);
}

function isSupportedResource(resource: AssetResource): boolean {
  return (
    resource._tag === "attachment" ||
    resource._tag === "workspace-file" ||
    resource._tag === "media-file" ||
    resource._tag === "draft-workspace-file" ||
    resource._tag === "tool-output-image" ||
    resource._tag === "native-app-icon" ||
    resource._tag === "project-favicon"
  );
}

function resolveResourceThreadId(resource: AssetResource, fallbackThreadId: string | null, environmentId: EnvironmentId): string | null {
  // Keep the timeline as the independent owner for media, including cache hits and refreshes.
  if (resource._tag === "media-file" && fallbackThreadId) {
    return environmentId === GOAT2_ENVIRONMENT_ID || threadKeyParts(fallbackThreadId)
      ? fallbackThreadId
      : threadKey(fallbackThreadId, { nodeId: environmentId });
  }
  if ("threadId" in resource && typeof resource.threadId === "string" && resource.threadId.length > 0) {
    if (threadKeyParts(resource.threadId)) return resource.threadId;
    if (environmentId !== GOAT2_ENVIRONMENT_ID) return threadKey(resource.threadId, { nodeId: environmentId });
    if (fallbackThreadId && threadKeyParts(fallbackThreadId)?.threadId === resource.threadId) return fallbackThreadId;
    return resource.threadId;
  }
  return fallbackThreadId;
}

function resolveResourceCwd(
  resource: AssetResource,
  explicitCwd: string | null | undefined,
  timelineCwd: string | null,
): string | null {
  if (resource._tag === "draft-workspace-file" && resource.cwd) return resource.cwd;
  if (resource._tag === "project-favicon") return resource.cwd;
  // P3-F: v1's file viewer in a Files tab names files by thread and path with no timeline around it; the mounted tab
  // registers its thread's folder (seam/goat2/files/hostFiles.ts).
  const threadId = "threadId" in resource && typeof resource.threadId === "string" ? resource.threadId : null;
  return explicitCwd ?? timelineCwd ?? (threadId !== null ? filesThreadFolder(threadId) : null);
}

function isFresh(minted: MintedAssetUrl): boolean {
  return minted.expiresAt - Date.now() > MIN_LIFE_MS;
}

// The cached fresh URL per key. `version` is the cache's change counter: it is unused here, and passing it is what makes a
// compiled caller recompute these reads when the cache changes.
function freshCachedUrls(keys: ReadonlyArray<string | null>, version: number): ReadonlyArray<string | null> {
  void version;
  return keys.map((key) => (key ? (readFreshCached(key)?.url ?? null) : null));
}

function readFreshCached(key: string): MintedAssetUrl | null {
  const hit = assetUrlCache.get(key);
  if (!hit || hit.kind !== "ok") return null;
  return isFresh(hit.value) ? hit.value : null;
}

function writeCachedEntry(key: string, entry: CacheEntry, expectedEpoch: number): boolean {
  if (expectedEpoch !== cacheEpoch) {
    return false;
  }
  assetUrlCache.delete(key);
  assetUrlCache.set(key, entry);
  if (assetUrlCache.size > MAX_CACHED) evictOldestUnheld(key);
  emitCacheChange();
  return true;
}

function writeCached(key: string, minted: MintedAssetUrl, expectedEpoch: number): boolean {
  return writeCachedEntry(key, { kind: "ok", value: withLocalMinimumLife(minted) }, expectedEpoch);
}

export function withLocalMinimumLife(minted: MintedAssetUrl, now: number = Date.now()): MintedAssetUrl {
  return minted.expiresAt - now > MIN_LIFE_MS ? minted : { ...minted, expiresAt: now + MIN_LIFE_MS + SKEW_GRACE_MS };
}

function writeFailed(key: string, expectedEpoch: number, fileFailure?: string): boolean {
  return writeCachedEntry(key, { kind: "failed", ...(fileFailure ? { fileFailure } : {}) }, expectedEpoch);
}

// Keep a known file failure tag for the renderer, never host messages or paths.
const FILE_FAILURES = new Set([
  "deleted_on_disk",
  "not_found",
  "permission_denied",
  "workspace_path_outside_root",
  "resolved_path_outside_root",
  "sensitive_path_blocked",
  "path_not_file",
  "too_large",
  "unsupported_media",
]);

async function mintForCache(
  client: Parameters<typeof mintAssetResourceUrl>[0],
  resource: AssetResource,
  context: Parameters<typeof mintAssetResourceUrl>[2],
) {
  let fileFailure: string | undefined;
  const minted = await mintAssetResourceUrl(client, resource, {
    ...context,
    onFileFailure(reason) {
      if (FILE_FAILURES.has(reason)) fileFailure = reason;
    },
  }).catch(() => null);
  return { minted, fileFailure };
}

export function useAssetUrlState(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  revision?: string | null,
  workspaceRootOverride?: string | null,
): AssetUrlState {
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const timelineCwd = useTimelineWorkspaceRoot();
  const open = useSyncExternalStore(
    client ? connectionSubscriberFor(client) : noSubscribe,
    () => client?.getSnapshot().connection === "open",
  );

  const supported = resource !== null && isSupportedResource(resource);
  const threadId = resource && environmentId !== null ? resolveResourceThreadId(resource, timelineThreadId, environmentId) : null;
  const cwd = resource ? resolveResourceCwd(resource, workspaceRootOverride, timelineCwd) : null;
  const key =
    environmentId !== null && resource !== null && supported
      ? resourceCacheKey(environmentId, resource, threadId, cwd, revision)
      : null;

  const entry = useSyncExternalStore(
    subscribeCache,
    () => (key !== null ? (assetUrlCache.get(key) ?? null) : null),
  );

  // Freshness reads the clock: decide it on every render, as before this hook compiled. Deliberately no expiry timer: a
  // stale entry turns the state to loading, which unmounts a live MCP app frame or a playing audio preview.
  const entryFresh = useRenderPhase(() => entry?.kind === "ok" && isFresh(entry.value));
  const needsMint =
    key !== null &&
    client !== null &&
    resource !== null &&
    open &&
    (entry === null || (entry.kind === "ok" && !entryFresh));

  useEffect(() => {
    if (key === null) return;
    const release = holdKeys([key]);
    if (!needsMint || client === null || resource === null) {
      return release;
    }
    const epoch = currentCacheEpoch();
    let pending = inFlightMints.get(key);
    if (!pending) {
      pending = mintForCache(client, resource, { threadId, cwd, revision: revision ?? null })
        .then(({ minted, fileFailure }) => {
          inFlightMints.delete(key);
          if (epoch !== currentCacheEpoch()) {
            return null;
          }
          if (minted !== null) {
            writeCached(key, minted, epoch);
          } else if (!isWaitingForDesktopHostHttpBase()) {
            writeFailed(key, epoch, fileFailure);
          }
          return minted;
        });
      inFlightMints.set(key, pending);
    }
    return release;
    // Deps on purpose: resource is serialized into key and deduplicated via inFlightMints.
  }, [needsMint, key, client, threadId, cwd]);

  if (key === null || client === null) return UNAVAILABLE;
  if (entry?.kind === "ok" && entryFresh) {
    return {
      _tag: "Success",
      url: entry.value.url,
      expiresAt: entry.value.expiresAt,
      ...(entry.value.sourcePath ? { sourcePath: entry.value.sourcePath } : {}),
      ...(entry.value.imageDimensions ? { imageDimensions: entry.value.imageDimensions } : {}),
      ...(entry.value.fileRevision ? { fileRevision: entry.value.fileRevision } : {}),
    };
  }
  if (entry?.kind === "failed") {
    return entry.fileFailure ? { _tag: "Failure", fileFailure: entry.fileFailure } : UNAVAILABLE;
  }
  return LOADING;
}

export function useAssetUrls(
  environmentId: EnvironmentId,
  resources: ReadonlyArray<AssetResource>,
): ReadonlyArray<string | null> {
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const timelineCwd = useTimelineWorkspaceRoot();
  const open = useSyncExternalStore(
    client ? connectionSubscriberFor(client) : noSubscribe,
    () => client?.getSnapshot().connection === "open",
  );
  const version = useSyncExternalStore(subscribeCache, getCacheVersion);

  // React Compiler caches the keys on environmentId, resources, timelineThreadId and timelineCwd.
  const keys = resources.map((resource) =>
    isSupportedResource(resource)
      ? resourceCacheKey(
          environmentId,
          resource,
          resolveResourceThreadId(resource, timelineThreadId, environmentId),
          resolveResourceCwd(resource, null, timelineCwd),
        )
      : null,
  );
  const signature = keys.join("\u0000");

  useEffect(() => {
    const release = holdKeys(keys.filter((key): key is string => key !== null));
    if (resources.length === 0 || !client || !open) return release;

    const missing = resources.flatMap((resource, index) => {
      const key = keys[index];
      if (!key) return [];
      const hit = assetUrlCache.get(key);
      if (hit?.kind === "failed") return [];
      if (hit?.kind === "ok" && isFresh(hit.value)) return [];
      if (inFlightMints.has(key)) return [];
      return [{ key, resource }];
    });
    if (missing.length === 0) return release;

    const epoch = currentCacheEpoch();
    for (const { key, resource } of missing) {
      const promise: Promise<MintedAssetUrl | null> = mintForCache(client, resource, {
        threadId: resolveResourceThreadId(resource, timelineThreadId, environmentId),
        cwd: resolveResourceCwd(resource, null, timelineCwd),
      })
        .then(({ minted, fileFailure }) => {
          if (epoch !== currentCacheEpoch()) {
            return null;
          }
          if (minted !== null) {
            writeCached(key, minted, epoch);
          } else if (!isWaitingForDesktopHostHttpBase()) {
            writeFailed(key, epoch, fileFailure);
          }
          return minted;
        })
        .finally(() => {
          if (inFlightMints.get(key) === promise) {
            inFlightMints.delete(key);
          }
        });
      inFlightMints.set(key, promise);
    }
    return release;
    // Deps on purpose: keyed by the serialized resource signature, the connection and the cache version. The version
    // re-runs this scan when a mounted key's entry went stale (the host's one-hour token) or was evicted by newer assets,
    // so the row mints it again instead of turning blank; inFlightMints keeps sibling completions from minting twice.
  }, [signature, client, open, timelineThreadId, timelineCwd, version]);

  // Recomputed when the keys or the cache version change (the cache and the clock live outside React): React Compiler
  // caches this call on its arguments, the same inputs the hand-kept ref cache compared before.
  return freshCachedUrls(keys, version);
}

/** Mints a fresh URL for a thread attachment or workspace/media file (bypasses cache and notifies subscribers). */
export function useAssetUrlRefresh(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
  workspaceRootOverride?: string | null,
  revision?: string | null,
): () => Promise<string | null> {
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const timelineCwd = useTimelineWorkspaceRoot();
  // Effects re-run on this function's identity (AttachmentFilePreview): React Compiler caches it on the values it reads.
  return async () => {
    if (environmentId === null || resource === null || !isSupportedResource(resource) || client === null) {
      return null;
    }
    if (client.getSnapshot().connection !== "open") {
      return null;
    }
    const threadId = resolveResourceThreadId(resource, timelineThreadId, environmentId);
    const cwd = resolveResourceCwd(resource, workspaceRootOverride, timelineCwd);
    const key = resourceCacheKey(environmentId, resource, threadId, cwd, revision);
    const epoch = currentCacheEpoch();
    const { minted, fileFailure } = await mintForCache(client, resource, {
      threadId, cwd, forceRefresh: true, revision: revision ?? null,
    });
    if (epoch !== currentCacheEpoch() || client.getSnapshot().connection !== "open") {
      return null;
    }
    if (minted !== null) {
      writeCached(key, minted, epoch);
      return minted.url;
    }
    writeFailed(key, epoch, fileFailure);
    return null;
  };
}
