/**
 * Mobile OAuth (System Browser ONLY — ASWebAuthenticationSession on iOS / Custom Tabs on Android)
 * for GOAT 2 automatic Pen 2 connection.
 *
 * Security invariants enforced here:
 * - NEVER embeds a WebView (`react-native-webview` is forbidden for Google/GitHub OAuth).
 * - Strict RFC 7636 PKCE `S256` + 192-bit CSPRNG `state` verified in constant time.
 * - Strict redirect URI allowlist (`goat2://oauth/callback`, `goat2-dev://oauth/callback`,
 *   `goat2-preview://oauth/callback`).
 * - Zero raw JWTs, assertions, verifiers, or device codes in error messages or logs.
 */
import type * as WebBrowser from "expo-web-browser";
import { APP_SCHEMES, MOBILE_APP_IDENTITY, PRODUCTION_SCHEME } from "@goat2/client/mobile-app-identity";
import { loadCrypto, loadWebBrowser } from "../../native/lazyNativeModules";
import { penPairingServices } from "../../connection/penPairingServices";

export const DEFAULT_MOBILE_LOGIN_URL = "https://auth.trygoat.ai";
export const ALLOWED_MOBILE_OAUTH_SCHEMES: ReadonlyArray<string> = APP_SCHEMES;
/** Upper bound for waiting on Desktop approval, whatever expiry the machine reports. */
export const MOBILE_APPROVAL_MAX_WAIT_MS = 10 * 60_000;
const OAUTH_CALLBACK_HOST = "oauth";
const OAUTH_CALLBACK_PATH = "/callback";

export type MobileOAuthProvider = "google" | "github";
export type MobileAccountProvider = MobileOAuthProvider | "apple";

export interface PkceSession {
  readonly codeVerifier: string;
  readonly codeChallenge: string;
  readonly codeChallengeMethod: "S256";
  readonly state: string;
}

export interface MobileOAuthCallbackSuccess {
  readonly ok: true;
  readonly code: string;
  readonly state: string;
}

export interface MobileOAuthCallbackFailure {
  readonly ok: false;
  readonly error: string;
}

export type MobileOAuthCallbackResult = MobileOAuthCallbackSuccess | MobileOAuthCallbackFailure;

export interface MobileDeviceLoginStart {
  readonly provider: MobileOAuthProvider;
  readonly deviceCode: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly expiresAtMs: number;
  readonly intervalSec: number;
}

export interface MobileAccountMeshMember {
  readonly nodeId: string;
  readonly name: string;
  readonly noisePub: string;
  readonly relays: readonly string[];
  readonly direct?: readonly string[];
}

export interface MobileDeviceTokenPayload {
  readonly accountId: string;
  readonly sub: string;
  readonly email: string;
  readonly provider: MobileAccountProvider;
  readonly assertionJson: string;
  readonly entitlement?: string;
  readonly meshId?: string;
  readonly members: readonly MobileAccountMeshMember[];
}

export type FetchLike = typeof fetch;

function bytesToBase64Url(bytes: Uint8Array): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const out: string[] = [];
  let i = 0;
  for (; i + 2 < bytes.length; i += 3) {
    const n = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    out.push(
      alphabet.charAt((n >> 18) & 63),
      alphabet.charAt((n >> 12) & 63),
      alphabet.charAt((n >> 6) & 63),
      alphabet.charAt(n & 63),
    );
  }
  const rem = bytes.length - i;
  if (rem === 1) {
    const n = (bytes[i] ?? 0) << 16;
    out.push(alphabet.charAt((n >> 18) & 63), alphabet.charAt((n >> 12) & 63));
  } else if (rem === 2) {
    const n = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8);
    out.push(
      alphabet.charAt((n >> 18) & 63),
      alphabet.charAt((n >> 12) & 63),
      alphabet.charAt((n >> 6) & 63),
    );
  }
  return out.join("");
}

