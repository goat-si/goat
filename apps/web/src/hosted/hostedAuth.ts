// M6-LIVE Hosted Browser Authentication Store (`nightly.app.trygoat.ai` / `app.trygoat.ai`).
// Memory-only session store: extracts & immediately scrubs `#web_auth=<webCode>` from the URL fragment,
// generates ephemeral Ed25519 + X25519 keypairs via `@goat2/pen-protocol`, exchanges for an EdDSA relay
// entitlement + same-account `login.Assertion` + host list at `https://auth.trygoat.ai/v1/web/session/exchange`.
// Zero localStorage or query-string secret persistence; sessionStorage holds only a one-shot, tab-scoped
// "sign-in started" expiry marker (no code, key or token) that binds the `#web_auth` return to this tab.
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";
import { fromBase64Url, toBase64Url } from "@goat2/pen-protocol/client/bytes";
import type { KeyPair } from "@goat2/pen-protocol/client/crypto";
import type { Random } from "@goat2/pen-protocol/client/runtime";
import { loadHostedKeyCrypto } from "./hostedChunks.ts";
import { clearHostedAssetBlobs } from "./hostedHttp.ts";
import {
  HOSTED_NODE_ID_RE,
  isHostedBrowserOrigin,
  registerHostedLiveHandlers,
  resetHostedLiveWorkspace,
  syncHostedLiveWorkspace,
  validateHostedRelayOrigin,
  type HostedHostEntry,
} from "./hostedRuntime.ts";
import { asRecord, asNonEmptyString } from "~/lib/records.ts";
import { webT } from "../i18n/index.ts";

export const DEFAULT_HOSTED_AUTH_ORIGIN = "https://auth.trygoat.ai";
export const DEFAULT_HOSTED_RELAY_ORIGIN = "https://158-180-76-7.sslip.io";
const WEB_AUTH_CODE_RE = /^[A-Za-z0-9_-]{16,128}$/;
/**
 * Tab-scoped, one-shot marker written when this tab starts hosted sign-in. A `#web_auth` return is exchanged only
 * when the marker is present and fresh, so a crafted link carrying someone else's code cannot sign this browser into
 * that account (login CSRF). It holds only an expiry time, never a code or key; sessionStorage is per tab and origin.
 */
const HOSTED_SIGN_IN_STATE_KEY = "goat2.hostedAuth.signInStarted";
const HOSTED_SIGN_IN_STATE_TTL_MS = 10 * 60_000;

/** The Noise public key length (pen-protocol KEY_LENGTH), written out so this entry module loads no crypto. */
export const HOSTED_KEY_LENGTH = 32;

export type HostedAuthProvider = "google" | "github";
export type HostedAuthStatus = "idle" | "loading" | "unauthenticated" | "tier_gated" | "authenticated";

export interface HostedAuthAccount {
  readonly accountId: string;
  readonly email: string;
  readonly name: string;
  readonly tier: string;
  readonly browserWorkspace: boolean;
  readonly relayAllowed: boolean;
  readonly maxHosts: number | null;
}

/** Strict two-key wire shape expected by Go `pen/internal/login/login.go` (`strictjson.Unmarshal`). */
export interface HostedAuthAssertion {
  readonly body: string;
  readonly sig: string;
}

export interface TempWebGrantWire {
  readonly v: 1;
  readonly grantId: string;
  readonly accountId: string;
  readonly meshId: string;
  readonly targetNodeId: string;
  readonly sessionId: string;
  readonly nonce: string;
  readonly origin: string;
  readonly webSignPub: string;
  readonly webNoisePub: string;
  readonly scope: "temporary_web_session";
  readonly issuedAtMs: number;
  readonly expiresAtMs: number;
  readonly idleTimeoutMs: number;
  readonly approverPhoneId: string;
  readonly approverSignPub: string;
  readonly browserLabel?: string;
  readonly ipRegion?: string;
  readonly sig: string;
}

export interface HostedAuthHost {
  readonly nodeId: string;
  readonly name: string;
  readonly noisePub: string;
  readonly signPub: string;
  readonly deviceKind: string;
}

