// Seam (P3-R): replaces v1 apps/web/src/assets/longLivedAssetUrls.ts @916b5ccc1b2 (an asset URL for a document that
// cannot report a failed load, re-minted before it expires). GOAT 2 mints through the host's create_asset_url for the
// timeline's thread (seam goat2/timeline/assetUrl.ts); only thread attachments (html-render pages) are served, other
// resources answer Failure. As in v1: a URL with more than 5 minutes left is reused (rows scrolled back into view mint
// nothing), it stays Loading until the host connection is open, and a null environment keeps the adopted URL.
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import type { AssetUrlState } from "./assetUrls.ts";
import { mintThreadAssetUrl, type MintedAssetUrl } from "../goat2/timeline/assetUrl.ts";
import { useTimelineThreadId } from "../goat2/timeline/threadContext.ts";

const LOADING: AssetUrlState = { _tag: "Loading" };
const FAILURE: AssetUrlState = { _tag: "Failure" };
/** v1 longLivedAssetUrls minLifeMs. */
const MIN_LIFE_MS = 5 * 60_000;
const MAX_CACHED = 200;
const cache = new Map<string, MintedAssetUrl>();
const noSubscribe = () => () => {};

export function useLongLivedAssetUrl(environmentId: EnvironmentId | null, resource: AssetResource): AssetUrlState {
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  const attachmentId = resource._tag === "attachment" ? resource.attachmentId : null;
  const open = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => client?.getSnapshot().connection === "open");
  const [state, setState] = useState<AssetUrlState>(LOADING);
  // Host URLs end with the host process (tokens live in its memory): a lost connection may be a restart.
  if (!open && cache.size > 0) cache.clear();
  useEffect(() => {
    if (environmentId === null) return;
    if (client === null || threadId === null || attachmentId === null) {
      setState(FAILURE);
      return;
    }
    const key = JSON.stringify([threadId, attachmentId]);
    const cached = cache.get(key);
    if (cached !== undefined && cached.expiresAt - Date.now() > MIN_LIFE_MS) {
      setState({ _tag: "Success", url: cached.url, expiresAt: cached.expiresAt });
      return;
    }
    if (!open) {
      setState(LOADING);
      return;
    }
    let cancelled = false;
    setState(LOADING);
    void mintThreadAssetUrl(client, threadId, attachmentId).then(
      (minted) => {
        if (minted !== null) {
          cache.delete(key);
          cache.set(key, minted);
          if (cache.size > MAX_CACHED) cache.delete(cache.keys().next().value!);
        }
        if (!cancelled) setState(minted === null ? FAILURE : { _tag: "Success", url: minted.url, expiresAt: minted.expiresAt });
      },
      () => { if (!cancelled) setState(FAILURE); },
    );
    return () => { cancelled = true; };
  }, [environmentId, client, threadId, attachmentId, open]);
  return state;
}