function hexToBytes(hex: string): Uint8Array {
  const clean = hex.trim();
  const out = new Uint8Array(Math.floor(clean.length / 2));
  for (let i = 0; i < out.length; i++) {
    out[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

/** Constant-time string comparison for OAuth `state` verification. */
export function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

/** Redacts JWTs, Bearer tokens, and query or JSON opaque secrets before showing errors in UI. */
export function sanitizeMobileAuthError(raw: unknown, fallback = "Sign-in could not be completed."): string {
  const msg = raw instanceof Error ? raw.message : typeof raw === "string" ? raw : "";
  const cleaned = msg
    .replace(/eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*/g, "[redacted-jwt]")
    .replace(/Bearer\s+[A-Za-z0-9._~+/-]+=*/gi, "Bearer [redacted]")
    .replace(
      /"(?:device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof|noiseKey)"\s*:\s*"[^"]*"/gi,
      '"[redacted]"',
    )
    .replace(
      /(?:device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof)=[^\s&"']+/gi,
      "[redacted]",
    )
    .trim();
  if (!cleaned) return fallback;
  return cleaned.length > 220 ? `${cleaned.slice(0, 217)}...` : cleaned;
}

/** Canonical custom-scheme redirect URI for the active app variant. */
export function buildMobileOAuthRedirectUri(scheme: string = PRODUCTION_SCHEME): string {
  const normalized = scheme.trim().toLowerCase();
  if (!ALLOWED_MOBILE_OAUTH_SCHEMES.includes(normalized)) {
    throw new Error(`Unsupported mobile OAuth redirect scheme: ${scheme}`);
  }
  return `${normalized}://${OAUTH_CALLBACK_HOST}${OAUTH_CALLBACK_PATH}`;
}

/**
 * The URL scheme this build registered, read from the embedded Expo config (`Constants.expoConfig`). Hermes release
 * bundles do not inline `process.env.APP_VARIANT`, so reading it at runtime always picked the production scheme and a
 * Dev or Preview build sent its OAuth callback to the production app. Only GOAT's own schemes are accepted.
 */
export function resolveMobileOAuthScheme(
  expoConfig: { readonly scheme?: string | readonly string[]; readonly extra?: { readonly appVariant?: unknown } } | null | undefined,
): string {
  const declared = expoConfig?.scheme;
  const first = typeof declared === "string" ? declared : declared?.[0];
  const scheme = first?.trim().toLowerCase();
  if (scheme && ALLOWED_MOBILE_OAUTH_SCHEMES.includes(scheme)) return scheme;
  const variant = expoConfig?.extra?.appVariant;
  if (variant === "development") return MOBILE_APP_IDENTITY.development.scheme;
  if (variant === "preview") return MOBILE_APP_IDENTITY.preview.scheme;
  return PRODUCTION_SCHEME;
}

/**
 * When to stop polling for Desktop approval: the request's own expiry, never later than
 * `MOBILE_APPROVAL_MAX_WAIT_MS` after polling started (an unparseable or far-future expiry is bounded too).
 */
export function mobileApprovalPollDeadlineMs(expiresAt: string, startedAtMs: number): number {
  const cap = startedAtMs + MOBILE_APPROVAL_MAX_WAIT_MS;
  const parsed = Date.parse(expiresAt);
  return Number.isFinite(parsed) ? Math.min(parsed, cap) : cap;
}

/** Validates that `uri` is strictly one of the allowlisted `<scheme>://oauth/callback` URIs. */
export function isAllowedMobileOAuthRedirectUri(uri: string): boolean {
  try {
    const parsed = new URL(uri);
    const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
    if (!ALLOWED_MOBILE_OAUTH_SCHEMES.includes(scheme)) return false;
    if (parsed.username || parsed.password || parsed.port) return false;
    if (parsed.hostname.toLowerCase() !== OAUTH_CALLBACK_HOST) return false;
    if (parsed.pathname !== OAUTH_CALLBACK_PATH) return false;
    if (parsed.search || parsed.hash) return false;
    return true;
  } catch {
    return false;
  }
}

/** Ensures the login authority is HTTPS (or loopback HTTP for isolated tests). */
export function sanitizeLoginBaseUrl(raw: string | undefined): string {
  const candidate = (raw ?? DEFAULT_MOBILE_LOGIN_URL).trim().replace(/\/+$/, "");
  let parsed: URL;
  try {
    parsed = new URL(candidate);
  } catch {
    throw new Error("Invalid login service URL.");
  }
  const host = parsed.hostname.toLowerCase();
  const isLoopback = host === "127.0.0.1" || host === "localhost" || host === "[::1]";
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && isLoopback)) {
    throw new Error("Login service must use HTTPS.");
  }
  if (parsed.username || parsed.password) {
    throw new Error("Login service URL must not embed credentials.");
  }
  return `${parsed.origin}${parsed.pathname}`.replace(/\/+$/, "");
}

export async function signInWithNativeApple(options: { readonly noiseKey: string; readonly deviceName: string }) {
  const { signInWithApple } = await import("./mobileAppleSignIn");
  return signInWithApple({ ...options, loginUrl: sanitizeLoginBaseUrl(undefined) });
}

/** Generates a fresh RFC 7636 PKCE `S256` verifier/challenge pair and 192-bit CSPRNG `state`. */
export async function createMobilePkceSession(deps?: {
  readonly getRandomBytes?: (byteCount: number) => Uint8Array;
  readonly sha256Hex?: (input: string) => Promise<string>;
}): Promise<PkceSession> {
  let rand = deps?.getRandomBytes;
  let sha256 = deps?.sha256Hex;
  if (!rand || !sha256) {
    const Crypto = await loadCrypto();
    rand ??= Crypto.getRandomBytes;
    sha256 ??= (input: string) =>
      Crypto.digestStringAsync(Crypto.CryptoDigestAlgorithm.SHA256, input, {
        encoding: Crypto.CryptoEncoding.HEX,
      });
  }
  const verifierBytes = rand(32);
  const stateBytes = rand(24);
  if (verifierBytes.length < 32 || stateBytes.length < 24) {
    throw new Error("Insufficient CSPRNG entropy for PKCE.");
  }
  const codeVerifier = bytesToBase64Url(verifierBytes);
  const state = bytesToBase64Url(stateBytes);
  const challengeHex = await sha256(codeVerifier);
  const codeChallenge = bytesToBase64Url(hexToBytes(challengeHex));
  return {
    codeVerifier,
    codeChallenge,
    codeChallengeMethod: "S256",
    state,
  };
}

/** Builds a direct PKCE `S256` authorization URL aligned with `auth.trygoat.ai`'s `callback` contract. */
export function buildDirectPkceOAuthUrl(params: {
  readonly loginUrl?: string;
  readonly provider: MobileOAuthProvider;
  readonly redirectUri: string;
  readonly pkce: PkceSession;
  readonly userCode?: string;
}): string {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  if (!isAllowedMobileOAuthRedirectUri(params.redirectUri)) {
    throw new Error("Redirect URI is not in the GOAT mobile allowlist.");
  }
  const url = new URL(`${base}/v1/oauth/${params.provider}/start`);
  // Match canonical auth.trygoat.ai OAuth start contract (`crates/goat2-host-ws/src/account_oauth_handoff.rs`):
  // `callback`, `state`, `code`, `prompt=select_account` (Google) + RFC 7636 PKCE S256 parameters.
  url.searchParams.set("callback", params.redirectUri);
  url.searchParams.set("code_challenge", params.pkce.codeChallenge);
  url.searchParams.set("code_challenge_method", params.pkce.codeChallengeMethod);
  url.searchParams.set("state", params.pkce.state);
  if (params.userCode) {
    url.searchParams.set("code", params.userCode);
  }
  if (params.provider === "google") {
    url.searchParams.set("prompt", "select_account");
  }
  return url.toString();
}

/**
 * Redeems the verified OAuth callback handoff code against `POST /v1/device/complete-handoff`
 * (aligned with `account_oauth_handoff.rs`) along with the PKCE `codeVerifier`. Fails closed on
 * any non-2xx or HTML/captive-portal response so an unredeemed callback can never silently advance.
 */
export async function redeemMobileOAuthHandoff(params: {
  readonly loginUrl?: string;
  readonly deviceCode: string;
  readonly handoffCode: string;
  readonly codeVerifier: string;
  readonly fetchFn?: FetchLike;
}): Promise<void> {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  const deviceCode = params.deviceCode.trim();
  const handoffCode = params.handoffCode.trim();
  const codeVerifier = params.codeVerifier.trim();
  if (!deviceCode || !handoffCode || codeVerifier.length < 32) {
    throw new Error("OAuth handoff parameters are incomplete.");
  }
  const doFetch = params.fetchFn ?? fetch;
  const resp = await doFetch(`${base}/v1/device/complete-handoff`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      deviceCode,
      handoffCode,
      codeVerifier,
    }),
  });
  if (!resp.ok) {
    const text = await resp.text().catch(() => "");
    const safe = sanitizeMobileAuthError(text, `Sign-in handoff failed (${resp.status}).`);
    if (safe.includes(deviceCode) || safe.includes(handoffCode) || safe.includes(codeVerifier)) {
      throw new Error("Sign-in handoff was rejected by the auth service.");
    }
    throw new Error(safe);
  }
  const ct = (resp.headers.get("content-type") ?? "").toLowerCase();
  if (ct.includes("text/html") || ct.includes("application/xhtml+xml")) {
    throw new Error("Received an HTML page instead of the GOAT auth service.");
  }
}

