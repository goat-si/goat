// Mobile system-browser OAuth (ASWebAuthenticationSession / Android Custom Tabs) with PKCE S256,
// strict state nonce, variant-pinned redirect scheme allowlist, Ed25519+Noise device proofs,
// trusted /v1/keys loginKey anchoring, and strict secret redaction.
//
// Hermes-safe: uses expo-crypto (never globalThis.crypto, structuredClone, URL.canParse, or WebCrypto).
import type { VerifiedMobileTokenSummary } from "@goat/mobile-pen-native";
import type * as CryptoModule from "expo-crypto";
import type * as WebBrowserModule from "expo-web-browser";

import type {
  AuthenticatedRosterMachine,
  MobileOAuthProvider,
  MobileOAuthSession,
  MobilePenChannel,
} from "./mobileOAuthSecureStore";

export const DEFAULT_MOBILE_LOGIN_URL = "https://auth.trygoat.ai";

export interface MobileOAuthNativeBridge {
  newIdentity(): Promise<{ readonly noiseKey: string; readonly noisePub: string }>;
  signPubFromKey(noiseKey: string): Promise<string>;
  normalizePenDeviceName(raw: string): Promise<string>;
  signDeviceStartProof(noiseKey: string, name: string): Promise<string>;
  signDevicePollProof(noiseKey: string, deviceCode: string): Promise<string>;
  verifyLoginToken(options: {
    readonly noiseKey: string;
    readonly loginUrl: string;
    readonly provider: string;
    readonly keysJson: string;
    readonly tokenJson: string;
    readonly nowUnixSec?: number;
  }): Promise<VerifiedMobileTokenSummary>;
}

export interface MobileOAuthDeps {
  readonly fetchImpl?: typeof fetch;
  readonly openAuthSession?: (
    url: string,
    redirectUrl: string,
  ) => Promise<{ readonly type: string; readonly url?: string }>;
  readonly getRandomBytes?: (byteCount: number) => Uint8Array;
  readonly sha256Base64?: (input: string) => Promise<string>;
  readonly native: MobileOAuthNativeBridge;
  readonly now?: () => number;
  readonly sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
}

export type MobileOAuthErrorCode =
  | "cancelled"
  | "invalid_callback"
  | "state_mismatch"
  | "oauth_denied"
  | "network_error"
  | "login_keys_unavailable"
  | "device_start_failed"
  | "handoff_failed"
  | "token_expired"
  | "token_verification_failed"
  | "channel_mismatch"
  | "sign_in_failed";

export class MobileOAuthError extends Error {
  readonly code: MobileOAuthErrorCode;
  constructor(code: MobileOAuthErrorCode, message: string) {
    super(message);
    this.name = "MobileOAuthError";
    this.code = code;
  }
}

const BASE64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

export function bytesToBase64Url(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const b0 = bytes[i] ?? 0;
    const b1 = bytes[i + 1] ?? 0;
    const b2 = bytes[i + 2] ?? 0;
    const triplet = (b0 << 16) | (b1 << 8) | b2;
    out += BASE64_ALPHABET[(triplet >> 18) & 0x3f];
    out += BASE64_ALPHABET[(triplet >> 12) & 0x3f];
    if (i + 1 < bytes.length) out += BASE64_ALPHABET[(triplet >> 6) & 0x3f];
    if (i + 2 < bytes.length) out += BASE64_ALPHABET[triplet & 0x3f];
  }
  return out.replace(/\+/g, "-").replace(/\//g, "_");
}

function base64ToBase64Url(b64: string): string {
  return b64.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

/** Constant-time string comparison for OAuth state nonces. */
export function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length || a.length === 0) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

/** Variant-pinned custom URL scheme callback: dev/preview/production NEVER cross-accept callbacks. */
export function resolveMobileOAuthScheme(appVariant: unknown): "goat2-dev" | "goat2-preview" | "goat2" {
  if (appVariant === "development") return "goat2-dev";
  if (appVariant === "preview") return "goat2-preview";
  return "goat2";
}

export function resolveMobileOAuthCallbackUrl(appVariant: unknown): string {
  return `${resolveMobileOAuthScheme(appVariant)}://oauth/callback`;
}

