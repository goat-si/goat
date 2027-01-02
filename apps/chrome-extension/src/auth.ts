// Web Crypto HMAC-SHA256 mutual handshake and per-profile identity persistence
// matching crates/goat2-host-screen/src/chrome_bridge/auth.rs byte-for-byte.

import {
  EXTENSION_CAPABILITIES,
  MAX_PRE_AUTH_FRAME_BYTES,
  PROTOCOL_VERSION,
  isRecord,
  type AuthChallengeFrame,
  type AuthErrorFrame,
  type AuthOkFrame,
  type AuthResponseFrame,
  type HelloFrame,
} from "./protocol.ts";
import { isAsideBrowser } from "./browserRuntime.ts";
import { FramingError, rejectDuplicateJsonObjectKeys, utf8ByteLength } from "./framing.ts";

const EXTENSION_ID_PATTERN = /^[a-p]{32}$/;
const FIREFOX_EXTENSION_ID_PATTERN =
  /^(?:[a-zA-Z0-9._-]+@[a-zA-Z0-9.-]+|\{[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\})$/;
const SAFARI_EXTENSION_ID_PATTERN = /^[A-Za-z0-9._-]{4,128}$/;
const INSTANCE_ID_PATTERN = /^[0-9a-f]{32}$/;
const NONCE_PATTERN = /^[A-Za-z0-9_-]{16,128}$/;
const BASE64URL_PATTERN = /^[A-Za-z0-9_-]*$/;
const UTF8_ENCODER = new TextEncoder();

export const STORAGE_KEY_INSTANCE_ID = "goatBridge.instanceId";
export const STORAGE_KEY_PAIR_KEY = "goatBridge.pairKey";
export const STORAGE_KEY_PROFILE_LABEL = "goatBridge.profileLabel";

export type HmacRole = "session" | "client" | "server";

export interface HmacContext {
  readonly extensionId: string;
  readonly instanceId: string;
  readonly clientNonce: string;
  readonly serverNonce: string;
  readonly epoch: string;
}

export interface KeyValueStorage {
  get(keys: string[]): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
}

export interface ProfileIdentity {
  readonly instanceId: string;
  readonly profileLabel: string;
  readonly pairKey: string | null;
}

export function validateExtensionId(id: string): boolean {
  return EXTENSION_ID_PATTERN.test(id);
}

export function validateExtensionIdForBrowser(
  id: string,
  browserFamily: string,
): boolean {
  if (browserFamily === "firefox") {
    return FIREFOX_EXTENSION_ID_PATTERN.test(id);
  }
  if (browserFamily === "safari") {
    return SAFARI_EXTENSION_ID_PATTERN.test(id);
  }
  return EXTENSION_ID_PATTERN.test(id);
}

export function validateInstanceId(instanceId: string): boolean {
  return INSTANCE_ID_PATTERN.test(instanceId);
}

export function validateNonce(nonce: string): boolean {
  return NONCE_PATTERN.test(nonce);
}

export function sanitizeProfileLabel(raw: string, instanceId: string): string {
  const parts: string[] = [];
  let length = 0;
  for (const ch of raw.trim()) {
    const code = ch.codePointAt(0);
    if (code !== undefined && code >= 0x20 && code !== 0x7f) {
      parts.push(ch);
      length += ch.length;
      if (length >= 64) break;
    }
  }
  if (length === 0) {
    return `Profile ${instanceId.slice(0, 6)}`;
  }
  return parts.join("");
}

export function base64UrlEncode(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 0x8000) {
    parts.push(String.fromCharCode.apply(null, Array.from(bytes.subarray(i, i + 0x8000))));
  }
  return btoa(parts.join("")).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function base64UrlDecode(encoded: string): Uint8Array {
  const trimmed = encoded.trim();
  if (!BASE64URL_PATTERN.test(trimmed) || trimmed.length % 4 === 1) {
    throw new Error("invalid base64url encoding");
  }
  const padded = trimmed
    .replace(/-/g, "+")
    .replace(/_/g, "/")
    .padEnd(Math.ceil(trimmed.length / 4) * 4, "=");
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

export function decodePairKeyBytes(encoded: string): Uint8Array {
  const bytes = base64UrlDecode(encoded);
  if (bytes.byteLength !== 32) {
    throw new Error("pair key must be exactly 32 bytes");
  }
  return bytes;
}

export function generateNonce(): string {
  const bytes = new Uint8Array(32);
  crypto.getRandomValues(bytes);
  return base64UrlEncode(bytes);
}

export function generateInstanceId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  const parts: string[] = [];
  for (const byte of bytes) {
    parts.push(byte.toString(16).padStart(2, "0"));
  }
  return parts.join("");
}

export function buildHmacMessage(ctx: HmacContext, role: HmacRole): string {
  return `goat2-chrome-bridge-v1|${ctx.extensionId}|${ctx.instanceId}|${ctx.clientNonce}|${ctx.serverNonce}|${ctx.epoch}|${role}`;
}

export async function deriveHmacTag(
  pairKeyBytes: Uint8Array,
  ctx: HmacContext,
  role: HmacRole,
): Promise<string> {
  const keyCopy = new Uint8Array(pairKeyBytes);
  const cryptoKey = await crypto.subtle.importKey(
    "raw",
    keyCopy,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const msgBytes = UTF8_ENCODER.encode(buildHmacMessage(ctx, role));
  const sigBuffer = await crypto.subtle.sign("HMAC", cryptoKey, msgBytes);
  return base64UrlEncode(new Uint8Array(sigBuffer));
}

export function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  const maxLen = Math.max(a.byteLength, b.byteLength);
  let diff = a.byteLength ^ b.byteLength;
  for (let i = 0; i < maxLen; i++) {
    const ba = a[i] ?? 0;
    const bb = b[i] ?? 0;
    diff |= ba ^ bb;
  }
  return diff === 0;
}

export async function verifyHmacTag(
  pairKeyBytes: Uint8Array,
  ctx: HmacContext,
  role: HmacRole,
  candidateTag: string,
): Promise<boolean> {
  let candidateBytes: Uint8Array;
  try {
    candidateBytes = base64UrlDecode(candidateTag);
  } catch {
    return false;
  }
  const expectedTag = await deriveHmacTag(pairKeyBytes, ctx, role);
  const expectedBytes = base64UrlDecode(expectedTag);
  return constantTimeEqual(expectedBytes, candidateBytes);
}

export function parseStrictPreAuthJson(raw: string): Record<string, unknown> {
  const size = utf8ByteLength(raw);
  if (size > MAX_PRE_AUTH_FRAME_BYTES) {
    throw new FramingError(
      "frame_too_large",
      `pre-auth frame size ${size} exceeds limit ${MAX_PRE_AUTH_FRAME_BYTES}`,
    );
  }
  rejectDuplicateJsonObjectKeys(raw);
  const parsed: unknown = JSON.parse(raw);
  if (!isRecord(parsed)) {
    throw new FramingError("invalid_json", "pre-auth frame must be a JSON object");
  }
  return parsed;
}

export function parseAuthChallengeFrame(raw: Record<string, unknown>): AuthChallengeFrame | null {
  if (raw["v"] !== PROTOCOL_VERSION || raw["t"] !== "auth.challenge") return null;
  const hostVersion = raw["hostVersion"];
  const epoch = raw["epoch"];
  const serverNonce = raw["serverNonce"];
  const issuedAtMs = raw["issuedAtMs"];
  const expiresInMs = raw["expiresInMs"];
  const negotiated = raw["negotiatedCapabilities"];
  const bootstrapPairKey = raw["bootstrapPairKey"];

  if (
    typeof hostVersion !== "string" ||
    typeof epoch !== "string" ||
    typeof serverNonce !== "string" ||
    !validateNonce(serverNonce) ||
    typeof issuedAtMs !== "number" ||
    typeof expiresInMs !== "number" ||
    !Array.isArray(negotiated) ||
    !negotiated.every((cap): cap is string => typeof cap === "string")
  ) {
    return null;
  }
  if (bootstrapPairKey !== undefined && typeof bootstrapPairKey !== "string") {
    return null;
  }
  return {
    v: PROTOCOL_VERSION,
    t: "auth.challenge",
    hostVersion,
    epoch,
    serverNonce,
    issuedAtMs,
    expiresInMs,
    negotiatedCapabilities: negotiated,
    ...(bootstrapPairKey !== undefined ? { bootstrapPairKey } : {}),
  };
}

export function parseAuthOkFrame(raw: Record<string, unknown>): AuthOkFrame | null {
  if (raw["v"] !== PROTOCOL_VERSION || raw["t"] !== "auth.ok") return null;
  const epoch = raw["epoch"];
  const sessionId = raw["sessionId"];
  const profileKey = raw["profileKey"];
  const serverProof = raw["serverProof"];
  const maxHostFrameBytes = raw["maxHostFrameBytes"];
  const chunkThresholdBytes = raw["chunkThresholdBytes"];
  if (
    typeof epoch !== "string" ||
    typeof sessionId !== "string" ||
    typeof profileKey !== "string" ||
    typeof serverProof !== "string" ||
    typeof maxHostFrameBytes !== "number" ||
    typeof chunkThresholdBytes !== "number"
  ) {
    return null;
  }
  return {
    v: PROTOCOL_VERSION,
    t: "auth.ok",
    epoch,
    sessionId,
    profileKey,
    serverProof,
    maxHostFrameBytes,
    chunkThresholdBytes,
  };
}

export function parseAuthErrorFrame(raw: Record<string, unknown>): AuthErrorFrame | null {
  const t = raw["t"];
  if (t !== "auth.error" && t !== "error") return null;
  const code = raw["code"];
  const message = raw["message"];
  if (typeof code !== "string" || typeof message !== "string") return null;
  return {
    v: typeof raw["v"] === "number" ? raw["v"] : PROTOCOL_VERSION,
    t,
    code,
    message,
  };
}

export interface BrowserBrandEntry {
  readonly brand: string;
  readonly version?: string;
}

export interface BrowserDetectionHints {
  readonly brands?: readonly BrowserBrandEntry[];
  readonly hasBraveRuntime?: boolean;
  readonly isAside?: boolean;
}

interface NavigatorWithBrowserHints {
  readonly brave?: unknown;
  readonly userAgentData?: {
    readonly brands?: readonly BrowserBrandEntry[];
  };
}

export function detectBrowserFamilyAndVersion(
  userAgent: string,
  hints?: BrowserDetectionHints,
): {
  readonly browserFamily: string;
  readonly chromeVersion: string;
} {
  const firefoxMatch = /\bFirefox\/(\d+(?:\.\d+)*)/u.exec(userAgent);
  if (firefoxMatch) {
    return { browserFamily: "firefox", chromeVersion: firefoxMatch[1] ?? "128.0" };
  }
  if (
    /\bSafari\//u.test(userAgent) &&
    !/(?:Chrome|Chromium|Edg(?:A|iOS)?|OPR|Opera|Vivaldi|Brave|Arc|Aside|Firefox)\//u.test(userAgent)
  ) {
    const versionMatch = /\bVersion\/(\d+(?:\.\d+)*)/u.exec(userAgent);
    return { browserFamily: "safari", chromeVersion: versionMatch?.[1] ?? "17.0" };
  }
  const chromeMatch = /\b(?:Chrome|Chromium)\/(\d+(?:\.\d+)*)/u.exec(userAgent);
  const chromeVersion = chromeMatch?.[1] ?? "125.0.0.0";

  const nav =
    typeof navigator !== "undefined" ? (navigator as unknown as NavigatorWithBrowserHints) : undefined;
  const brands = hints?.brands ?? nav?.userAgentData?.brands ?? [];
  const hasBrand = (pattern: RegExp): boolean =>
    brands.some((entry) => typeof entry?.brand === "string" && pattern.test(entry.brand));
  const isAside = hints?.isAside ?? isAsideBrowser();
  const hasBraveRuntime =
    hints?.hasBraveRuntime ?? (typeof nav?.brave === "object" && nav.brave !== null);

  if (isAside || /\bAside\//u.test(userAgent) || hasBrand(/\bAside\b/iu)) {
    return { browserFamily: "aside", chromeVersion };
  }
  if (/\bEdg(?:A|iOS)?\//u.test(userAgent) || hasBrand(/\bMicrosoft Edge\b/iu)) {
    return { browserFamily: "edge", chromeVersion };
  }
  if (/\b(?:OPR|Opera)\//u.test(userAgent) || hasBrand(/\bOpera\b/iu)) {
    return { browserFamily: "opera", chromeVersion };
  }
  if (/\bVivaldi\//u.test(userAgent) || hasBrand(/\bVivaldi\b/iu)) {
    return { browserFamily: "vivaldi", chromeVersion };
  }
  if (/\bBrave\//u.test(userAgent) || hasBraveRuntime || hasBrand(/\bBrave\b/iu)) {
    return { browserFamily: "brave", chromeVersion };
  }
  if (/\bArc\//u.test(userAgent) || hasBrand(/\bArc\b/iu)) {
    return { browserFamily: "arc", chromeVersion };
  }
  if (
    /\bChromium\//u.test(userAgent) ||
    (hasBrand(/^Chromium$/iu) && !hasBrand(/\bGoogle Chrome\b/iu))
  ) {
    return { browserFamily: "chromium", chromeVersion };
  }
  return { browserFamily: "chrome", chromeVersion };
}

export function buildHelloFrame(params: {
  readonly extensionId: string;
  readonly extensionVersion: string;
  readonly browserFamily: string;
  readonly chromeVersion: string;
  readonly instanceId: string;
  readonly profileLabel: string;
  readonly clientNonce: string;
  readonly capabilities?: readonly string[];
  readonly fileSchemeAccess?: boolean | undefined;
}): HelloFrame {
  return {
    v: PROTOCOL_VERSION,
    t: "hello",
    extensionId: params.extensionId,
    extensionVersion: params.extensionVersion,
    protocolVersion: PROTOCOL_VERSION,
    browserFamily: params.browserFamily,
    chromeVersion: params.chromeVersion,
    instanceId: params.instanceId,
    profileLabel: sanitizeProfileLabel(params.profileLabel, params.instanceId),
    clientNonce: params.clientNonce,
    capabilities: params.capabilities ?? EXTENSION_CAPABILITIES,
    ...(params.fileSchemeAccess !== undefined ? { fileSchemeAccess: params.fileSchemeAccess } : {}),
  };
}

export async function buildAuthResponse(params: {
  readonly pairKeyBytes: Uint8Array;
  readonly extensionId: string;
  readonly instanceId: string;
  readonly clientNonce: string;
  readonly challenge: AuthChallengeFrame;
  readonly respondedAtMs: number;
}): Promise<AuthResponseFrame> {
  const ctx: HmacContext = {
    extensionId: params.extensionId,
    instanceId: params.instanceId,
    clientNonce: params.clientNonce,
    serverNonce: params.challenge.serverNonce,
    epoch: params.challenge.epoch,
  };
  const sessionId = await deriveHmacTag(params.pairKeyBytes, ctx, "session");
  const clientProof = await deriveHmacTag(params.pairKeyBytes, ctx, "client");
  return {
    v: PROTOCOL_VERSION,
    t: "auth.response",
    epoch: params.challenge.epoch,
    instanceId: params.instanceId,
    sessionId,
    respondedAtMs: params.respondedAtMs,
    clientProof,
  };
}

export async function verifyAuthOk(params: {
  readonly pairKeyBytes: Uint8Array;
  readonly extensionId: string;
  readonly instanceId: string;
  readonly clientNonce: string;
  readonly serverNonce: string;
  readonly expectedEpoch: string;
  readonly expectedSessionId: string;
  readonly okFrame: AuthOkFrame;
}): Promise<boolean> {
  if (
    params.okFrame.epoch !== params.expectedEpoch ||
    params.okFrame.sessionId !== params.expectedSessionId
  ) {
    return false;
  }
  const ctx: HmacContext = {
    extensionId: params.extensionId,
    instanceId: params.instanceId,
    clientNonce: params.clientNonce,
    serverNonce: params.serverNonce,
    epoch: params.expectedEpoch,
  };
  return verifyHmacTag(params.pairKeyBytes, ctx, "server", params.okFrame.serverProof);
}

export function describeAuthErrorCode(code: string, fallbackMessage: string): string {
  switch (code) {
    case "extension_update_required":
      return "Update GOAT Browser Bridge to match your local GOAT host protocol version.";
    case "host_update_required":
      return "Update your local GOAT desktop/CLI host to match this extension version.";
    case "replaced_by_newer_connection":
      return "This connection was replaced by a newer bridge session for the same profile.";
    case "challenge_expired":
      return "Authentication challenge expired. Click Reconnect to retry.";
    case "clock_skew_exceeded":
      return "System clock skew exceeded 30 seconds during authentication.";
    case "invalid_proof":
      return "Pairing key verification failed. Re-pair or restart GOAT host.";
    default:
      return fallbackMessage;
  }
}

export class PersistentIdentityStore {
  private readonly storage: KeyValueStorage;

  constructor(storage: KeyValueStorage) {
    this.storage = storage;
  }

  async loadOrCreate(): Promise<ProfileIdentity> {
    const raw = await this.storage.get([
      STORAGE_KEY_INSTANCE_ID,
      STORAGE_KEY_PAIR_KEY,
      STORAGE_KEY_PROFILE_LABEL,
    ]);

    const storedId = raw[STORAGE_KEY_INSTANCE_ID];
    let instanceId: string;
    let shouldWriteId = false;
    if (typeof storedId === "string" && validateInstanceId(storedId)) {
      instanceId = storedId;
    } else {
      instanceId = generateInstanceId();
      shouldWriteId = true;
    }

    const storedLabel = raw[STORAGE_KEY_PROFILE_LABEL];
    const profileLabel =
      typeof storedLabel === "string"
        ? sanitizeProfileLabel(storedLabel, instanceId)
        : sanitizeProfileLabel("", instanceId);

    const storedKey = raw[STORAGE_KEY_PAIR_KEY];
    let pairKey: string | null = null;
    if (typeof storedKey === "string") {
      try {
        decodePairKeyBytes(storedKey);
        pairKey = storedKey;
      } catch {
        pairKey = null;
      }
    }

    if (shouldWriteId || typeof storedLabel !== "string") {
      await this.storage.set({
        [STORAGE_KEY_INSTANCE_ID]: instanceId,
        [STORAGE_KEY_PROFILE_LABEL]: profileLabel,
      });
    }

    return { instanceId, profileLabel, pairKey };
  }

  /** Leaves an instance id the host already paired, but whose key never arrived here. A stored key is kept. */
  async replaceUnpairedInstance(): Promise<void> {
    if ((await this.loadOrCreate()).pairKey !== null) return;
    await this.storage.set({ [STORAGE_KEY_INSTANCE_ID]: generateInstanceId(), [STORAGE_KEY_PAIR_KEY]: null });
  }

  /** Stores the key together with the instance it belongs to. */
  async persistBootstrapPairKeyOnce(bootstrapKey: string, instanceId: string): Promise<string> {
    decodePairKeyBytes(bootstrapKey);
    const current = await this.storage.get([STORAGE_KEY_PAIR_KEY]);
    const existing = current[STORAGE_KEY_PAIR_KEY];
    if (typeof existing === "string") {
      try {
        decodePairKeyBytes(existing);
        return existing;
      } catch {
        // Replace corrupted stored value.
      }
    }
    await this.storage.set({ [STORAGE_KEY_INSTANCE_ID]: instanceId, [STORAGE_KEY_PAIR_KEY]: bootstrapKey });
    return bootstrapKey;
  }

  async saveProfileLabel(rawLabel: string): Promise<string> {
    const identity = await this.loadOrCreate();
    const sanitized = sanitizeProfileLabel(rawLabel, identity.instanceId);
    await this.storage.set({ [STORAGE_KEY_PROFILE_LABEL]: sanitized });
    return sanitized;
  }
}