export interface HostedAuthSession {
  readonly mode?: "account" | "temporary_web_session";
  readonly account: HostedAuthAccount;
  readonly entitlement: string;
  readonly entitlementExpiresAt: number;
  readonly assertion?: HostedAuthAssertion;
  readonly tempWebGrant?: TempWebGrantWire;
  readonly sessionExpiresAtMs?: number;
  readonly idleTimeoutMs?: number;
  readonly relayUrl: string;
  readonly hosts: ReadonlyArray<HostedAuthHost>;
  readonly localSign: KeyPair;
  readonly localNoise: KeyPair;
}

export interface HostedAuthSnapshot {
  readonly status: HostedAuthStatus;
  readonly session: HostedAuthSession | null;
  readonly activeNodeId: string | null;
  readonly error: string | null;
  readonly nowMs?: number;
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

export function defaultBrowserRandom(length: number): Uint8Array {
  const bytes = new Uint8Array(length);
  globalThis.crypto.getRandomValues(bytes);
  return bytes;
}

function hostedSessionStorage(): Storage | null {
  try {
    return typeof window !== "undefined" ? window.sessionStorage : null;
  } catch {
    return null;
  }
}

function armHostedSignInState(): void {
  try {
    hostedSessionStorage()?.setItem(
      HOSTED_SIGN_IN_STATE_KEY,
      JSON.stringify({ v: 1, exp: Date.now() + HOSTED_SIGN_IN_STATE_TTL_MS }),
    );
  } catch {
    // Storage unavailable (private mode quota): the return is refused and the user sees the sign-in error.
  }
}

/** Reads and always removes the marker; true only for a fresh marker this tab wrote. */
function consumeHostedSignInState(): boolean {
  const storage = hostedSessionStorage();
  if (!storage) return false;
  try {
    const raw = storage.getItem(HOSTED_SIGN_IN_STATE_KEY);
    storage.removeItem(HOSTED_SIGN_IN_STATE_KEY);
    if (raw === null) return false;
    const rec = asRecord(JSON.parse(raw));
    return rec?.v === 1 && typeof rec.exp === "number" && Date.now() < rec.exp;
  } catch {
    return false;
  }
}

/**
 * Extracts `#web_auth=<webCode>` strictly from the URL fragment (never query string)
 * and immediately scrubs the fragment via `history.replaceState` before returning.
 */
export function extractAndScrubWebAuthFragment(
  loc: Pick<Location, "hash" | "pathname" | "search"> | undefined = typeof window !== "undefined"
    ? window.location
    : undefined,
  hist: Pick<History, "replaceState"> | undefined = typeof window !== "undefined" ? window.history : undefined,
): string | null {
  if (!loc || !loc.hash || loc.hash.length <= 1) return null;
  const raw = loc.hash.startsWith("#") ? loc.hash.slice(1) : loc.hash;
  const params = new URLSearchParams(raw);
  if (!params.has("web_auth")) return null;
  // Scrub fragment unconditionally so one-shot auth codes never persist in history or referrer.
  try {
    hist?.replaceState(null, "", `${loc.pathname}${loc.search}`);
  } catch {
    // Ignore history API errors in restricted sandboxes.
  }
  const code = params.get("web_auth")?.trim() ?? "";
  if (!WEB_AUTH_CODE_RE.test(code)) return null;
  return code;
}

/**
 * The return origin as the URL parser serializes it, when the two differ only in letter case
 * ("https://NIGHTLY.app.trygoat.ai" -> "https://nightly.app.trygoat.ai", #5587): DNS names ignore case, the auth
 * service's allowlist does not. Anything else (a path, userinfo, a default port, IDN, a value that does not parse) goes
 * unchanged, so the service keeps judging it; nothing is rewritten into an allowed origin.
 */
export function canonicalReturnOrigin(returnOrigin: string): string {
  // Printable ASCII only: toLowerCase also folds Unicode (the Kelvin sign becomes "k"), which is more than case.
  if (!/^[\x21-\x7e]+$/.test(returnOrigin)) return returnOrigin;
  try {
    const { origin } = new URL(returnOrigin);
    return origin !== "null" && origin.toLowerCase() === returnOrigin.toLowerCase() ? origin : returnOrigin;
  } catch {
    return returnOrigin;
  }
}

export function buildHostedWebOAuthStartUrl(
  provider: HostedAuthProvider,
  returnOrigin: string,
  authOrigin: string = DEFAULT_HOSTED_AUTH_ORIGIN,
): string {
  const base = authOrigin.replace(/\/+$/, "");
  const prompt = provider === "google" ? "&prompt=select_account" : "";
  return `${base}/v1/oauth/${provider}/web-start?return_to=${encodeURIComponent(canonicalReturnOrigin(returnOrigin))}${prompt}`;
}

export function parseHostedSessionExchangePayload(
  raw: unknown,
  localSign: KeyPair,
  localNoise: KeyPair,
  opts?: { readonly hostedOrigin?: boolean },
): HostedAuthSession & { readonly assertion: HostedAuthAssertion } {
  const rec = asRecord(raw);
  if (!rec) throw new Error("malformed_web_session_response");
  const acctRec = asRecord(rec.account);
  const accountId = asNonEmptyString(acctRec?.accountId);
  const email = asNonEmptyString(acctRec?.email) ?? "";
  const name = asNonEmptyString(acctRec?.name) ?? email;
  const tier = asNonEmptyString(acctRec?.tier) ?? "waitlist";
  const browserWorkspace = acctRec?.browserWorkspace === true;
  const relayAllowed = acctRec?.relayAllowed === true;
  const maxHosts = typeof acctRec?.maxHosts === "number" && Number.isFinite(acctRec.maxHosts) ? acctRec.maxHosts : null;
  if (!accountId) throw new Error("missing_account_id");

  const entitlement = asNonEmptyString(rec.entitlement);
  if (!entitlement) throw new Error("missing_entitlement");
  const entitlementExpiresAt =
    typeof rec.entitlementExpiresAt === "number" && Number.isFinite(rec.entitlementExpiresAt)
      ? rec.entitlementExpiresAt
      : Date.now() + 3600_000;

  const assertionRec = asRecord(rec.assertion);
  const assertionBody = asNonEmptyString(assertionRec?.body);
  const assertionSig = asNonEmptyString(assertionRec?.sig);
  if (!assertionBody || !assertionSig) throw new Error("missing_login_assertion");

  const rawRelay = asNonEmptyString(rec.relayUrl) ?? DEFAULT_HOSTED_RELAY_ORIGIN;
  const relayUrl =
    validateHostedRelayOrigin(rawRelay, { hostedOrigin: opts?.hostedOrigin ?? true }) ?? DEFAULT_HOSTED_RELAY_ORIGIN;

  const rawHosts = Array.isArray(rec.hosts) ? rec.hosts : [];
  const hosts: HostedAuthHost[] = [];
  for (const entry of rawHosts) {
    const h = asRecord(entry);
    if (!h) continue;
    const nodeId = asNonEmptyString(h.nodeId);
    const hostName = asNonEmptyString(h.name);
    const noisePub = asNonEmptyString(h.noisePub);
    const signPub = asNonEmptyString(h.signPub) ?? "";
    const deviceKind = asNonEmptyString(h.deviceKind) ?? "host";
    if (!nodeId || !HOSTED_NODE_ID_RE.test(nodeId) || !hostName || !noisePub) continue;
    const decodedNoise = fromBase64Url(noisePub);
    if (!decodedNoise || decodedNoise.length !== HOSTED_KEY_LENGTH) continue;
    hosts.push({ nodeId, name: hostName, noisePub, signPub, deviceKind });
  }

  return {
    mode: "account",
    account: { accountId, email, name, tier, browserWorkspace, relayAllowed, maxHosts },
    entitlement,
    entitlementExpiresAt,
    // Strictly omit any extra outer key (like `kid`): Go `login.Assertion` uses `strictjson.Unmarshal`.
    assertion: { body: assertionBody, sig: assertionSig },
    relayUrl,
    hosts,
    localSign,
    localNoise,
  };
}

export function pickPreferredHostedNodeId(hosts: ReadonlyArray<HostedAuthHost>): string | null {
  if (hosts.length === 0) return null;
  const hub = hosts.find((h) => h.name.toLowerCase() === "mbp-hub");
  return hub?.nodeId ?? hosts[0]?.nodeId ?? null;
}

export async function exchangeHostedWebAuthCode(opts: {
  readonly webCode: string;
  readonly authOrigin?: string;
  readonly fetchImpl?: FetchLike;
  readonly random?: Random;
  readonly hostedOrigin?: boolean;
}): Promise<HostedAuthSession & { readonly assertion: HostedAuthAssertion }> {
  const random = opts.random ?? defaultBrowserRandom;
  const { generateEd25519, generateX25519 } = await loadHostedKeyCrypto().catch(() => {
    throw new Error(webT("appError.signInIncomplete"));
  });
  const localSign = generateEd25519(random);
  const localNoise = generateX25519(random);
  const authBase = (opts.authOrigin ?? DEFAULT_HOSTED_AUTH_ORIGIN).replace(/\/+$/, "");
  const fetchFn = opts.fetchImpl ?? globalThis.fetch;
  const res = await fetchFn(`${authBase}/v1/web/session/exchange`, {
    method: "POST",
    cache: "no-store",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      webCode: opts.webCode,
      signPub: toBase64Url(localSign.publicKey),
      noisePub: toBase64Url(localNoise.publicKey),
    }),
  });
  if (!res.ok) {
    let detail = webT("appError.signInExchangeFailed", { status: res.status });
    try {
      const errBody = asRecord(await res.json());
      const msg = asNonEmptyString(errBody?.message) ?? asNonEmptyString(errBody?.error);
      if (msg) detail = msg;
    } catch {
      // Ignore non-JSON error bodies.
    }
    throw new Error(detail);
  }
  return parseHostedSessionExchangePayload(await res.json(), localSign, localNoise, {
    ...(opts.hostedOrigin !== undefined ? { hostedOrigin: opts.hostedOrigin } : {}),
  });
}

