import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// No local marker can establish who owns a previously visited server on a cold load.
// Only the current account response for this HTTP origin and credential may do so.
const generationKey = "goat2.session-generation.v1";
const digest = (parts: readonly unknown[]) => bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(parts))));
/** `host` names the host's UI fence (uiHostKey); equality is decided by endpoint and account only. */
let verified: { endpoint: string; account: string; host: string } | null = null;
/**
 * The owner of what a person keeps who uses the desktop app without signing in: no account's digest can equal it. The
 * host said itself that nobody is signed in, and the person chose to go on like that (syncHostAccount).
 */
const LOCAL_USE = "local-use";
/** The endpoint whose own answer was that nobody is signed in. */
let signedOutEndpoint: string | null = null;
/** The host refused the verified owner's token, which may only be out of date (hostRefusal.ts): nobody is confirmed. */
let suspected = false;
let blocked = false;
/** This window has heard something about its account since it loaded (hostAccountAnswered). */
let answered = false;
/** Hosts this renderer already fenced after a signed-out account answer, so repeated answers do not write again. */
const fencedHosts = new Set<string>();
const listeners = new Set<() => void>();

function notify() {
  for (const listener of [...listeners]) listener();
}

export function confirmHostAccount(config: { baseUrl: string; token: string }, accountId: string | null, localUse = false) {
  const next = (accountId || localUse) && config.token
    ? { endpoint: digest([config.baseUrl, config.token]), account: accountId ? digest([accountId]) : LOCAL_USE, host: hostKeyOf(config.baseUrl) }
    : null;
  const wasSuspected = suspected;
  suspected = false;
  if (verified?.endpoint === next?.endpoint && verified?.account === next?.account) {
    if (wasSuspected) notify();
    answered = true;
    return;
  }
  // Only a different owner (another account, or none) starts a new generation. The same account answering on a new
  // credential (the host issues one per server start) keeps it, so the owner's UI state outlives a host restart.
  // Local use ends no account, so nothing of one has to be fenced off when it gives way.
  const changed = verified !== null && verified.account !== LOCAL_USE && verified.account !== next?.account;
  verified = next;
  if (changed) rotate();
  notify();
  answered = true;
}

/**
 * True once the host confirmed an account, said that nobody is signed in or refused this device, or a sign-in was started
 * in this window. While listeners hear the first confirmed account it is still false: what was typed before is theirs.
 */
export function hostAccountAnswered(): boolean {
  return answered;
}

const endpointDigest = (url: string, credential: string) => digest([new URL(url).origin.replace(/^ws/, "http"), credential]);

/**
 * The verified owner's token was refused and may be out of date. The owner has no scope until the next answer: the same
 * account keeps its generation and gets its scope back, anything else ends it as usual (confirmHostAccount).
 */
export function suspectHostAccount(url: string, credential: string): void {
  const endpoint = endpointDigest(url, credential);
  // Whatever this process said before, it has to say again.
  if (signedOutEndpoint === endpoint) signedOutEndpoint = null;
  if (suspected || verified?.endpoint !== endpoint) return;
  suspected = true;
  notify();
}

/** True while the refusal that took the owner's scope may only be about an old token. */
export function hostAccountSuspected(): boolean {
  return suspected;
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
 * The host's own "no account is signed in" answer, read with a credential, to a renderer with no verified owner (say,
 * the first one after an app restart: the person may have signed out while it was closed) fences that host's storage
 * and UI scopes, so signing in again starts fresh, as a sign-out seen by a running renderer does. A refused or missing
 * credential (401/403, a reloaded ?host= page whose token was scrubbed) says nothing about the account and fences
 * nothing. Only that host's scopes move: the origin-wide generation, which other tabs' owners on other hosts depend on,
 * is left alone. A marker that cannot be written refuses storage instead.
 */