/** Strictly parses and verifies an OAuth custom-scheme callback URL (allowlist + constant-time state). */
export function parseMobileOAuthCallback(
  callbackUrl: string,
  expectedRedirectUri: string,
  expectedState: string,
): MobileOAuthCallbackResult {
  if (!isAllowedMobileOAuthRedirectUri(expectedRedirectUri) || expectedState.length < 16) {
    return { ok: false, error: "Invalid OAuth session parameters." };
  }
  let parsed: URL;
  let expected: URL;
  try {
    parsed = new URL(callbackUrl);
    expected = new URL(expectedRedirectUri);
  } catch {
    return { ok: false, error: "Malformed OAuth callback URL." };
  }
  if (
    parsed.protocol.toLowerCase() !== expected.protocol.toLowerCase() ||
    parsed.hostname.toLowerCase() !== expected.hostname.toLowerCase() ||
    parsed.pathname !== expected.pathname ||
    parsed.username ||
    parsed.password ||
    parsed.port ||
    parsed.hash
  ) {
    return { ok: false, error: "OAuth callback did not match the allowlisted app redirect URI." };
  }
  const returnedState = parsed.searchParams.get("state") ?? "";
  if (!returnedState || !constantTimeEqual(returnedState, expectedState)) {
    return { ok: false, error: "OAuth state mismatch. Please try signing in again." };
  }
  const errParam = parsed.searchParams.get("error");
  if (errParam) {
    return { ok: false, error: sanitizeMobileAuthError(errParam, "Sign-in was declined.") };
  }
  // auth.trygoat.ai's direct handoff returns `?state=&handoff=`; `code`/`handoff_code` stay accepted.
  const code = (
    parsed.searchParams.get("handoff") ??
    parsed.searchParams.get("code") ??
    parsed.searchParams.get("handoff_code") ??
    ""
  ).trim();
  if (!code) {
    return { ok: false, error: "OAuth callback did not include an authorization code." };
  }
  return { ok: true, code, state: returnedState };
}