// ---------- Reactive External Store (memory-only, zero component useEffects) ----------

const INITIAL_HOSTED_AUTH_STATE: HostedAuthSnapshot = {
  status: "idle",
  session: null,
  activeNodeId: null,
  error: null,
};

let authState: HostedAuthSnapshot = INITIAL_HOSTED_AUTH_STATE;
const authListeners = new Set<() => void>();
let bootstrapped = false;
let tempSessionExpiryTimer: ReturnType<typeof setTimeout> | null = null;
let tempSessionTickTimer: ReturnType<typeof setInterval> | null = null;
let removeTempSessionLifecycleListeners: (() => void) | null = null;
/** Bumped on sign-out and reset; an exchange started under an older generation never publishes its result. */
let authGeneration = 0;
let testFetchOverride: FetchLike | undefined;
let testRandomOverride: Random | undefined;
let testNavigateOverride: ((url: string) => void) | undefined;
let testAuthOriginOverride: string | undefined;

function emitAuth(next: HostedAuthSnapshot): void {
  authState = next;
  for (const listener of authListeners) listener();
}

function clearTempSessionTimersAndLifecycle(): void {
  if (tempSessionExpiryTimer !== null) {
    clearTimeout(tempSessionExpiryTimer);
    tempSessionExpiryTimer = null;
  }
  if (tempSessionTickTimer !== null) {
    clearInterval(tempSessionTickTimer);
    tempSessionTickTimer = null;
  }
  if (removeTempSessionLifecycleListeners !== null) {
    removeTempSessionLifecycleListeners();
    removeTempSessionLifecycleListeners = null;
  }
}

