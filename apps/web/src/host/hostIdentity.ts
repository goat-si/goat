import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// No local marker can establish who owns a previously visited server on a cold load.
// Only the current account response for this HTTP origin and credential may do so.
const generationKey = "goat2.session-generation.v1";
const digest = (parts: readonly unknown[]) => bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(parts))));
/** `host` names the host's UI fence (uiHostKey); equality is decided by endpoint and account only. */
let verified: { endpoint: string; account: string; host: string } | null = null;
let blocked = false;
/** Hosts this renderer already fenced after a signed-out answer, so repeated answers do not write again. */
const fencedHosts = new Set<string>();
const listeners = new Set<() => void>();

function notify() {
  for (const listener of [...listeners]) listener();
}

export function confirmHostAccount(config: { baseUrl: string; token: string }, accountId: string | null) {
  const next = accountId && config.token
    ? { endpoint: digest([config.baseUrl, config.token]), account: digest([accountId]), host: hostKeyOf(config.baseUrl) }
    : null;
  if (next === null && verified === null) fenceHostUi(config.baseUrl);
  if (verified?.endpoint === next?.endpoint && verified?.account === next?.account) return;
  // Only a different owner (another account, or none) starts a new generation. The same account answering on a new
  // credential (the host issues one per server start) keeps it, so the owner's UI state outlives a host restart.
  const changed = verified !== null && verified.account !== next?.account;
  verified = next;
  if (changed) rotate();
  notify();
}

/** Desktop windows share their app's one host (its port can change between starts); a ?host= page names its host. */
function uiHostKey(desktop: boolean, httpOrigin: string): string {
  return desktop ? "desktop" : httpOrigin;
}

function hostKeyOf(baseUrl: string): string {
  let origin = baseUrl;
  try { origin = new URL(baseUrl).origin; } catch { /* keep the base URL as given */ }
  return uiHostKey(typeof window !== "undefined" && window.goat2Host !== undefined, origin);
}

const uiFenceKey = (host: string) => `goat2.ui-fence.v1.${digest([host])}`;
const hostFence = (host: string) => localStorage.getItem(uiFenceKey(host)) ?? "";

/**
 * A signed-out answer to a renderer with no verified owner (say, the first one after an app restart: the person may
 * have signed out while it was closed) fences that host's storage and UI scopes, so signing in again starts fresh, as
 * a sign-out seen by a running renderer does. Only that host's scopes move: the origin-wide generation, which other
 * tabs' owners on other hosts depend on, is left alone. A marker that cannot be written refuses storage instead.
 */
function fenceHostUi(baseUrl: string) {
  const host = hostKeyOf(baseUrl);
  if (fencedHosts.has(host)) return;
  fencedHosts.add(host);
  try { localStorage.setItem(uiFenceKey(host), crypto.randomUUID()); } catch { blocked = true; }
}

export function hostStorageScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || blocked || !url || !credential) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    if (verified.endpoint !== digest([parsed.origin, credential])) return null;
    const generation = localStorage.getItem(generationKey) ?? "";
    // A host that was never fenced keeps the scope it had before fences existed.
    const fence = hostFence(uiHostKey(desktop, parsed.origin));
    return digest(["goat2-shell-v2", location.origin, generation, verified.account, desktop, url, credential, ...(fence ? [fence] : [])]);
  } catch { return null; }
}

/**
 * The owner scope of UI state (rail, pins, layout: main.tsx's UiStore). It needs the same verified owner as
 * hostStorageScope but leaves out the credential, which the host makes anew on every server start. A desktop window
 * only ever talks to its own app's host, which its app origin already names, so the host URL (its port) is left out
 * too; a ?host= page keeps one scope per host origin. Sign-out and account changes still rotate the generation, and a
 * signed-out answer to a renderer with no owner yet moves that host's fence (fenceHostUi).
 */
export function hostUiScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || !hostStorageScope(desktop, url, credential) || !url) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    const generation = localStorage.getItem(generationKey) ?? "";
    const fence = hostFence(uiHostKey(desktop, parsed.origin));
    return digest(["goat2-ui-v3", location.origin, generation, fence, verified.account, desktop, desktop ? null : parsed.origin]);
  } catch { return null; }
}

/** The UI scope of each verified local client (set by HostProvider, read by ui-state/sessionUiStore.ts). */
export const hostUiScopes = new WeakMap<object, string>();

export function onAccountBoundary(listener: () => void) {
  listeners.add(listener);
  const changed = (event: StorageEvent) => {
    // Another window's new generation, or a fence on this window's own host, ends this window's verified owner.
    if (event.key === generationKey || (verified !== null && event.key === uiFenceKey(verified.host))) { verified = null; listener(); }
  };
  window.addEventListener("storage", changed);
  return () => { listeners.delete(listener); window.removeEventListener("storage", changed); };
}

function rotate() {
  try { localStorage.setItem(generationKey, crypto.randomUUID()); } catch { blocked = true; }
}

export function invalidateAccount() {
  verified = null;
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