export function validateLoginOrigin(rawUrl: string): string {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl.trim());
  } catch {
    throw new MobileOAuthError("sign_in_failed", "Invalid sign-in service URL.");
  }
  const host = parsed.hostname.toLowerCase();
  const isLoopback = host === "127.0.0.1" || host === "localhost" || host === "::1";
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && isLoopback)) {
    throw new MobileOAuthError("sign_in_failed", "Sign-in service URL must use HTTPS.");
  }
  if (parsed.username || parsed.password) {
    throw new MobileOAuthError("sign_in_failed", "Sign-in service URL cannot contain credentials.");
  }
  return parsed.origin;
}

let cryptoPromise: Promise<typeof CryptoModule> | null = null;
function loadCrypto(): Promise<typeof CryptoModule> {
  return (cryptoPromise ??= import("expo-crypto"));
}

let webBrowserPromise: Promise<typeof WebBrowserModule> | null = null;
function loadWebBrowser(): Promise<typeof WebBrowserModule> {
  return (webBrowserPromise ??= import("expo-web-browser"));
}

export async function generatePkceAndState(deps?: {
  readonly getRandomBytes?: (n: number) => Uint8Array;
  readonly sha256Base64?: (input: string) => Promise<string>;
}): Promise<{
  readonly codeVerifier: string;
  readonly codeChallenge: string;
  readonly state: string;
}> {
  const randomBytes =
    deps?.getRandomBytes ??
    (await loadCrypto()).getRandomBytes;
  const sha256Base64 =
    deps?.sha256Base64 ??
    (async (input: string) => {
      const Crypto = await loadCrypto();
      return Crypto.digestStringAsync(Crypto.CryptoDigestAlgorithm.SHA256, input, {
        encoding: Crypto.CryptoEncoding.BASE64,
      });
    });
  const codeVerifier = bytesToBase64Url(randomBytes(32));
  const state = bytesToBase64Url(randomBytes(32));
  const digestB64 = await sha256Base64(codeVerifier);
  const codeChallenge = base64ToBase64Url(digestB64);
  return { codeVerifier, codeChallenge, state };
}

export interface ParsedOAuthCallback {
  readonly handoffCode: string | null;
  readonly authCode: string | null;
}

/**
 * Strictly validates an OAuth redirect URL from ASWebAuthenticationSession / Custom Tabs:
 * - Scheme, host ("oauth"), and pathname ("/callback") MUST match the variant-pinned callback URL.
 * - `state` parameter MUST match `expectedState` in constant time.
 * - Rejects `error` query params without echoing raw error_description secrets.
 */
export function validateOAuthCallbackUrl(
  callbackUrl: string,
  expectedCallbackUrl: string,
  expectedState: string,
): ParsedOAuthCallback {
  let parsed: URL;
  let expected: URL;
  try {
    parsed = new URL(callbackUrl);
    expected = new URL(expectedCallbackUrl);
  } catch {
    throw new MobileOAuthError("invalid_callback", "Sign-in callback URL was malformed.");
  }
  if (
    parsed.protocol.toLowerCase() !== expected.protocol.toLowerCase() ||
    parsed.host.toLowerCase() !== expected.host.toLowerCase() ||
    parsed.pathname !== expected.pathname
  ) {
    throw new MobileOAuthError("invalid_callback", "Sign-in callback did not match this app build.");
  }
  const returnedState = parsed.searchParams.get("state") ?? "";
  if (!constantTimeEqual(returnedState, expectedState)) {
    throw new MobileOAuthError("state_mismatch", "Sign-in verification state did not match.");
  }
  const oauthError = parsed.searchParams.get("error");
  if (oauthError) {
    if (oauthError === "access_denied" || oauthError === "cancelled") {
      throw new MobileOAuthError("cancelled", "Sign-in was cancelled.");
    }
    throw new MobileOAuthError("oauth_denied", "Sign-in was refused by the identity provider.");
  }
  const handoff = parsed.searchParams.get("handoff")?.trim() ?? "";
  const code = parsed.searchParams.get("code")?.trim() ?? "";
  if (!handoff && !code) {
    throw new MobileOAuthError("invalid_callback", "Sign-in callback did not include a confirmation code.");
  }
  return {
    handoffCode: handoff || null,
    authCode: code || null,
  };
}

