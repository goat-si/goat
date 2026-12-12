import { sha256 } from "@noble/hashes/sha2.js";

/** In-app-only URI scheme for QR approval payloads (never registered as an OS deep link). */
export const QR_APPROVE_SCHEME = "goat2-approve:";
export const QR_APPROVE_MESH_PATH = "mesh/v1";
export const QR_APPROVE_WEB_PATH = "web/v1";

export const MESH_JOIN_QR_MIN_TTL_SEC = 60;
export const MESH_JOIN_QR_MAX_TTL_SEC = 120;
export const MESH_JOIN_QR_DEFAULT_TTL_SEC = 90;
export const MESH_JOIN_QR_MAX_PARSE_TTL_SEC = 125;

export const TEMP_WEB_QR_MIN_TTL_SEC = 1;
export const TEMP_WEB_QR_MAX_TTL_SEC = 60;
export const TEMP_WEB_QR_DEFAULT_TTL_SEC = 60;
export const TEMP_WEB_QR_MAX_PARSE_TTL_SEC = 65;

export const TEMP_WEB_SESSION_SCOPE = "temporary_web_session";

export const TEMP_WEB_ALLOWED_ORIGINS = [
  "https://app.trygoat.ai",
  "https://nightly.app.trygoat.ai",
] as const;

const TEMP_WEB_ALLOWED_ORIGIN_SET: ReadonlySet<string> = new Set(TEMP_WEB_ALLOWED_ORIGINS);

const PHONE_BIND_PAIR_V1_PREFIX = "goat2-phone-bind-pair/v1\x00";
const PHONE_BIND_SESSION_V1_PREFIX = "goat2-phone-bind-session/v1\x00";
const MESH_JOIN_APPROVE_V1_PREFIX = "goat2-qr-mesh-join/v1\x00";
const TEMP_WEB_GRANT_V1_PREFIX = "goat2-temp-web-grant/v1\x00";

const BASE64URL_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE64URL_22_PATTERN = /^[A-Za-z0-9_-]{22}$/;
const BASE64URL_43_PATTERN = /^[A-Za-z0-9_-]{43}$/;
const BASE64URL_12_TO_64_PATTERN = /^[A-Za-z0-9_-]{12,64}$/;
const SAFE_ID_PATTERN = /^[A-Za-z0-9._-]{1,128}$/;
const UNSIGNED_INT_PATTERN = /^(?:0|[1-9][0-9]*)$/;
const WHITESPACE_OR_CONTROL_PATTERN = /[\s\u0000-\u001f\u007f]/;
const LOOPBACK_ORIGIN_PATTERN =
  /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::([1-9][0-9]{0,4}))?$/;