/** Best-effort zeroing of in-memory ephemeral Ed25519 + X25519 private keys. */
export function wipeHostedSessionKeys(session: HostedAuthSession | null | undefined = authState.session): void {
  if (!session) return;
  try {
    session.localSign.privateKey.fill(0);
  } catch {
    // Ignore read-only/detached buffer errors.
  }
  try {
    session.localNoise.privateKey.fill(0);
  } catch {
    // Ignore read-only/detached buffer errors.
  }
}

function attachTempSessionLifecycle(expiresAtMs: number): void {
  clearTempSessionTimersAndLifecycle();
  const remaining = expiresAtMs - Date.now();
  if (remaining <= 0) {
    signOutHostedAuth();
    return;
  }
  // Client-side enforcement of hard non-extendable absolute session TTL (backed by authoritative Pen + Host TTL).
  tempSessionExpiryTimer = setTimeout(() => {
    tempSessionExpiryTimer = null;
    signOutHostedAuth();
  }, Math.min(remaining, 0x7fff_ffff));
  tempSessionTickTimer = setInterval(() => {
    const cur = authState.session;
    if (!cur || cur.mode !== "temporary_web_session" || typeof cur.sessionExpiresAtMs !== "number") {
      clearTempSessionTimersAndLifecycle();
      return;
    }
    const now = Date.now();
    if (now >= cur.sessionExpiresAtMs) {
      signOutHostedAuth();
      return;
    }
    emitAuth({ ...authState, nowMs: now });
  }, 1000);
  if (typeof window !== "undefined") {
    const onUnload = (): void => {
      wipeHostedSessionKeys();
      signOutHostedAuth();
    };
    const onPageShow = (event: PageTransitionEvent): void => {
      if (event.persisted) {
        wipeHostedSessionKeys();
        signOutHostedAuth();
      }
    };
    window.addEventListener("pagehide", onUnload);
    window.addEventListener("beforeunload", onUnload);
    window.addEventListener("pageshow", onPageShow);
    removeTempSessionLifecycleListeners = () => {
      window.removeEventListener("pagehide", onUnload);
      window.removeEventListener("beforeunload", onUnload);
      window.removeEventListener("pageshow", onPageShow);
    };
  }
}