/**
 * Closed allowlisted error redaction for every mobile OAuth / discovery error surface.
 * Guarantees zero JWTs, OAuth codes, handoffs, state nonces, PKCE verifiers, or room keys ever reach UI or logs.
 */
export function redactMobileAuthError(error: unknown): {
  readonly code: MobileOAuthErrorCode;
  readonly message: string;
} {
  if (error instanceof MobileOAuthError) {
    return { code: error.code, message: error.message };
  }
  const raw = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  const lower = raw.toLowerCase();
  if (lower.includes("cancel")) {
    return { code: "cancelled", message: "Sign-in was cancelled." };
  }
  if (lower.includes("state")) {
    return { code: "state_mismatch", message: "Sign-in verification state did not match." };
  }
  if (lower.includes("expired") || lower.includes("timeout")) {
    return { code: "token_expired", message: "Sign-in session expired. Please try again." };
  }
  if (lower.includes("channel")) {
    return { code: "channel_mismatch", message: "Build channel mismatch detected." };
  }
  if (lower.includes("network") || lower.includes("fetch") || lower.includes("offline")) {
    return { code: "network_error", message: "Could not reach the GOAT sign-in service." };
  }
  return { code: "sign_in_failed", message: "Sign-in could not be completed. Please try again." };
}

function asObj(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asNonEmptyStr(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

/** Fetches the raw `/v1/keys` JSON keyset from the pinned login origin for Go `VerifyLoginToken`. */
export async function fetchTrustedLoginKeysJson(
  loginUrl: string,
  fetchImpl: typeof fetch = globalThis.fetch,
): Promise<string> {
  const origin = validateLoginOrigin(loginUrl);
  let res: Response;
  try {
    res = await fetchImpl(`${origin}/v1/keys`, {
      method: "GET",
      headers: { Accept: "application/json", "Cache-Control": "no-store" },
    });
  } catch {
    throw new MobileOAuthError("network_error", "Could not reach the GOAT sign-in service.");
  }
  if (!res.ok) {
    throw new MobileOAuthError("login_keys_unavailable", "Could not load sign-in verification keys.");
  }
  const text = await res.text().catch(() => "");
  const parsed: unknown = (() => {
    try {
      return JSON.parse(text);
    } catch {
      return null;
    }
  })();
  const obj = asObj(parsed);
  if (!obj || !Array.isArray(obj.keys) || obj.keys.length === 0) {
    throw new MobileOAuthError("login_keys_unavailable", "Sign-in service returned no verification keys.");
  }
  return text;
}

export interface RunMobileOAuthParams {
  readonly provider: MobileOAuthProvider;
  readonly appVariant: unknown;
  readonly channel: MobilePenChannel;
  readonly deviceName: string;
  readonly loginUrl?: string;
  readonly signal?: AbortSignal;
}

function defaultSleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new MobileOAuthError("cancelled", "Sign-in was cancelled."));
      return;
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      reject(new MobileOAuthError("cancelled", "Sign-in was cancelled."));
    };
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

/**
 * Full C4 system-browser Mobile OAuth flow:
 * 1. Fetches trusted `/v1/keys` JSON from pinned login origin.
 * 2. Generates fresh 32-byte Pen identity (`newIdentity` + `signPubFromKey`) + PKCE S256 + CSPRNG state.
 * 3. Calls `POST /v1/device/start` with native Ed25519 `signDeviceStartProof`.
 * 4. Opens system browser (`ASWebAuthenticationSession` / Chrome Custom Tabs) to `/v1/oauth/<provider>/start`
 *    with variant-pinned `<scheme>://oauth/callback`, `state`, and PKCE `S256`.
 * 5. Strictly validates callback URL & constant-time `state`, redeems handoff via `/v1/device/complete-handoff`
 *    (with `codeVerifier`), and polls `/v1/device/token` with native `signDevicePollProof`.
 * 6. Verifies raw `tokenJson` in Go `verifyLoginToken` against anchored `/v1/keys` (signature + validity window +
 *    phone key binding) and extracts the authenticated account roster (`meshId` + `members`).
 */