/**
 * Android has no browser that can open the sign-in page (Chrome and every other HTTPS handler turned off): Expo
 * rejects `openBrowserAsync` with its NoMatchingActivityException (#5608).
 */
export function isNoBrowserAvailableError(err: unknown): boolean {
  const code =
    typeof err === "object" && err !== null ? (err as { readonly code?: unknown }).code : undefined;
  if (code === "ERR_NO_MATCHING_ACTIVITY") return true;
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : "";
  return /no matching browser activity found/i.test(message);
}

/**
 * Whether a link is this attempt's OAuth return: the redirect URI's scheme, host and path, carrying `expectedState`
 * (constant-time). A link for any other attempt, or from anywhere else, is not. It proves nothing else:
 * parseMobileOAuthCallback still verifies the whole callback before anything is redeemed.
 */
export function isMobileOAuthCallbackLink(
  url: string,
  redirectUri: string,
  expectedState: string,
): boolean {
  try {
    const parsed = new URL(url);
    const expected = new URL(redirectUri);
    const state = parsed.searchParams.get("state") ?? "";
    return (
      parsed.protocol.toLowerCase() === expected.protocol.toLowerCase() &&
      parsed.hostname.toLowerCase() === expected.hostname.toLowerCase() &&
      parsed.pathname === expected.pathname &&
      state.length > 0 &&
      constantTimeEqual(state, expectedState)
    );
  } catch {
    return false;
  }
}

/**
 * Opens the system authentication browser (`ASWebAuthenticationSession` on iOS, Chrome Custom Tabs
 * on Android). Embedded WebViews are never used.
 */
