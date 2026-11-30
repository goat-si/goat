// GOAT 2 seam (P3-R): mint a URL for one of a thread's kept files through the host (create_asset_url ->
// assetUrl {relativeUrl, expiresAt}, crates/goat2-host/src/assets). v1: AssetAccess createUrl through the environment
// (state/assets.ts assetEnvironment.createUrl @916b5ccc1b2) and client-runtime resolveAssetUrl (relative URL against the
// environment's HTTP base).
import type { HostClient } from "../../../../host/client.ts";

export interface MintedAssetUrl {
  readonly url: string;
  readonly expiresAt: number;
}

/** The host's HTTP origin from its WebSocket URL (desktop preload or ?host=); null for the in-page fake host. */
export function hostHttpBase(loc: Location = window.location): string | null {
  const ws = window.goat2Host?.wsUrl ?? new URLSearchParams(loc.search).get("host");
  if (!ws) return null;
  try {
    const url = new URL(ws);
    url.protocol = url.protocol === "wss:" ? "https:" : "http:";
    return url.origin;
  } catch {
    return null;
  }
}

/** One fresh URL, or null when the host refuses (gone attachment, not connected). */
export async function mintThreadAssetUrl(client: HostClient, threadId: string, attachmentId: string): Promise<MintedAssetUrl | null> {
  const result = await client.command({ type: "create_asset_url", threadId, attachmentId });
  if (!result.ok) return null;
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  try {
    return { url: new URL(minted.relativeUrl, hostHttpBase() ?? window.location.href).toString(), expiresAt: minted.expiresAt };
  } catch {
    return null;
  }
}