function toHostedHostEntries(hosts: ReadonlyArray<HostedAuthHost>): ReadonlyArray<HostedHostEntry> {
  return hosts.map((host, idx) => ({
    nodeId: host.nodeId,
    name: host.name,
    role: host.name.toLowerCase() === "mbp-hub" || idx === 0 ? "home" : "child",
    os: host.deviceKind === "host" ? "GOAT 2 Host" : host.deviceKind,
    online: true,
    lastSeenLabel: "Now",
    runningThreads: 0,
    pendingApprovals: 0,
  }));
}

function relayHostLabel(relayUrl: string): string {
  try {
    return new URL(relayUrl).host;
  } catch {
    return "relay.trygoat.ai";
  }
}

export function bootstrapHostedAuthIfNeeded(opts?: {
  readonly hostedOrigin?: boolean;
  readonly loc?: Pick<Location, "hash" | "pathname" | "search">;
  readonly hist?: Pick<History, "replaceState">;
}): Promise<HostedAuthSession | null> | null {
  const hostedOrigin = opts?.hostedOrigin ?? isHostedBrowserOrigin();
  if (!hostedOrigin) return null;
  if (bootstrapped) return null;
  bootstrapped = true;

  registerHostedLiveHandlers({
    onSelectNode: (nodeId) => {
      selectHostedAuthNode(nodeId);
    },
  });

  const webCode = extractAndScrubWebAuthFragment(opts?.loc, opts?.hist);
  if (!webCode) {
    emitAuth({ status: "unauthenticated", session: null, activeNodeId: null, error: null });
    return null;
  }
  if (!consumeHostedSignInState()) {
    emitAuth({ status: "unauthenticated", session: null, activeNodeId: null, error: webT("appError.signInNotStarted") });
    return null;
  }

  const generation = authGeneration;
  emitAuth({ status: "loading", session: null, activeNodeId: null, error: null });
  // A sign-out while the key crypto loads sends no request at all. When it did not load, the exchange reports that.
  const signedOut = loadHostedKeyCrypto().then(() => generation !== authGeneration, () => false);
  return signedOut.then((stop) => (stop ? null : exchangeHostedWebAuthCode({
    webCode,
    ...(testAuthOriginOverride ? { authOrigin: testAuthOriginOverride } : {}),
    ...(testFetchOverride ? { fetchImpl: testFetchOverride } : {}),
    ...(testRandomOverride ? { random: testRandomOverride } : {}),
    hostedOrigin,
  })))
    .then((session) => {
      if (session === null || generation !== authGeneration) return null;
      const preferredNodeId = pickPreferredHostedNodeId(session.hosts);
      if (!session.account.browserWorkspace) {
        syncHostedLiveWorkspace({
          active: true,
          gate: "tier_gated",
          path: "offline",
          relayHost: relayHostLabel(session.relayUrl),
          activeNodeId: preferredNodeId,
          hosts: toHostedHostEntries(session.hosts),
        });
        emitAuth({ status: "tier_gated", session, activeNodeId: preferredNodeId, error: null });
        return session;
      }
      // Populate live workspace state before emitAuth so synchronous transport dial failures
      // (e.g. an already-expired entitlement firing session_revoked) are not overwritten afterward.
      syncHostedLiveWorkspace({
        active: true,
        gate: session.hosts.length === 0 ? "all_offline" : "ready",
        path: session.hosts.length === 0 ? "offline" : "reconnecting",
        relayHost: relayHostLabel(session.relayUrl),
        activeNodeId: preferredNodeId,
        hosts: toHostedHostEntries(session.hosts),
      });
      emitAuth({ status: "authenticated", session, activeNodeId: preferredNodeId, error: null });
      return session;
    })
    .catch((err: unknown) => {
      if (generation !== authGeneration) return null;
      const message = err instanceof Error ? err.message : webT("appError.signInIncomplete");
      emitAuth({ status: "unauthenticated", session: null, activeNodeId: null, error: message });
      return null;
    });
}