export async function runMobileOAuthSignIn(
  params: RunMobileOAuthParams,
  deps: MobileOAuthDeps,
): Promise<MobileOAuthSession> {
  const fetchImpl = deps.fetchImpl ?? globalThis.fetch;
  const now = deps.now ?? Date.now;
  const sleep = deps.sleep ?? defaultSleep;
  const openAuthSession =
    deps.openAuthSession ??
    (async (url: string, redirectUrl: string) => {
      const WebBrowser = await loadWebBrowser();
      return WebBrowser.openAuthSessionAsync(url, redirectUrl, { preferEphemeralSession: false });
    });

  const origin = validateLoginOrigin(params.loginUrl ?? DEFAULT_MOBILE_LOGIN_URL);
  const redirectUri = resolveMobileOAuthCallbackUrl(params.appVariant);

  // 1. Anchor trusted signing keys from login origin first.
  const keysJson = await fetchTrustedLoginKeysJson(origin, fetchImpl);

  // 2. Generate fresh Pen identity + PKCE S256 + CSPRNG state + random sessionId.
  const id = await deps.native.newIdentity();
  const signPub = await deps.native.signPubFromKey(id.noiseKey);
  const penDeviceName = await deps.native.normalizePenDeviceName(params.deviceName);
  const pkce = await generatePkceAndState({
    getRandomBytes: deps.getRandomBytes,
    sha256Base64: deps.sha256Base64,
  });
  const getRandom = deps.getRandomBytes ?? (await loadCrypto()).getRandomBytes;
  const sessionId = `ms_${bytesToBase64Url(getRandom(16))}`;

  // 3. Start device flow bound to this phone's signing & Noise public keys.
  const startProof = await deps.native.signDeviceStartProof(id.noiseKey, penDeviceName);
  let startRes: Response;
  try {
    startRes = await fetchImpl(`${origin}/v1/device/start`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify({
        signPub,
        noisePub: id.noisePub,
        name: penDeviceName,
        proof: startProof,
        provider: params.provider,
      }),
    });
  } catch {
    throw new MobileOAuthError("network_error", "Could not start sign-in.");
  }
  if (!startRes.ok) {
    throw new MobileOAuthError("device_start_failed", "Could not initialize device sign-in.");
  }
  const startBody = asObj(await startRes.json().catch(() => null));
  const deviceCode = asNonEmptyStr(startBody?.deviceCode) ?? asNonEmptyStr(startBody?.device_code);
  const userCode = asNonEmptyStr(startBody?.userCode) ?? asNonEmptyStr(startBody?.user_code);
  const intervalSec = Math.max(
    1,
    Math.min(15, typeof startBody?.interval === "number" ? startBody.interval : 2),
  );
  const expiresInSec = Math.max(
    30,
    Math.min(600, typeof startBody?.expiresIn === "number" ? startBody.expiresIn : 300),
  );
  if (!deviceCode || !userCode) {
    throw new MobileOAuthError("device_start_failed", "Incomplete device sign-in response.");
  }

  // 4. Launch system browser OAuth (ASWebAuthenticationSession / Custom Tabs) with PKCE S256 + state.
  const authUrl = new URL(`${origin}/v1/oauth/${encodeURIComponent(params.provider)}/start`);
  authUrl.searchParams.set("code", userCode);
  authUrl.searchParams.set("callback", redirectUri);
  authUrl.searchParams.set("state", pkce.state);
  authUrl.searchParams.set("code_challenge", pkce.codeChallenge);
  authUrl.searchParams.set("code_challenge_method", "S256");

  const browserResult = await openAuthSession(authUrl.toString(), redirectUri);
  if (browserResult.type === "cancel" || browserResult.type === "dismiss") {
    throw new MobileOAuthError("cancelled", "Sign-in was cancelled.");
  }
  if (browserResult.type !== "success" || typeof browserResult.url !== "string") {
    throw new MobileOAuthError("sign_in_failed", "Sign-in browser did not complete.");
  }

  // 5. Strictly validate redirect URL scheme/host/path & constant-time state nonce.
  const callback = validateOAuthCallbackUrl(browserResult.url, redirectUri, pkce.state);

  // 6. Redeem handoff with PKCE codeVerifier.
  if (callback.handoffCode || callback.authCode) {
    let handoffRes: Response;
    try {
      handoffRes = await fetchImpl(`${origin}/v1/device/complete-handoff`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({
          ...(callback.handoffCode ? { handoff: callback.handoffCode } : {}),
          ...(callback.authCode ? { code: callback.authCode } : {}),
          deviceCode,
          codeVerifier: pkce.codeVerifier,
        }),
      });
    } catch {
      throw new MobileOAuthError("network_error", "Could not finish browser sign-in handoff.");
    }
    if (!handoffRes.ok) {
      throw new MobileOAuthError("handoff_failed", "Sign-in confirmation was rejected.");
    }
  }

  // 7. Poll /v1/device/token with native signed poll proof until verified login.Token arrives.
  const deadlineMs = now() + Math.min(expiresInSec * 1000, 120_000);
  let rawTokenJson: string | null = null;
  let waitMs = intervalSec * 1000;

  for (let attempt = 0; attempt < 30; attempt++) {
    if (params.signal?.aborted) {
      throw new MobileOAuthError("cancelled", "Sign-in was cancelled.");
    }
    if (now() >= deadlineMs) {
      throw new MobileOAuthError("token_expired", "Sign-in timed out. Please try again.");
    }
    const pollProof = await deps.native.signDevicePollProof(id.noiseKey, deviceCode);
    let tokenRes: Response;
    try {
      tokenRes = await fetchImpl(`${origin}/v1/device/token`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({
          deviceCode,
          proof: pollProof,
        }),
      });
    } catch {
      throw new MobileOAuthError("network_error", "Could not retrieve sign-in token.");
    }
    if (tokenRes.status === 200) {
      const text = await tokenRes.text().catch(() => "");
      if (text.length > 0) {
        rawTokenJson = text;
        break;
      }
    }
    if (tokenRes.status === 428 || tokenRes.status === 202) {
      await sleep(waitMs, params.signal);
      continue;
    }
    if (tokenRes.status === 429) {
      waitMs = Math.min(waitMs + 2000, 15_000);
      await sleep(waitMs, params.signal);
      continue;
    }
    if (tokenRes.status === 410) {
      throw new MobileOAuthError("token_expired", "Sign-in expired. Please try again.");
    }
    if (tokenRes.status === 403) {
      throw new MobileOAuthError("oauth_denied", "Sign-in was denied.");
    }
    throw new MobileOAuthError("sign_in_failed", "Could not complete sign-in.");
  }

  if (!rawTokenJson) {
    throw new MobileOAuthError("token_expired", "Sign-in did not complete in time.");
  }

  // 8. Anchor loginKey against /v1/keys + verify signature, validity time, and phone key binding in native Go.
  let verified: VerifiedMobileTokenSummary;
  try {
    verified = await deps.native.verifyLoginToken({
      noiseKey: id.noiseKey,
      loginUrl: origin,
      provider: params.provider,
      keysJson,
      tokenJson: rawTokenJson,
      nowUnixSec: Math.floor(now() / 1000),
    });
  } catch {
    throw new MobileOAuthError(
      "token_verification_failed",
      "Account verification failed cryptographic checks.",
    );
  }

  const parsedToken = asObj(
    (() => {
      try {
        return JSON.parse(rawTokenJson);
      } catch {
        return null;
      }
    })(),
  );
  const assertionObj = asObj(parsedToken?.assertion);
  if (!assertionObj) {
    throw new MobileOAuthError("token_verification_failed", "Verified token was missing assertion.");
  }
  const assertionJson = JSON.stringify(assertionObj);
  const entitlement = asNonEmptyStr(parsedToken?.entitlement) ?? undefined;
  const meshId = verified.meshId ?? null;
  const roster: AuthenticatedRosterMachine[] = verified.members.map((m) => ({
    nodeId: m.nodeId,
    noisePub: m.noisePub,
    meshId: meshId ?? "",
    name: m.name || m.nodeId,
  }));

  return {
    sessionId,
    accountId: verified.accountId,
    sub: verified.sub,
    email: verified.email ?? null,
    displayName: verified.displayName ?? verified.email ?? "GOAT Account",
    provider: params.provider,
    loginUrl: origin,
    channel: params.channel,
    noiseKeyBase64: id.noiseKey,
    noisePubBase64: id.noisePub,
    signPubBase64: signPub,
    assertionJson,
    ...(entitlement ? { entitlement } : {}),
    meshId,
    roster,
    rosterUnverified: verified.rosterUnverified ?? true,
    expiresAtMs: verified.expiresAtSec * 1000,
    signedInAtMs: now(),
  };
}
