import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// No local marker can establish who owns a previously visited server on a cold load.
// Only the current account response for this HTTP origin and credential may do so.
const generationKey = "goat2.session-generation.v1";
const digest = (parts: readonly unknown[]) => bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(parts))));
/** `host` names the host's UI fence (uiHostKey); equality is decided by endpoint and account only. */
let verified: { endpoint: string; account: string; host: string } | null = null;
/** This sentinel cannot match an account digest. Local use requires both a signed-out host reply and user consent. */
const LOCAL_USE = "local-use";
/** The endpoint whose own answer was that nobody is signed in. */
let signedOutEndpoint: string | null = null;
/** The host refused the verified owner's token, which may only be out of date (hostRefusal.ts): nobody is confirmed. */
let suspected = false;
let blocked = false;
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

/** A host answer, refusal or sign-in attempt sets this flag. It stays false during the first confirmation
 * so listeners can assign text typed before that reply to the confirmed owner. */
export function hostAccountAnswered(): boolean {
  return answered;
}

const endpointDigest = (url: string, credential: string) => digest([new URL(url).origin.replace(/^ws/, "http"), credential]);

/** A stale token can cause refusal. Suspend scope until the host replies again.
 * The same account regains its scope and generation. An owner change ends both. */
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

/** With no verified owner, fence this host's storage and UI only when it confirms sign-out with a valid token.
 * Missing or refused credentials prove nothing. Keep the origin-wide generation for other tabs' hosts.
 * Block storage if the fence cannot be written. */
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

/** Verify the owner with the current credential, then omit rotating tokens and desktop ports from the UI key
 * so settings survive restarts. Browser hosts retain separate origins. Sign-out and account changes rotate
 * the generation, while a signed-out reply without a verified owner moves only this host's fence. */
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

/** Signed-out desktop use shares one scope per app origin, independent of account generations and fences. */
export function localUseScope(): string {
  return digest(["goat2-local-use-v1", location.origin]);
}

/** The UI scope of each verified local client (set by HostProvider, read by ui-state/sessionUiStore.ts). */
export const hostUiScopes = new WeakMap<object, string>();

/** HostProvider binds verified desktop drafts and waiting messages to the UI scope across token and port changes.
 * Cards, sealed queues and prompt history remain scoped to the credential. */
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