export async function openSystemAuthBrowser(
  authUrl: string,
  redirectUri: string,
  openFn?: typeof WebBrowser.openAuthSessionAsync,
): Promise<WebBrowser.WebBrowserAuthSessionResult> {
  if (!isAllowedMobileOAuthRedirectUri(redirectUri)) {
    throw new Error("Redirect URI is not in the GOAT mobile allowlist.");
  }
  const parsedAuth = new URL(authUrl);
  const host = parsedAuth.hostname.toLowerCase();
  const isLoopback = host === "127.0.0.1" || host === "localhost" || host === "[::1]";
  if (parsedAuth.protocol !== "https:" && !(parsedAuth.protocol === "http:" && isLoopback)) {
    throw new Error("Authentication URL must use HTTPS.");
  }
  const open = openFn ?? (await loadWebBrowser()).openAuthSessionAsync;
  return open(authUrl, redirectUri, {
    preferEphemeralSession: false,
    showInRecents: false,
  });
}

/**
 * Starts a canonical Ed25519-signed Pen device login flow (`POST /v1/device/start` with
 * `StartMessage` proof via the Rust Pen transport) bound to this phone's identity key.
 */
export async function startSignedMobileDeviceLogin(params: {
  readonly noiseKey: string;
  readonly loginUrl?: string;
  readonly provider: MobileOAuthProvider;
  readonly deviceName: string;
  readonly timeoutMs?: number;
  readonly nativeStart?: (opts: {
    noiseKey: string;
    loginUrl?: string;
    provider: MobileOAuthProvider;
    deviceName: string;
    timeoutMs?: number;
  }) => Promise<{
    provider: MobileOAuthProvider;
    deviceCode: string;
    userCode: string;
    verificationUri: string;
    expiresInSec: number;
    intervalSec: number;
  }>;
}): Promise<MobileDeviceLoginStart> {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  const startFn =
    params.nativeStart ?? penPairingServices().startMobileDeviceLogin;
  const started = await startFn({
    noiseKey: params.noiseKey,
    loginUrl: base,
    provider: params.provider,
    deviceName: params.deviceName,
    timeoutMs: params.timeoutMs ?? 15000,
  });
  return {
    provider: started.provider === "github" ? "github" : "google",
    deviceCode: started.deviceCode,
    userCode: started.userCode,
    verificationUri: started.verificationUri,
    expiresAtMs: Date.now() + Math.max(60, started.expiresInSec) * 1000,
    intervalSec: Math.max(2, Math.min(30, started.intervalSec)),
  };
}

export type MobileDeviceTokenPollOutcome =
  | { readonly pending: true; readonly slowDown: boolean }
  | { readonly pending: false; readonly payload: MobileDeviceTokenPayload };

/**
 * Polls `POST /v1/device/token` once with canonical Ed25519 `PollMessage` proof via the Rust Pen transport,
 * verifying the assertion signature + key binding + account match and surfacing RFC 8628 `slowDown`.
 */
export async function pollSignedMobileDeviceTokenOnce(params: {
  readonly noiseKey: string;
  readonly loginUrl?: string;
  readonly deviceCode: string;
  readonly timeoutMs?: number;
  readonly nativePoll?: (opts: {
    noiseKey: string;
    loginUrl?: string;
    deviceCode: string;
    timeoutMs?: number;
  }) => Promise<{
    pending: boolean;
    slowDown?: boolean;
    accountId?: string;
    sub?: string;
    email?: string;
    provider?: MobileOAuthProvider;
    assertionJson?: string;
    entitlement?: string;
    meshId?: string;
    members?: readonly MobileAccountMeshMember[];
  }>;
}): Promise<MobileDeviceTokenPollOutcome> {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  const pollFn =
    params.nativePoll ?? penPairingServices().pollMobileDeviceToken;
  const res = await pollFn({
    noiseKey: params.noiseKey,
    loginUrl: base,
    deviceCode: params.deviceCode,
    timeoutMs: params.timeoutMs ?? 15000,
  });
  if (res.pending) {
    return { pending: true, slowDown: Boolean(res.slowDown) };
  }
  if (!res.accountId || !res.assertionJson) {
    throw new Error("Sign-in response did not contain a valid verified assertion.");
  }
  return {
    pending: false,
    payload: {
      accountId: res.accountId,
      sub: res.sub ?? res.accountId,
      email: res.email ?? "",
      provider: res.provider === "github" ? "github" : "google",
      assertionJson: res.assertionJson,
      ...(res.entitlement ? { entitlement: res.entitlement } : {}),
      ...(res.meshId ? { meshId: res.meshId } : {}),
      members: res.members ?? [],
    },
  };
}