const EXTERNAL_APPROVAL_DEEP_LINK_PATTERN =
  /^goat2[a-z0-9+.-]*:\/\/+(?:[^/?#]*\/--\/)?(?:approve|mesh-join|web-login)/i;

const FORBIDDEN_SECRET_PARAM_KEYS: ReadonlySet<string> = new Set([
  "token",
  "jwt",
  "assertion",
  "secret",
  "psk",
  "roomkey",
  "verifycode",
  "code",
  "numbermatch",
  "oauthtoken",
  "privatekey",
  "signseed",
  "seed",
  "password",
  "passcode",
  "otp",
  "pin",
]);

const MESH_QR_ALLOWED_KEYS: ReadonlySet<string> = new Set(["c", "p", "m", "a", "r", "e"]);
const WEB_QR_ALLOWED_KEYS: ReadonlySet<string> = new Set(["s", "n", "p", "o", "e"]);

const utf8Encoder = new TextEncoder();

export interface TempWebOriginOptions {
  readonly allowLoopbackForTests?: boolean | undefined;
}

export type TempWebOriginValidationResult =
  | { readonly ok: true; readonly origin: string }
  | { readonly ok: false; readonly reason: string };

export interface BuildMeshJoinQrUriInput {
  readonly joinChallenge: string;
  readonly newDevicePubKeyHash: string;
  readonly targetMeshId: string;
  readonly approverNodeId: string;
  readonly requestId: string;
  readonly expSec?: number | undefined;
  readonly nowMs?: number | undefined;
  readonly ttlSec?: number | undefined;
}

export interface MeshJoinQrPayload {
  readonly kind: "mesh_join";
  readonly joinChallenge: string;
  readonly newDevicePubKeyHash: string;
  readonly targetMeshId: string;
  readonly approverNodeId: string;
  readonly requestId: string;
  readonly expSec: number;
  readonly raw: string;
}

export type ParseMeshJoinQrResult =
  | { readonly ok: true; readonly payload: MeshJoinQrPayload }
  | {
      readonly ok: false;
      readonly kind: "expired" | "invalid";
      readonly reason: string;
      readonly expSec?: number;
    };

export interface BuildTempWebQrUriInput {
  readonly qrSessionId: string;
  readonly nonce: string;
  readonly webPubKeyHash: string;
  readonly origin: string;
  readonly expSec?: number | undefined;
  readonly nowMs?: number | undefined;
  readonly ttlSec?: number | undefined;
  readonly allowLoopbackForTests?: boolean | undefined;
}

export interface TempWebQrPayload {
  readonly kind: "temp_web";
  readonly qrSessionId: string;
  readonly nonce: string;
  readonly webPubKeyHash: string;
  readonly origin: string;
  readonly expSec: number;
  readonly raw: string;
}

export type ParseTempWebQrResult =
  | { readonly ok: true; readonly payload: TempWebQrPayload }
  | {
      readonly ok: false;
      readonly kind: "expired" | "invalid";
      readonly reason: string;
      readonly expSec?: number;
    };

export type ClassifiedApproveQrPayload =
  | { readonly kind: "mesh_join"; readonly payload: MeshJoinQrPayload }
  | { readonly kind: "temp_web"; readonly payload: TempWebQrPayload }
  | {
      readonly kind: "expired";
      readonly target: "mesh_join" | "temp_web";
      readonly expSec: number;
      readonly reason: string;
    }
  | { readonly kind: "invalid"; readonly reason: string };

export interface MeshJoinApproveV1TranscriptParams {
  readonly meshId: string;
  readonly accountId: string;
  readonly approverNodeId: string;
  readonly requestId: string;
  readonly joinChallenge: string;
  readonly qrExpiresAtMs: number;
  readonly newDeviceSignPub: Uint8Array;
  readonly newDeviceNoisePub: Uint8Array;
  readonly hostFingerprint: string;
  readonly verifyCode: string;
  readonly approverPhoneId: string;
  readonly approverSignPub: Uint8Array;
  readonly approvedAtMs: number;
}

export interface TempWebGrantV1TranscriptParams {
  readonly accountId: string;
  readonly meshId: string;
  readonly targetNodeId: string;
  readonly grantId: string;
  readonly sessionId: string;
  readonly nonce: string;
  readonly origin: string;
  readonly webSignPub: Uint8Array;
  readonly webNoisePub: Uint8Array;
  readonly scope?: typeof TEMP_WEB_SESSION_SCOPE;
  readonly issuedAtMs: number;
  readonly expiresAtMs: number;
  readonly idleTimeoutMs: number;
  readonly approverPhoneId: string;
  readonly approverSignPub: Uint8Array;
}

function normalizeParamKey(key: string): string {
  return key.toLowerCase().replace(/[_-]/g, "");
}

function assertNoForbiddenInputKeys(input: object): void {
  for (const key of Object.keys(input)) {
    if (FORBIDDEN_SECRET_PARAM_KEYS.has(normalizeParamKey(key))) {
      throw new Error(`Forbidden secret or verification parameter "${key}" cannot appear in QR input`);
    }
  }
}

function requireValidNowSec(nowMs: number): number {
  if (typeof nowMs !== "number" || !Number.isFinite(nowMs) || nowMs < 0) {
    throw new RangeError("nowMs must be a non-negative finite number");
  }
  return Math.floor(nowMs / 1000);
}

function resolveBuildExpSec(
  input: {
    readonly expSec?: number | undefined;
    readonly nowMs?: number | undefined;
    readonly ttlSec?: number | undefined;
  },
  minTtlSec: number,
  maxTtlSec: number,
  defaultTtlSec: number,
): number {
  const nowSec = requireValidNowSec(input.nowMs ?? Date.now());
  if (input.expSec !== undefined) {
    if (
      typeof input.expSec !== "number" ||
      !Number.isSafeInteger(input.expSec) ||
      input.expSec <= 0
    ) {
      throw new RangeError("expSec must be a positive safe integer");
    }
    const ttl = input.expSec - nowSec;
    if (ttl < minTtlSec || ttl > maxTtlSec) {
      throw new RangeError(
        `QR TTL must be within ${minTtlSec}..=${maxTtlSec}s (got ${ttl}s)`,
      );
    }
    if (input.ttlSec !== undefined && input.ttlSec !== ttl) {
      throw new RangeError("ttlSec does not match expSec - floor(nowMs / 1000)");
    }
    return input.expSec;
  }

  const ttl = input.ttlSec ?? defaultTtlSec;
  if (typeof ttl !== "number" || !Number.isSafeInteger(ttl) || ttl < minTtlSec || ttl > maxTtlSec) {
    throw new RangeError(`QR TTL must be an integer within ${minTtlSec}..=${maxTtlSec}s`);
  }
  return nowSec + ttl;
}

function splitApproveUri(
  raw: string,
  expectedPath: string,
):
  | { readonly ok: true; readonly trimmed: string; readonly params: ReadonlyMap<string, string> }
  | { readonly ok: false; readonly reason: string } {
  if (typeof raw !== "string") {
    return { ok: false, reason: "QR payload must be a string" };
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: false, reason: "QR payload is empty" };
  }
  if (WHITESPACE_OR_CONTROL_PATTERN.test(trimmed)) {
    return { ok: false, reason: "QR URI must not contain whitespace or control characters" };
  }
  if (trimmed.includes("#")) {
    return { ok: false, reason: "QR URI must not contain a fragment" };
  }

  const colonIdx = trimmed.indexOf(":");
  if (colonIdx <= 0) {
    return { ok: false, reason: "QR URI is missing scheme" };
  }
  const scheme = trimmed.slice(0, colonIdx + 1).toLowerCase();
  if (scheme !== QR_APPROVE_SCHEME) {
    return { ok: false, reason: `QR URI scheme must be ${QR_APPROVE_SCHEME}` };
  }

  const rest = trimmed.slice(colonIdx + 1);
  if (rest.startsWith("//")) {
    return { ok: false, reason: "QR URI must use opaque path without // authority" };
  }

  const queryIdx = rest.indexOf("?");
  if (queryIdx < 0) {
    return { ok: false, reason: "QR URI is missing query parameters" };
  }

  const path = rest.slice(0, queryIdx);
  if (path !== expectedPath) {
    return { ok: false, reason: `Unexpected QR URI path "${path}"` };
  }

  const query = rest.slice(queryIdx + 1);
  if (query.length === 0) {
    return { ok: false, reason: "QR URI query string is empty" };
  }

  const params = new Map<string, string>();
  const segments = query.split("&");
  for (const segment of segments) {
    if (segment.length === 0) {
      return { ok: false, reason: "QR URI contains an empty query segment" };
    }
    const eqIdx = segment.indexOf("=");
    if (eqIdx <= 0) {
      return { ok: false, reason: "QR URI contains a malformed query parameter" };
    }
    const rawKey = segment.slice(0, eqIdx);
    const rawVal = segment.slice(eqIdx + 1);
    if (rawKey.includes("+") || rawVal.includes("+")) {
      return { ok: false, reason: "QR URI must not contain unencoded '+' characters" };
    }

    let key: string;
    let val: string;
    try {
      key = decodeURIComponent(rawKey);
      val = decodeURIComponent(rawVal);
    } catch {
      return { ok: false, reason: "QR URI contains invalid percent-encoding" };
    }

    if (FORBIDDEN_SECRET_PARAM_KEYS.has(normalizeParamKey(key))) {
      return {
        ok: false,
        reason: `Forbidden secret or verification parameter "${key}" is not allowed in QR`,
      };
    }
    if (params.has(key)) {
      return { ok: false, reason: `Duplicate query parameter "${key}"` };
    }
    params.set(key, val);
  }

  return { ok: true, trimmed, params };
}

function validateAllowedAndRequiredKeys(
  params: ReadonlyMap<string, string>,
  allowedKeys: ReadonlySet<string>,
): string | null {
  for (const key of params.keys()) {
    if (!allowedKeys.has(key)) {
      return `Unexpected query parameter "${key}"`;
    }
  }
  for (const requiredKey of allowedKeys) {
    if (!params.has(requiredKey)) {
      return `Missing required query parameter "${requiredKey}"`;
    }
  }
  return null;
}

function parseExpSeconds(rawExp: string | undefined): number | null {
  if (rawExp === undefined || !UNSIGNED_INT_PATTERN.test(rawExp)) {
    return null;
  }
  const expSec = Number(rawExp);
  if (!Number.isSafeInteger(expSec) || expSec <= 0) {
    return null;
  }
  return expSec;
}

/**
 * Returns `true` for any `goat2-approve:*` URI or external `goat2*://approve*`,
 * `goat2*://mesh-join*`, `goat2*://web-login*` deep link so OS deep-link handlers
 * (`appLinking.ts`) fail closed against Quishing attempts.
 */
export function isBlockedExternalApprovalDeepLink(raw: string): boolean {
  if (typeof raw !== "string") {
    return false;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return false;
  }
  const lower = trimmed.toLowerCase();
  if (lower.startsWith(QR_APPROVE_SCHEME)) {
    return true;
  }
  return EXTERNAL_APPROVAL_DEEP_LINK_PATTERN.test(trimmed);
}

/**
 * Enforces the strict HTTPS origin allowlist for temporary web QR login.
 * Rejects `http://`, `javascript:`, lookalikes (`https://app.trygoat.ai.evil.com`),
 * paths, queries, fragments, and userinfo.
 */
export function validateTempWebOrigin(
  origin: string,
  opts?: TempWebOriginOptions,
): TempWebOriginValidationResult {
  if (typeof origin !== "string" || origin.length === 0) {
    return { ok: false, reason: "Origin must be a non-empty string" };
  }
  if (WHITESPACE_OR_CONTROL_PATTERN.test(origin)) {
    return { ok: false, reason: "Origin must not contain whitespace or control characters" };
  }
  if (
    origin.includes("@") ||
    origin.includes("?") ||
    origin.includes("#") ||
    origin.includes("\\")
  ) {
    return { ok: false, reason: "Origin must not contain userinfo, query, fragment, or backslash" };
  }

  if (TEMP_WEB_ALLOWED_ORIGIN_SET.has(origin)) {
    return { ok: true, origin };
  }

  if (opts?.allowLoopbackForTests === true) {
    const loopbackMatch = LOOPBACK_ORIGIN_PATTERN.exec(origin);
    if (loopbackMatch !== null) {
      const portText = loopbackMatch[1];
      if (portText !== undefined) {
        const port = Number(portText);
        if (!Number.isSafeInteger(port) || port < 1 || port > 65535) {
          return { ok: false, reason: "Loopback origin port must be within 1..=65535" };
        }
      }
      return { ok: true, origin };
    }
  }

  return { ok: false, reason: `Origin "${origin}" is not in the allowed HTTPS origin allowlist` };
}

export function isAllowedTempWebOrigin(origin: string, opts?: TempWebOriginOptions): boolean {
  return validateTempWebOrigin(origin, opts).ok;
}

/**
 * Builds a canonical Scenario 1 (Permanent Mesh Join) QR URI:
 * `goat2-approve:mesh/v1?c=<joinChallenge>&p=<newDevicePubKeyHash>&m=<targetMeshId>&a=<approverNodeId>&r=<requestId>&e=<expSec>`
 */
export function buildMeshJoinQrUri(input: BuildMeshJoinQrUriInput): string {
  assertNoForbiddenInputKeys(input);

  if (!BASE64URL_22_PATTERN.test(input.joinChallenge)) {
    throw new Error("joinChallenge must be a 22-character unpadded base64url string");
  }
  if (!BASE64URL_43_PATTERN.test(input.newDevicePubKeyHash)) {
    throw new Error("newDevicePubKeyHash must be a 43-character unpadded base64url SHA-256");
  }
  if (!SAFE_ID_PATTERN.test(input.targetMeshId)) {
    throw new Error("targetMeshId must be a valid non-empty ASCII identifier");
  }
  if (!SAFE_ID_PATTERN.test(input.approverNodeId)) {
    throw new Error("approverNodeId must be a valid non-empty ASCII identifier");
  }
  if (!BASE64URL_12_TO_64_PATTERN.test(input.requestId)) {
    throw new Error("requestId must be a 12..=64-character unpadded base64url string");
  }

  const expSec = resolveBuildExpSec(
    input,
    MESH_JOIN_QR_MIN_TTL_SEC,
    MESH_JOIN_QR_MAX_TTL_SEC,
    MESH_JOIN_QR_DEFAULT_TTL_SEC,
  );

  return (
    `${QR_APPROVE_SCHEME}${QR_APPROVE_MESH_PATH}` +
    `?c=${input.joinChallenge}` +
    `&p=${input.newDevicePubKeyHash}` +
    `&m=${encodeURIComponent(input.targetMeshId)}` +
    `&a=${encodeURIComponent(input.approverNodeId)}` +
    `&r=${input.requestId}` +
    `&e=${expSec}`
  );
}

export function parseMeshJoinQrUri(
  raw: string,
  nowMs: number = Date.now(),
): ParseMeshJoinQrResult {
  let nowSec: number;
  try {
    nowSec = requireValidNowSec(nowMs);
  } catch (err) {
    return {
      ok: false,
      kind: "invalid",
      reason: err instanceof Error ? err.message : "Invalid timestamp",
    };
  }

  const split = splitApproveUri(raw, QR_APPROVE_MESH_PATH);
  if (!split.ok) {
    return { ok: false, kind: "invalid", reason: split.reason };
  }

  const keyError = validateAllowedAndRequiredKeys(split.params, MESH_QR_ALLOWED_KEYS);
  if (keyError !== null) {
    return { ok: false, kind: "invalid", reason: keyError };
  }

  const joinChallenge = split.params.get("c");
  const newDevicePubKeyHash = split.params.get("p");
  const targetMeshId = split.params.get("m");
  const approverNodeId = split.params.get("a");
  const requestId = split.params.get("r");
  const rawExp = split.params.get("e");

  if (joinChallenge === undefined || !BASE64URL_22_PATTERN.test(joinChallenge)) {
    return { ok: false, kind: "invalid", reason: "Invalid joinChallenge (c) format" };
  }
  if (newDevicePubKeyHash === undefined || !BASE64URL_43_PATTERN.test(newDevicePubKeyHash)) {
    return { ok: false, kind: "invalid", reason: "Invalid newDevicePubKeyHash (p) format" };
  }
  if (targetMeshId === undefined || !SAFE_ID_PATTERN.test(targetMeshId)) {
    return { ok: false, kind: "invalid", reason: "Invalid targetMeshId (m) format" };
  }
  if (approverNodeId === undefined || !SAFE_ID_PATTERN.test(approverNodeId)) {
    return { ok: false, kind: "invalid", reason: "Invalid approverNodeId (a) format" };
  }
  if (requestId === undefined || !BASE64URL_12_TO_64_PATTERN.test(requestId)) {
    return { ok: false, kind: "invalid", reason: "Invalid requestId (r) format" };
  }

  const expSec = parseExpSeconds(rawExp);
  if (expSec === null) {
    return { ok: false, kind: "invalid", reason: "Invalid expiry (e) timestamp" };
  }
  if (nowSec >= expSec) {
    return {
      ok: false,
      kind: "expired",
      reason: "Mesh-join QR code has expired",
      expSec,
    };
  }
  if (expSec - nowSec > MESH_JOIN_QR_MAX_PARSE_TTL_SEC) {
    return {
      ok: false,
      kind: "invalid",
      reason: `Mesh-join QR expiry exceeds maximum ${MESH_JOIN_QR_MAX_PARSE_TTL_SEC}s window`,
    };
  }

  return {
    ok: true,
    payload: {
      kind: "mesh_join",
      joinChallenge,
      newDevicePubKeyHash,
      targetMeshId,
      approverNodeId,
      requestId,
      expSec,
      raw: split.trimmed,
    },
  };
}

/**
 * Builds a canonical Scenario 2 (Ephemeral Temporary Web Login) QR URI:
 * `goat2-approve:web/v1?s=<qrSessionId>&n=<nonce>&p=<webPubKeyHash>&o=<encodedOrigin>&e=<expSec>`
 */
export function buildTempWebQrUri(input: BuildTempWebQrUriInput): string {
  assertNoForbiddenInputKeys(input);

  if (!BASE64URL_12_TO_64_PATTERN.test(input.qrSessionId)) {
    throw new Error("qrSessionId must be a 12..=64-character unpadded base64url string");
  }
  if (!BASE64URL_22_PATTERN.test(input.nonce)) {
    throw new Error("nonce must be a 22-character unpadded base64url string");
  }
  if (!BASE64URL_43_PATTERN.test(input.webPubKeyHash)) {
    throw new Error("webPubKeyHash must be a 43-character unpadded base64url SHA-256");
  }

  const originCheck = validateTempWebOrigin(
    input.origin,
    input.allowLoopbackForTests === true ? { allowLoopbackForTests: true } : undefined,
  );
  if (!originCheck.ok) {
    throw new Error(originCheck.reason);
  }

  const expSec = resolveBuildExpSec(
    input,
    TEMP_WEB_QR_MIN_TTL_SEC,
    TEMP_WEB_QR_MAX_TTL_SEC,
    TEMP_WEB_QR_DEFAULT_TTL_SEC,
  );

  return (
    `${QR_APPROVE_SCHEME}${QR_APPROVE_WEB_PATH}` +
    `?s=${input.qrSessionId}` +
    `&n=${input.nonce}` +
    `&p=${input.webPubKeyHash}` +
    `&o=${encodeURIComponent(originCheck.origin)}` +
    `&e=${expSec}`
  );
}

export function parseTempWebQrUri(
  raw: string,
  nowMs: number = Date.now(),
  opts?: TempWebOriginOptions,
): ParseTempWebQrResult {
  let nowSec: number;
  try {
    nowSec = requireValidNowSec(nowMs);
  } catch (err) {
    return {
      ok: false,
      kind: "invalid",
      reason: err instanceof Error ? err.message : "Invalid timestamp",
    };
  }

  const split = splitApproveUri(raw, QR_APPROVE_WEB_PATH);
  if (!split.ok) {
    return { ok: false, kind: "invalid", reason: split.reason };
  }

  const keyError = validateAllowedAndRequiredKeys(split.params, WEB_QR_ALLOWED_KEYS);
  if (keyError !== null) {
    return { ok: false, kind: "invalid", reason: keyError };
  }

  const qrSessionId = split.params.get("s");
  const nonce = split.params.get("n");
  const webPubKeyHash = split.params.get("p");
  const origin = split.params.get("o");
  const rawExp = split.params.get("e");

  if (qrSessionId === undefined || !BASE64URL_12_TO_64_PATTERN.test(qrSessionId)) {
    return { ok: false, kind: "invalid", reason: "Invalid qrSessionId (s) format" };
  }
  if (nonce === undefined || !BASE64URL_22_PATTERN.test(nonce)) {
    return { ok: false, kind: "invalid", reason: "Invalid nonce (n) format" };
  }
  if (webPubKeyHash === undefined || !BASE64URL_43_PATTERN.test(webPubKeyHash)) {
    return { ok: false, kind: "invalid", reason: "Invalid webPubKeyHash (p) format" };
  }
  if (origin === undefined) {
    return { ok: false, kind: "invalid", reason: "Missing origin (o)" };
  }

  const originCheck = validateTempWebOrigin(origin, opts);
  if (!originCheck.ok) {
    return { ok: false, kind: "invalid", reason: originCheck.reason };
  }

  const expSec = parseExpSeconds(rawExp);
  if (expSec === null) {
    return { ok: false, kind: "invalid", reason: "Invalid expiry (e) timestamp" };
  }
  if (nowSec >= expSec) {
    return {
      ok: false,
      kind: "expired",
      reason: "Temporary web QR code has expired",
      expSec,
    };
  }
  if (expSec - nowSec > TEMP_WEB_QR_MAX_PARSE_TTL_SEC) {
    return {
      ok: false,
      kind: "invalid",
      reason: `Temporary web QR expiry exceeds maximum ${TEMP_WEB_QR_MAX_PARSE_TTL_SEC}s window`,
    };
  }

  return {
    ok: true,
    payload: {
      kind: "temp_web",
      qrSessionId,
      nonce,
      webPubKeyHash,
      origin: originCheck.origin,
      expSec,
      raw: split.trimmed,
    },
  };
}

/**
 * Classifies a scanned QR payload for in-app approval handling.
 * Returns `null` when the payload is not an approval QR / external approval deep link.
 */
export function classifyApproveQrPayload(
  raw: string,
  nowMs: number = Date.now(),
  opts?: TempWebOriginOptions,
): ClassifiedApproveQrPayload | null {
  if (typeof raw !== "string") {
    return null;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }

  const colonIdx = trimmed.indexOf(":");
  const scheme = colonIdx > 0 ? trimmed.slice(0, colonIdx + 1).toLowerCase() : "";
  if (scheme !== QR_APPROVE_SCHEME) {
    if (isBlockedExternalApprovalDeepLink(trimmed)) {
      return {
        kind: "invalid",
        reason: "External deep-link approval URLs are not allowed; scan the in-app QR code",
      };
    }
    return null;
  }

  const rest = trimmed.slice(colonIdx + 1);
  if (rest.startsWith("//")) {
    return { kind: "invalid", reason: "QR URI must use opaque path without // authority" };
  }
  const queryIdx = rest.indexOf("?");
  const path = queryIdx >= 0 ? rest.slice(0, queryIdx) : rest;

  if (path === QR_APPROVE_MESH_PATH) {
    const parsed = parseMeshJoinQrUri(trimmed, nowMs);
    if (parsed.ok) {
      return { kind: "mesh_join", payload: parsed.payload };
    }
    if (parsed.kind === "expired" && parsed.expSec !== undefined) {
      return {
        kind: "expired",
        target: "mesh_join",
        expSec: parsed.expSec,
        reason: parsed.reason,
      };
    }
    return { kind: "invalid", reason: parsed.reason };
  }

  if (path === QR_APPROVE_WEB_PATH) {
    const parsed = parseTempWebQrUri(trimmed, nowMs, opts);
    if (parsed.ok) {
      return { kind: "temp_web", payload: parsed.payload };
    }
    if (parsed.kind === "expired" && parsed.expSec !== undefined) {
      return {
        kind: "expired",
        target: "temp_web",
        expSec: parsed.expSec,
        reason: parsed.reason,
      };
    }
    return { kind: "invalid", reason: parsed.reason };
  }

  return { kind: "invalid", reason: `Unsupported approval QR target "${path}"` };
}

function encodeUint32BE(value: number): Uint8Array {
  if (!Number.isSafeInteger(value) || value < 0 || value > 0xffff_ffff) {
    throw new RangeError(`uint32BE value out of range: ${value}`);
  }
  const out = new Uint8Array(4);
  out[0] = (value >>> 24) & 0xff;
  out[1] = (value >>> 16) & 0xff;
  out[2] = (value >>> 8) & 0xff;
  out[3] = value & 0xff;
  return out;
}

/** Encodes a non-negative safe integer into an 8-byte big-endian Uint8Array. */
export function uint64BE(value: number): Uint8Array {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new RangeError(`uint64BE requires a non-negative safe integer, got ${value}`);
  }
  const hi = Math.floor(value / 0x1_0000_0000);
  const lo = value - hi * 0x1_0000_0000;
  const out = new Uint8Array(8);
  out[0] = (hi >>> 24) & 0xff;
  out[1] = (hi >>> 16) & 0xff;
  out[2] = (hi >>> 8) & 0xff;
  out[3] = hi & 0xff;
  out[4] = (lo >>> 24) & 0xff;
  out[5] = (lo >>> 16) & 0xff;
  out[6] = (lo >>> 8) & 0xff;
  out[7] = lo & 0xff;
  return out;
}