function fenceSignedOutHost(config: { baseUrl: string; token: string }) {
  if ((verified !== null && verified.account !== LOCAL_USE) || !config.token) return;
  const host = hostKeyOf(config.baseUrl);
  if (fencedHosts.has(host)) return;
  fencedHosts.add(host);
  try { localStorage.setItem(uiFenceKey(host), crypto.randomUUID()); } catch { blocked = true; }
}

export function hostStorageScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || suspected || blocked || !url || !credential) return null;
  if (verified.account === LOCAL_USE && !desktop) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    if (verified.endpoint !== digest([parsed.origin, credential])) return null;
    if (verified.account === LOCAL_USE) return digest(["goat2-local-use-v1", location.origin, url, credential]);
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
 * signed-out account answer to a renderer with no owner yet moves that host's fence (fenceSignedOutHost).
 */
export function hostUiScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  if (!verified || !hostStorageScope(desktop, url, credential) || !url) return null;
  if (verified.account === LOCAL_USE) return localUseScope();
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "wss:") parsed.protocol = "https:";
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    const generation = localStorage.getItem(generationKey) ?? "";
    const fence = hostFence(uiHostKey(desktop, parsed.origin));
    return digest(["goat2-ui-v3", location.origin, generation, fence, verified.account, desktop, desktop ? null : parsed.origin]);
  } catch { return null; }
}

/**
 * The one place of this app's signed-out use, for whoever opens the app on this computer account without signing in. A
 * sign-in or sign-out moves neither it nor what is in it: the generation and the fence are about accounts.
 */
export function localUseScope(): string {
  return digest(["goat2-local-use-v1", location.origin]);
}

/** The UI scope of each verified local client (set by HostProvider, read by ui-state/sessionUiStore.ts). */
export const hostUiScopes = new WeakMap<object, string>();

/**
 * The owner a desktop client's drafts and waiting messages belong to: its hostUiScope, which the same verified account
 * keeps when its host restarts with a new token or port. Only HostProvider sets it, for a client whose account the host
 * confirmed. Cards, the sealed queue and the prompt history stay under the credential's own storageScope.
 */
export const hostOwnerScopes = new WeakMap<object, string>();

/** The scope of a client's drafts. A ?host= page, the hosted browser and an unverified client keep their storageScope. */
export function hostDraftScope(client: { readonly storageScope?: string | null } | null): string | null {
  return client === null ? null : hostOwnerScopes.get(client) ?? client.storageScope ?? null;
}

export function onAccountBoundary(listener: () => void) {
  listeners.add(listener);
  const changed = (event: StorageEvent) => {
    // Another window's new generation, or a fence on this window's own host, ends this window's verified owner. Both are
    // about an account, so local use goes on until this window's own host answers.
    if (verified?.account === LOCAL_USE) return;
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
  suspected = false;
  rotate();
  notify();
}


export function syncHostAccount(
  previous: CloudAccountStoreSnapshot,
  next: CloudAccountStoreSnapshot,
  resolve: () => { baseUrl: string; token: string } | null,
) {
  if (previous.fakeMode || next.fakeMode) return;
  if (next.pendingLogin) answered = true;
  const answeredNow = previous.data !== next.data;
  if (!answeredNow && (next.skippedLocal !== true || previous.skippedLocal === true)) return;
  const config = resolve();
  if (next.data && config) {
    const signedOut = !next.data.authenticated;
    const endpoint = digest([config.baseUrl, config.token]);
    if (answeredNow) signedOutEndpoint = signedOut ? endpoint : null;
    // The choice alone says nothing: this very host process has to have said that nobody is signed in.
    else if (!signedOut || signedOutEndpoint !== endpoint) return;
    if (signedOut && answeredNow) fenceSignedOutHost(config);
    // A sign-in that is only started takes the choice back. What is open stays until the host names an account, also
    // when the host restarts meanwhile and says once more that nobody is signed in.
    const localUse = signedOut && window.goat2Host !== undefined && (next.skippedLocal === true || verified?.account === LOCAL_USE);
    confirmHostAccount(config, signedOut ? null : next.data.account?.accountId ?? null, localUse);
  } else if (previous.data && answeredNow) invalidateAccount();
}
