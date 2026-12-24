// Media Studio: a library item's capability URL as something an <img>/<video> can load. On the desktop and local web
// it is the host's own HTTP origin; on the hosted web it is a same-origin blob fetched over the Pen session.
import { useEffect, useState, useSyncExternalStore } from "react";
import type { MediaLibraryItem } from "@goat2/client";
import {
  fetchHostedAssetBlobUrl,
  isHostedWeb,
  onClearHostedAssetBlobs,
  onHostedHttpReady,
} from "../hosted/hostedHttp.ts";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { resolveMediaFileUrl } from "./api.ts";
import {
  exceedsHostedMediaLimit,
  getMediaFileState,
  holdMediaFile,
  mediaFileKey,
  mediaVariantUrl,
  requestMediaFile,
  retryFailedMediaFile,
  retryMediaFile,
  subscribeMediaFile,
  type MediaFileState,
  type MediaVariant,
} from "./useMediaFileSrcCache.ts";
import { observeNearViewport } from "./useMediaFileSrcViewport.ts";

export type { MediaFileState, MediaVariant } from "./useMediaFileSrcCache.ts";
// The Media Studio feature folder imports only this module (scripts/lib/ratchet-features.ts), so it re-exports these.
export { downloadMediaItemFile, exceedsHostedMediaLimit } from "./useMediaFileSrcCache.ts";
export { formatMediaLengthLabel, formatMediaResolutionText, formatMediaSecondsLabel } from "./mediaLabels.ts";

/** Whether this window runs the hosted web, where large files cannot cross the Pen session. */
export function isHostedMediaWeb(): boolean {
  return isHostedWeb();
}

export function useMediaFileSrc(relative: string | null | undefined): string | null {
  const hosted = isHostedWeb();
  const direct = hosted ? null : resolveMediaFileUrl(relative);
  const [blob, setBlob] = useState<{ readonly key: string; readonly url: string | null } | null>(null);
  // ratchet-allow react-effect-hooks -- the hosted web loads the file over the Pen session into a blob URL and reloads on reconnect.
  useEffect(() => {
    if (!hosted || !relative) return;
    let alive = true;
    const load = () => {
      void fetchHostedAssetBlobUrl(relative).then((url) => {
        if (alive) setBlob({ key: relative, url });
      });
    };
    load();
    const unsubClear = onClearHostedAssetBlobs(() => {
      if (alive) setBlob(null);
    });
    const unsubReady = onHostedHttpReady(() => {
      if (alive) load();
    });
    return () => {
      alive = false;
      unsubClear();
      unsubReady();
    };
  }, [hosted, relative]);
  if (!hosted) return direct;
  return blob && blob.key === relative ? blob.url : null;
}

type MediaFileItem = Pick<MediaLibraryItem, "id" | "sha256" | "url" | "thumbUrl" | "sizeBytes">;

export interface MediaItemFile {
  readonly state: MediaFileState;
  /**
   * Ref for the element that shows the file. On the hosted web it pins the cached blob while mounted and asks for the
   * file: at once ("mounted") or only while the element is near the viewport ("near"). Key the element by the file
   * (item id) so a different file remounts it.
   */
  readonly attach: (node: Element | null) => (() => void) | undefined;
  /**
   * The <img> or <video> showing state.src fired an error (a revoked or unreadable blob, a dead link): from now on
   * that src reads as failed with Retry, never a dead view.
   */
  readonly onElementError: (src: string) => void;
  /** Load again after a failure. */
  readonly retry: () => void;
}

const NO_SUBSCRIBE = () => () => undefined;

/**
 * One library file for display: the desktop and local web read the host's URL directly; the hosted web reads the
 * Media Studio file cache (useMediaFileSrcCache.ts), keyed by item id, variant and content hash.
 */
export function useMediaItemFile(
  item: MediaFileItem | null | undefined,
  variant: MediaVariant,
  options: { readonly when: "mounted" | "near"; readonly priority?: "normal" | "high" | undefined },
): MediaItemFile {
  const hosted = isHostedWeb();
  const relative = item ? mediaVariantUrl(item, variant) : null;
  const tooLarge = hosted && item !== null && item !== undefined && variant === "full" && exceedsHostedMediaLimit(item);
  const key = item ? mediaFileKey(item, variant) : "";
  const watch = hosted && key !== "" && !tooLarge;
  const cached = useSyncExternalStore(
    watch ? (listener: () => void) => subscribeMediaFile(key, listener) : NO_SUBSCRIBE,
    () => (watch ? getMediaFileState(key) : null),
    () => null,
  );
  const latestUrl = useLatestRef(relative);
  // A new capability URL for a file that failed with the old one: try again once (state adjusted during render, the
  // load itself runs after this render, never inside it).
  const [seenUrl, setSeenUrl] = useState(relative);
  if (seenUrl !== relative) {
    setSeenUrl(relative);
    if (watch && cached?.kind === "failed") queueMicrotask(() => retryFailedMediaFile(key));
  }
  const when = options.when;
  const priority = options.priority ?? "normal";
  const [brokenSrc, setBrokenSrc] = useState<string | null>(null);

  const attach = useStableCallback((node: Element | null): (() => void) | undefined => {
    if (!node || !watch) return undefined;
    const release = holdMediaFile(key);
    let withdraw: (() => void) | null = null;
    const want = () => {
      if (withdraw === null) withdraw = requestMediaFile(key, () => latestUrl.current, priority);
    };
    const unwant = () => {
      withdraw?.();
      withdraw = null;
    };
    const stopObserving = when === "near" ? observeNearViewport(node, (near) => (near ? want() : unwant())) : (want(), null);
    return () => {
      stopObserving?.();
      unwant();
      release();
    };
  });
  const onElementError = useStableCallback((src: string) => setBrokenSrc(src));
  const retry = useStableCallback(() => {
    setBrokenSrc(null);
    if (watch) retryMediaFile(key);
  });

  let state: MediaFileState;
  if (!item) state = { kind: "failed", reason: "missing" };
  else if (tooLarge) state = { kind: "tooLarge", sizeBytes: item.sizeBytes };
  else if (!hosted) {
    const direct = resolveMediaFileUrl(relative);
    state = direct ? { kind: "ready", src: direct } : { kind: "failed", reason: "missing" };
  } else state = cached ?? { kind: "idle" };
  if (state.kind === "ready" && state.src === brokenSrc) state = { kind: "failed", reason: "broken" };
  return { state, attach, onElementError, retry };
}
