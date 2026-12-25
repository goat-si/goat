// Seam (P3-R): replaces v1 apps/web/src/assets/longLivedAssetUrls.ts @916b5ccc1b2 (an asset URL for a document that
// cannot report a failed load, re-minted before it expires). GOAT 2 mints through the host's create_asset_url for the
// timeline's thread (seam goat2/timeline/assetUrl.ts); only thread attachments (html-render pages) are served, other
// resources answer Failure. As in v1: a URL with more than 5 minutes left is reused (rows scrolled back into view mint
// nothing), it stays Loading until the host connection is open, and a null environment keeps the adopted URL.
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { onClearHostedAssetBlobs } from "../hosted/hostedHttp.ts";
import type { AssetUrlState } from "./assetUrls.ts";
import { mintThreadAssetUrl, type MintedAssetUrl } from "../timeline/assetUrl.ts";
import { useTimelineThreadId } from "../timeline/threadContext.ts";

const LOADING: AssetUrlState = { _tag: "Loading" };
const FAILURE: AssetUrlState = { _tag: "Failure" };
/** v1 longLivedAssetUrls minLifeMs. */
const MIN_LIFE_MS = 5 * 60_000;
const MAX_CACHED = 200;
/** A minted URL and the client's disconnect count when it was minted: any later disconnect may be a host restart. */
type CachedAssetUrl = MintedAssetUrl & { readonly disconnects: number };
const cache = new Map<string, CachedAssetUrl>();
onClearHostedAssetBlobs(() => {
  cache.clear();
});
const clientIds = new WeakMap<object, number>();
let nextClientId = 0;
const noSubscribe = () => () => {};

/** Whether the host connection that minted asset URLs is open: URLs from before a drop may be dead (a restart). */
export function useAssetHostConnectionOpen(): boolean {
  const client = useOptionalHostClient();
  return useSyncExternalStore(client?.subscribe ?? noSubscribe, () => client?.getSnapshot().connection === "open");
}

function clientId(client: object): number {
  let id = clientIds.get(client);
  if (id === undefined) {
    id = ++nextClientId;
    clientIds.set(client, id);
  }
  return id;
}

interface UrlOf {
  readonly environmentId: EnvironmentId | null;
  readonly client: HostClient | null;
  readonly threadId: string | null;
  readonly attachmentId: string | null;
  readonly open: boolean;
  readonly disconnects: number;
}

/** One attachment's URL over one connection, minted when something shows it; last stays until then. */
function urlSource(of: UrlOf, last: AssetUrlState) {
  let state = last;
  return {
    of,
    read: () => state,
    subscribe: (changed: () => void): (() => void) => {
      const { environmentId, client, threadId, attachmentId, open, disconnects } = of;
      const set = (next: AssetUrlState) => {
        if (next === state) return;
        state = next;
        changed();
      };
      if (environmentId === null) return () => {};
      if (client === null || threadId === null || attachmentId === null) {
        set(FAILURE);
        return () => {};
      }
      const key = JSON.stringify([clientId(client), threadId, attachmentId]);
      const cached = cache.get(key);
      if (cached !== undefined && cached.disconnects === disconnects && cached.expiresAt - Date.now() > MIN_LIFE_MS) {
        set({ _tag: "Success", url: cached.url, expiresAt: cached.expiresAt });
        return () => {};
      }
      if (!open) {
        set(LOADING);
        return () => {};
      }
      let cancelled = false;
      set(LOADING);
      void mintThreadAssetUrl(client, threadId, attachmentId).then(
        (minted) => {
          if (minted !== null) {
            cache.delete(key);
            cache.set(key, { ...minted, disconnects });
            if (cache.size > MAX_CACHED) {
              const oldest = cache.keys().next().value;
              if (oldest !== undefined) cache.delete(oldest);
            }
          }
          if (!cancelled) set(minted === null ? FAILURE : { _tag: "Success", url: minted.url, expiresAt: minted.expiresAt });
        },
        () => { if (!cancelled) set(FAILURE); },
      );
      return () => { cancelled = true; };
    },
  };
}

export function useLongLivedAssetUrl(environmentId: EnvironmentId | null, resource: AssetResource): AssetUrlState {
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  const attachmentId = resource._tag === "attachment" ? resource.attachmentId : null;
  const open = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => client?.getSnapshot().connection === "open");
  // Counts drops seen by the client itself, so a restart nobody rendered through still retires older URLs.
  const disconnects = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => client?.getSnapshot().disconnectCount ?? 0);
  // Host URLs end with the host process (tokens live in its memory): a lost connection may be a restart.
  if (!open && cache.size > 0) cache.clear();
  const [kept, setKept] = useState(() => urlSource({ environmentId, client, threadId, attachmentId, open, disconnects }, LOADING));
  let source = kept;
  const of = source.of;
  if (of.environmentId !== environmentId || of.client !== client || of.threadId !== threadId || of.attachmentId !== attachmentId || of.open !== open || of.disconnects !== disconnects) {
    source = urlSource({ environmentId, client, threadId, attachmentId, open, disconnects }, kept.read());
    setKept(source);
  }
  return useSyncExternalStore(source.subscribe, source.read, source.read);
}
