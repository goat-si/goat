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
import { APP_SCHEMES, PRODUCTION_SCHEME } from "@goat/shared/mobileAppIdentity";

export const DEFAULT_MOBILE_LOGIN_URL = "https://auth.trygoat.ai";
export const ALLOWED_MOBILE_OAUTH_SCHEMES: ReadonlyArray<string> = APP_SCHEMES;
const OAUTH_CALLBACK_HOST = "oauth";
const OAUTH_CALLBACK_PATH = "/callback";

export type MobileOAuthProvider = "google" | "github";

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
  readonly provider: MobileOAuthProvider;
  readonly assertionJson: string;
  readonly entitlement?: string;
  readonly meshId?: string;
  readonly members: readonly MobileAccountMeshMember[];
}

export type FetchLike = typeof fetch;

function bytesToBase64Url(bytes: Uint8Array): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  let out = "";
  let i = 0;
  for (; i + 2 < bytes.length; i += 3) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8) | bytes[i + 2]!;
    out +=
      alphabet[(n >> 18) & 63]! +
      alphabet[(n >> 12) & 63]! +
      alphabet[(n >> 6) & 63]! +
      alphabet[n & 63]!;
  }
  const rem = bytes.length - i;
  if (rem === 1) {
    const n = bytes[i]! << 16;
    out += alphabet[(n >> 18) & 63]! + alphabet[(n >> 12) & 63]!;
  } else if (rem === 2) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8);
    out += alphabet[(n >> 18) & 63]! + alphabet[(n >> 12) & 63]! + alphabet[(n >> 6) & 63]!;
  }
  return out;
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