/** Length-prefixed UTF-8 framing: `uint32BE(utf8Bytes.length) || utf8Bytes`. */
export function lp(s: string): Uint8Array {
  if (typeof s !== "string") {
    throw new TypeError("lp expects a string");
  }
  const utf8 = utf8Encoder.encode(s);
  const lenPrefix = encodeUint32BE(utf8.length);
  const out = new Uint8Array(4 + utf8.length);
  out.set(lenPrefix, 0);
  out.set(utf8, 4);
  return out;
}

function requireBytes32(bytes: Uint8Array, label: string): Uint8Array {
  if (!(bytes instanceof Uint8Array) || bytes.length !== 32) {
    throw new RangeError(`${label} must be a 32-byte Uint8Array`);
  }
  return bytes;
}

function concatBytes(parts: ReadonlyArray<Uint8Array>): Uint8Array {
  let total = 0;
  for (const part of parts) {
    total += part.length;
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function encodeBase64UrlUnpadded(bytes: Uint8Array): string {
  const parts: string[] = [];
  let i = 0;
  while (i + 2 < bytes.length) {
    const b0 = bytes[i] ?? 0;
    const b1 = bytes[i + 1] ?? 0;
    const b2 = bytes[i + 2] ?? 0;
    const triple = (b0 << 16) | (b1 << 8) | b2;
    parts.push(
      (BASE64URL_ALPHABET[(triple >>> 18) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[(triple >>> 12) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[(triple >>> 6) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[triple & 0x3f] ?? ""),
    );
    i += 3;
  }

  const remaining = bytes.length - i;
  if (remaining === 1) {
    const b0 = bytes[i] ?? 0;
    parts.push(
      (BASE64URL_ALPHABET[(b0 >>> 2) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[(b0 << 4) & 0x3f] ?? ""),
    );
  } else if (remaining === 2) {
    const b0 = bytes[i] ?? 0;
    const b1 = bytes[i + 1] ?? 0;
    const pair = (b0 << 8) | b1;
    parts.push(
      (BASE64URL_ALPHABET[(pair >>> 10) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[(pair >>> 4) & 0x3f] ?? "") +
      (BASE64URL_ALPHABET[(pair << 2) & 0x3f] ?? ""),
    );
  }
  return parts.join("");
}

/** Computes the 43-char unpadded base64url `SHA-256(signPub32 || 0x00 || noisePub32)`. */
export function computeDevicePubKeyHashBase64Url(
  signPub32: Uint8Array,
  noisePub32: Uint8Array,
): string {
  requireBytes32(signPub32, "signPub32");
  requireBytes32(noisePub32, "noisePub32");
  const input = new Uint8Array(65);
  input.set(signPub32, 0);
  input[32] = 0x00;
  input.set(noisePub32, 33);
  return encodeBase64UrlUnpadded(sha256(input));
}

/**
 * `PhoneBindPairV1 = "goat2-phone-bind-pair/v1\x00" || noisePub(32) || handshakeHash(32) || signPub(32)`
 */
export function buildPhoneBindPairV1Transcript(
  noisePub32: Uint8Array,
  handshakeHash32: Uint8Array,
  signPub32: Uint8Array,
): Uint8Array {
  return concatBytes([
    utf8Encoder.encode(PHONE_BIND_PAIR_V1_PREFIX),
    requireBytes32(noisePub32, "noisePub32"),
    requireBytes32(handshakeHash32, "handshakeHash32"),
    requireBytes32(signPub32, "signPub32"),
  ]);
}

/**
 * `PhoneBindSessionV1 = "goat2-phone-bind-session/v1\x00" || lp(meshId) || lp(phoneId) || uint64BE(pairingGen) || noisePub(32) || signPub(32)`
 */
export function buildPhoneBindSessionV1Transcript(
  meshId: string,
  phoneId: string,
  pairingGen: number,
  noisePub32: Uint8Array,
  signPub32: Uint8Array,
): Uint8Array {
  return concatBytes([
    utf8Encoder.encode(PHONE_BIND_SESSION_V1_PREFIX),
    lp(meshId),
    lp(phoneId),
    uint64BE(pairingGen),
    requireBytes32(noisePub32, "noisePub32"),
    requireBytes32(signPub32, "signPub32"),
  ]);
}

/**
 * `MeshJoinApproveV1 = "goat2-qr-mesh-join/v1\x00" || lp(meshId) || lp(accountId) || lp(approverNodeId) || lp(requestId) || lp(joinChallenge) || uint64BE(qrExpiresAtMs) || newDeviceSignPub(32) || newDeviceNoisePub(32) || lp(hostFingerprint) || lp(verifyCode) || lp(approverPhoneId) || approverSignPub(32) || uint64BE(approvedAtMs)`
 */
export function buildMeshJoinApproveV1Transcript(
  params: MeshJoinApproveV1TranscriptParams,
): Uint8Array {
  return concatBytes([
    utf8Encoder.encode(MESH_JOIN_APPROVE_V1_PREFIX),
    lp(params.meshId),
    lp(params.accountId),
    lp(params.approverNodeId),
    lp(params.requestId),
    lp(params.joinChallenge),
    uint64BE(params.qrExpiresAtMs),
    requireBytes32(params.newDeviceSignPub, "newDeviceSignPub"),
    requireBytes32(params.newDeviceNoisePub, "newDeviceNoisePub"),
    lp(params.hostFingerprint),
    lp(params.verifyCode),
    lp(params.approverPhoneId),
    requireBytes32(params.approverSignPub, "approverSignPub"),
    uint64BE(params.approvedAtMs),
  ]);
}

/**
 * `TempWebGrantV1Transcript = "goat2-temp-web-grant/v1\x00" || lp(accountId) || lp(meshId) || lp(targetNodeId) || lp(grantId) || lp(sessionId) || lp(nonce) || lp(origin) || webSignPub(32) || webNoisePub(32) || lp("temporary_web_session") || uint64BE(issuedAtMs) || uint64BE(expiresAtMs) || uint64BE(idleTimeoutMs) || lp(approverPhoneId) || approverSignPub(32)`
 */
export function buildTempWebGrantV1Transcript(
  params: TempWebGrantV1TranscriptParams,
): Uint8Array {
  if (params.scope !== undefined && params.scope !== TEMP_WEB_SESSION_SCOPE) {
    throw new Error(`Unsupported temporary web grant scope "${params.scope}"`);
  }
  return concatBytes([
    utf8Encoder.encode(TEMP_WEB_GRANT_V1_PREFIX),
    lp(params.accountId),
    lp(params.meshId),
    lp(params.targetNodeId),
    lp(params.grantId),
    lp(params.sessionId),
    lp(params.nonce),
    lp(params.origin),
    requireBytes32(params.webSignPub, "webSignPub"),
    requireBytes32(params.webNoisePub, "webNoisePub"),
    lp(TEMP_WEB_SESSION_SCOPE),
    uint64BE(params.issuedAtMs),
    uint64BE(params.expiresAtMs),
    uint64BE(params.idleTimeoutMs),
    lp(params.approverPhoneId),
    requireBytes32(params.approverSignPub, "approverSignPub"),
  ]);
}