export function startHostedProviderSignIn(provider: HostedAuthProvider = "google"): void {
  const origin =
    typeof window !== "undefined" && window.location?.origin ? window.location.origin : "https://nightly.app.trygoat.ai";
  const url = buildHostedWebOAuthStartUrl(provider, origin, testAuthOriginOverride ?? DEFAULT_HOSTED_AUTH_ORIGIN);
  armHostedSignInState();
  if (testNavigateOverride) {
    testNavigateOverride(url);
    return;
  }
  if (typeof window !== "undefined") {
    window.location.assign(url);
  }
}

export function selectHostedAuthNode(nodeId: string): void {
  if (!authState.session) return;
  if (!authState.session.hosts.some((h) => h.nodeId === nodeId)) return;
  if (authState.activeNodeId === nodeId) return;
  emitAuth({ ...authState, activeNodeId: nodeId });
}

export function enterHostedTemporaryWebSession(opts: {
  readonly grant: TempWebGrantWire;
  readonly entitlement: string;
  readonly entitlementExpiresAt?: number;
  readonly relayUrl?: string;
  readonly hosts: ReadonlyArray<HostedAuthHost>;
  readonly localSign: KeyPair;
  readonly localNoise: KeyPair;
  readonly account?: Partial<HostedAuthAccount>;
  readonly hostedOrigin?: boolean;
}): HostedAuthSession {
  const now = Date.now();
  const validatedRelay =
    (opts.relayUrl
      ? validateHostedRelayOrigin(opts.relayUrl, { hostedOrigin: opts.hostedOrigin ?? true })
      : null) ?? DEFAULT_HOSTED_RELAY_ORIGIN;
  const targetHost =
    opts.hosts.find((h) => h.nodeId === opts.grant.targetNodeId) ?? opts.hosts[0] ?? null;
  const activeNodeId = targetHost?.nodeId ?? opts.grant.targetNodeId;
  const sessionExpiresAtMs = opts.grant.expiresAtMs;
  const entitlementExpiresAt = Math.min(
    typeof opts.entitlementExpiresAt === "number" && Number.isFinite(opts.entitlementExpiresAt)
      ? opts.entitlementExpiresAt
      : sessionExpiresAtMs,
    sessionExpiresAtMs,
  );
  const session: HostedAuthSession = {
    mode: "temporary_web_session",
    account: {
      accountId: opts.account?.accountId ?? opts.grant.accountId,
      email: opts.account?.email ?? "",
      name: opts.account?.name ?? opts.account?.email ?? webT("appError.temporarySession"),
      tier: opts.account?.tier ?? "temporary",
      browserWorkspace: true,
      relayAllowed: true,
      maxHosts: 1,
    },
    entitlement: opts.entitlement,
    entitlementExpiresAt,
    tempWebGrant: opts.grant,
    sessionExpiresAtMs,
    idleTimeoutMs: opts.grant.idleTimeoutMs,
    relayUrl: validatedRelay,
    hosts: targetHost ? [targetHost] : opts.hosts,
    localSign: opts.localSign,
    localNoise: opts.localNoise,
  };
  syncHostedLiveWorkspace({
    active: true,
    gate: session.hosts.length === 0 ? "all_offline" : "ready",
    path: session.hosts.length === 0 ? "offline" : "reconnecting",
    relayHost: relayHostLabel(session.relayUrl),
    activeNodeId,
    hosts: toHostedHostEntries(session.hosts),
  });
  emitAuth({
    status: "authenticated",
    session,
    activeNodeId,
    error: null,
    nowMs: now,
  });
  attachTempSessionLifecycle(sessionExpiresAtMs);
  return session;
}

