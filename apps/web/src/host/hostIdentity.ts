import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// No local marker can establish who owns a previously visited server on a cold load.
// Only the current account response for this HTTP origin and credential may do so.
const generationKey = "goat2.session-generation.v1";
const digest = (parts: readonly unknown[]) => bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(parts))));
let verified: { endpoint: string; account: string } | null = null;
let blocked = false;
/** This renderer already started a generation for "no owner", so repeated signed-out answers do not rotate again. */
let signedOutFenced = false;
const listeners = new Set<() => void>();

function notify() {
  for (const listener of [...listeners]) listener();
}

export function confirmHostAccount(config: { baseUrl: string; token: string }, accountId: string | null) {
  const next = accountId && config.token ? { endpoint: digest([config.baseUrl, config.token]), account: digest([accountId]) } : null;
  // A different owner (another account, or none) starts a new generation, and so does the first signed-out answer a
  // fresh renderer gets: the person may have signed out while it was closed. The same account answering on a new
  // credential (the host issues one per server start) keeps it, so the owner's UI state outlives a host restart.
  const changed = next === null ? verified !== null || !signedOutFenced : verified !== null && verified.account !== next.account;
  if (!changed && verified?.endpoint === next?.endpoint && verified?.account === next?.account) return;
  verified = next;
  signedOutFenced = next === null;
  if (changed) rotate();
  notify();
}

export function hostStorageScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || blocked || !url || !credential) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    if (verified.endpoint !== digest([parsed.origin, credential])) return null;
    const generation = localStorage.getItem(generationKey) ?? "";
    return digest(["goat2-shell-v2", location.origin, generation, verified.account, desktop, url, credential]);
  } catch { return null; }
}

/**
 * The owner scope of UI state (rail, pins, layout: main.tsx's UiStore). It needs the same verified owner as
 * hostStorageScope but leaves out the credential, which the host makes anew on every server start. A desktop window
 * only ever talks to its own app's host, which its app origin already names, so the host URL (its port) is left out
 * too; a ?host= page keeps one scope per host origin. Sign-out and account changes still rotate the generation.
 */
export function hostUiScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || !hostStorageScope(desktop, url, credential) || !url) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    const generation = localStorage.getItem(generationKey) ?? "";
    return digest(["goat2-ui-v3", location.origin, generation, verified.account, desktop, desktop ? null : parsed.origin]);
  } catch { return null; }
}

/** The UI scope of each verified local client (set by HostProvider, read by ui-state/sessionUiStore.ts). */
export const hostUiScopes = new WeakMap<object, string>();

export function onAccountBoundary(listener: () => void) {
  listeners.add(listener);
  const changed = (event: StorageEvent) => {
    if (event.key === generationKey) { verified = null; listener(); }
  };
  window.addEventListener("storage", changed);
  return () => { listeners.delete(listener); window.removeEventListener("storage", changed); };
}

function rotate() {
  try { localStorage.setItem(generationKey, crypto.randomUUID()); } catch { blocked = true; }
}

export function invalidateAccount() {
  verified = null;
  signedOutFenced = true;
  rotate();
  notify();
}


export function syncHostAccount(
  previous: CloudAccountStoreSnapshot,
  next: CloudAccountStoreSnapshot,
  resolve: () => { baseUrl: string; token: string } | null,
) {
  if (previous.fakeMode || next.fakeMode || previous.data === next.data) return;
  const config = resolve();
  if (next.data && config) confirmHostAccount(config, next.data.authenticated ? next.data.account?.accountId ?? null : null);
  else if (previous.data) invalidateAccount();
}
