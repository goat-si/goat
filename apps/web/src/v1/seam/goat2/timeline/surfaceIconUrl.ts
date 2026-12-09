// Seam hook minting private capability URLs (`/api/assets/{token}/surface-icon.png`) for cached
// surface tool icons (site favicons & desktop app icons) without modifying lifted v1 contracts.
import { useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { mintSurfaceIconUrl } from "./assetUrl.ts";

const SURFACE_ICON_HASH_RE = /^[0-9a-f]{64}$/u;
const MAX_CACHED = 256;
const MIN_LIFE_MS = 60_000;

type Entry =
  | { readonly kind: "ok"; readonly url: string; readonly expiresAt: number }
  | { readonly kind: "failed" };

const cache = new Map<string, Entry>();
const inFlight = new Map<string, Promise<void>>();
const listeners = new Set<() => void>();
let lastClient: HostClient | null = null;
let epoch = 0;

const noSubscribe = () => () => {};

function notify(): void {
  for (const listener of listeners) listener();
}

function resetIfClientChanged(client: HostClient | null, open: boolean): void {
  if (client !== lastClient || (!open && cache.size > 0)) {
    lastClient = client;
    epoch += 1;
    inFlight.clear();
    if (cache.size > 0) {
      cache.clear();
      notify();
    }
  }
}

function getCachedUrl(hash: string): string | null {
  const hit = cache.get(hash);
  if (!hit || hit.kind !== "ok") return null;
  return hit.expiresAt - Date.now() > MIN_LIFE_MS ? hit.url : null;
}

function ensureMinted(client: HostClient, hash: string): void {
  const existing = cache.get(hash);
  if (existing?.kind === "failed") return;
  if (existing?.kind === "ok" && existing.expiresAt - Date.now() > MIN_LIFE_MS) return;
  if (inFlight.has(hash)) return;

  const expectedEpoch = epoch;
  const task = mintSurfaceIconUrl(client, hash)
    .then((minted) => {
      if (expectedEpoch !== epoch) return;
      cache.delete(hash);
      if (minted) {
        const expiresAt =
          minted.expiresAt - Date.now() > MIN_LIFE_MS
            ? minted.expiresAt
            : Date.now() + MIN_LIFE_MS * 2;
        cache.set(hash, { kind: "ok", url: minted.url, expiresAt });
      } else {
        cache.set(hash, { kind: "failed" });
      }
      if (cache.size > MAX_CACHED) {
        const oldest = cache.keys().next().value;
        if (oldest !== undefined) cache.delete(oldest);
      }
      notify();
    })
    .catch(() => {
      if (expectedEpoch !== epoch) return;
      cache.set(hash, { kind: "failed" });
      notify();
    })
    .finally(() => {
      if (inFlight.get(hash) === task) inFlight.delete(hash);
    });
  inFlight.set(hash, task);
}

export function markSurfaceIconFailed(hash: string): void {
  cache.set(hash, { kind: "failed" });
  notify();
}

export function useSurfaceIconUrl(iconHash: string | undefined): string | null {
  const client = useOptionalHostClient();
  const validHash = iconHash && SURFACE_ICON_HASH_RE.test(iconHash) ? iconHash : null;
  const open = useSyncExternalStore(
    client?.subscribe ?? noSubscribe,
    () => client?.getSnapshot().connection === "open",
  );

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    resetIfClientChanged(client, open);
    if (validHash !== null && client !== null && open) {
      ensureMinted(client, validHash);
    }
    return () => {
      listeners.delete(listener);
    };
  };

  return useSyncExternalStore(subscribe, () =>
    validHash !== null && open ? getCachedUrl(validHash) : null,
  );
}