export function signOutHostedAuth(): void {
  const temporary = authState.session?.mode === "temporary_web_session";
  clearTempSessionTimersAndLifecycle();
  wipeHostedSessionKeys();
  authGeneration += 1;
  clearHostedAssetBlobs();
  resetHostedLiveWorkspace();
  emitAuth({ status: "unauthenticated", session: null, activeNodeId: null, error: null });
  // The artifacts saved for offline reading go with the session, in every window (artifacts/offline/offlineCopies.ts
  // reads the mark). A temporary session saved none, and the account's are not its to drop.
  if (temporary) return;
  try {
    localStorage.setItem("goat2-artifact-offline", String(Date.now()));
    indexedDB.deleteDatabase("goat2-artifact-offline");
  } catch { /* a browser without storage kept none */ }
}

export function getHostedAuthSnapshot(): HostedAuthSnapshot {
  return authState;
}

export function subscribeHostedAuth(listener: () => void): () => void {
  authListeners.add(listener);
  return () => {
    authListeners.delete(listener);
  };
}

const HOSTED_AUTH_STORE: SnapshotSource<HostedAuthSnapshot> = { subscribe: subscribeHostedAuth, getSnapshot: getHostedAuthSnapshot };

/** The part of the hosted auth snapshot a component reads (lib/selectedSnapshot.ts). */
export function useHostedAuthStore<T>(selector: (snapshot: HostedAuthSnapshot) => T): T {
  return useSelectedSnapshot(HOSTED_AUTH_STORE, selector);
}

/** Test-only store reset & dependency injection hook. */
export function __resetHostedAuthStoreForTests(opts?: {
  readonly snapshot?: HostedAuthSnapshot;
  readonly bootstrapped?: boolean;
  readonly fetchImpl?: FetchLike;
  readonly random?: Random;
  readonly navigate?: (url: string) => void;
  readonly authOrigin?: string;
}): void {
  clearTempSessionTimersAndLifecycle();
  wipeHostedSessionKeys();
  authGeneration += 1;
  bootstrapped = opts?.bootstrapped ?? false;
  testFetchOverride = opts?.fetchImpl;
  testRandomOverride = opts?.random;
  testNavigateOverride = opts?.navigate;
  testAuthOriginOverride = opts?.authOrigin;
  emitAuth(opts?.snapshot ?? INITIAL_HOSTED_AUTH_STATE);
}