/** Redacts JWTs, Bearer tokens, and long opaque secrets from errors before showing them in UI. */
export function sanitizeMobileAuthError(raw: unknown, fallback = "Sign-in could not be completed."): string {
  const msg = raw instanceof Error ? raw.message : typeof raw === "string" ? raw : "";
  const cleaned = msg
    .replace(/eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*/g, "[redacted-jwt]")
    .replace(/Bearer\s+[A-Za-z0-9._~+/-]+=*/gi, "Bearer [redacted]")
    .replace(/(?:device_code|code_verifier|assertion|room_key|roomKey|token)=[^\s&"']+/gi, "[redacted]")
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

/** Generates a fresh RFC 7636 PKCE `S256` verifier/challenge pair and 192-bit CSPRNG `state`. */
export async function createMobilePkceSession(deps?: {
  readonly getRandomBytes?: (byteCount: number) => Uint8Array;
  readonly sha256Hex?: (input: string) => Promise<string>;
}): Promise<PkceSession> {
  let rand = deps?.getRandomBytes;
  let sha256 = deps?.sha256Hex;
  if (!rand || !sha256) {
    const Crypto = await import("expo-crypto");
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

/** Builds a direct PKCE `S256` authorization URL for the system browser. */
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
  url.searchParams.set("redirect_uri", params.redirectUri);
  url.searchParams.set("code_challenge", params.pkce.codeChallenge);
  url.searchParams.set("code_challenge_method", params.pkce.codeChallengeMethod);
  url.searchParams.set("state", params.pkce.state);
  if (params.userCode) {
    url.searchParams.set("code", params.userCode);
  }
  return url.toString();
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
    parsed.pathname !== expected.pathname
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
  const code = (parsed.searchParams.get("code") ?? parsed.searchParams.get("handoff_code") ?? "").trim();
  if (!code) {
    return { ok: false, error: "OAuth callback did not include an authorization code." };
  }
  return { ok: true, code, state: returnedState };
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
  const open = openFn ?? (await import("expo-web-browser")).openAuthSessionAsync;
  return open(authUrl, redirectUri, {
    preferEphemeralSession: false,
    showInRecents: false,
  });
}

/** Starts a Pen 2 device-code login flow bound to this phone's Noise + Ed25519 public keys. */
export async function startMobileDeviceLogin(params: {
  readonly loginUrl?: string;
  readonly provider: MobileOAuthProvider;
  readonly signPub: string;
  readonly noisePub: string;
  readonly fetchImpl?: FetchLike;
}): Promise<MobileDeviceLoginStart> {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  const doFetch = params.fetchImpl ?? globalThis.fetch;
  const res = await doFetch(`${base}/v1/device/start`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      provider: params.provider,
      signPub: params.signPub,
      noisePub: params.noisePub,
    }),
  });
  if (!res.ok) {
    const body = await res.text().catch(() => "");
    throw new Error(sanitizeMobileAuthError(body, `Could not start sign-in (HTTP ${res.status}).`));
  }
  const raw = (await res.json()) as Record<string, unknown>;
  const deviceCode = typeof raw.device_code === "string" ? raw.device_code : typeof raw.deviceCode === "string" ? raw.deviceCode : "";
  const userCode = typeof raw.user_code === "string" ? raw.user_code : typeof raw.userCode === "string" ? raw.userCode : "";
  const verificationUri =
    typeof raw.verification_uri_complete === "string"
      ? raw.verification_uri_complete
      : typeof raw.verification_uri === "string"
        ? raw.verification_uri
        : typeof raw.verificationUri === "string"
          ? raw.verificationUri
          : "";
  if (!deviceCode || !userCode || !verificationUri) {
    throw new Error("Incomplete sign-in response from authentication service.");
  }
  const expiresIn = typeof raw.expires_in === "number" && raw.expires_in > 0 ? raw.expires_in : 600;
  const interval = typeof raw.interval === "number" && raw.interval >= 2 ? Math.min(raw.interval, 30) : 5;
  return {
    provider: params.provider,
    deviceCode,
    userCode,
    verificationUri,
    expiresAtMs: Date.now() + expiresIn * 1000,
    intervalSec: interval,
  };
}

/** Polls `/v1/device/token` once; returns `null` while authorization is still pending. */
export async function pollMobileDeviceTokenOnce(params: {
  readonly loginUrl?: string;
  readonly deviceCode: string;
  readonly signPub: string;
  readonly noisePub: string;
  readonly fetchImpl?: FetchLike;
}): Promise<MobileDeviceTokenPayload | null> {
  const base = sanitizeLoginBaseUrl(params.loginUrl);
  const doFetch = params.fetchImpl ?? globalThis.fetch;
  const res = await doFetch(`${base}/v1/device/token`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      device_code: params.deviceCode,
      signPub: params.signPub,
      noisePub: params.noisePub,
    }),
  });
  if (res.status === 202 || res.status === 428) {
    return null;
  }
  const rawText = await res.text().catch(() => "");
  let raw: Record<string, unknown> = {};
  try {
    raw = rawText ? (JSON.parse(rawText) as Record<string, unknown>) : {};
  } catch {
    if (!res.ok) {
      throw new Error(sanitizeMobileAuthError(rawText, `Sign-in failed (HTTP ${res.status}).`));
    }
  }
  if (!res.ok) {
    const errCode = typeof raw.error === "string" ? raw.error : "";
    if (errCode === "authorization_pending" || errCode === "slow_down" || errCode === "pending") {
      return null;
    }
    throw new Error(sanitizeMobileAuthError(raw.message ?? errCode, `Sign-in failed (HTTP ${res.status}).`));
  }
  const account = (raw.account ?? {}) as Record<string, unknown>;
  const mesh = (raw.mesh ?? null) as Record<string, unknown> | null;
  const assertionVal = raw.assertion;
  const assertionJson =
    typeof assertionVal === "string"
      ? assertionVal
      : assertionVal && typeof assertionVal === "object"
        ? JSON.stringify(assertionVal)
        : "";
  const accountId = typeof account.accountId === "string" ? account.accountId : typeof account.sub === "string" ? account.sub : "";
  const sub = typeof account.sub === "string" ? account.sub : accountId;
  const email = typeof account.email === "string" ? account.email : "";
  if (!accountId || !assertionJson) {
    throw new Error("Sign-in response did not contain a valid account assertion.");
  }
  const rawMembers = Array.isArray(mesh?.members) ? mesh.members : [];
  const members: MobileAccountMeshMember[] = [];
  for (const item of rawMembers) {
    if (!item || typeof item !== "object") continue;
    const m = item as Record<string, unknown>;
    const nodeId = typeof m.nodeId === "string" ? m.nodeId : "";
    const noisePub = typeof m.noisePub === "string" ? m.noisePub : "";
    const name = typeof m.name === "string" && m.name.trim() ? m.name.trim() : nodeId;
    const relays = Array.isArray(m.relays)
      ? m.relays.filter((r): r is string => typeof r === "string" && r.trim().length > 0)
      : [];
    const direct = Array.isArray(m.direct)
      ? m.direct.filter((d): d is string => typeof d === "string" && d.trim().length > 0)
      : undefined;
    if (nodeId && noisePub) {
      members.push({ nodeId, name, noisePub, relays, ...(direct && direct.length > 0 ? { direct } : {}) });
    }
  }
  return {
    accountId,
    sub,
    email,
    provider: account.provider === "github" ? "github" : "google",
    assertionJson,
    ...(typeof raw.entitlement === "string" && raw.entitlement.trim() ? { entitlement: raw.entitlement.trim() } : {}),
    ...(typeof mesh?.meshId === "string" && mesh.meshId.trim() ? { meshId: mesh.meshId.trim() } : {}),
    members,
  };
}
