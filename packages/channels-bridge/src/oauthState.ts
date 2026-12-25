import { ACCOUNT_NOT_DELETED_SQL, accountDeletedError, isAccountDeleted } from "./accountDeletion.ts";
import { validAccountId } from "./auth.ts";
import {
  base64UrlDecode,
  base64UrlEncode,
  constantTimeEqual,
  hexEncode,
  hmacSha256,
  isRecord,
  readStringField,
  utf8Decode,
  utf8Encode,
} from "./crypto.ts";
import {
  BridgeError,
  DEFAULT_BRIDGE_PUBLIC_ORIGIN,
  type D1Database,
  type Env,
  type Platform,
} from "./types.ts";

// Must stay identical to `CONNECTOR_MOBILE_SCHEMES` in `crates/goat2-contracts/src/connector.rs`
// formatted as `<scheme>://oauth/callback` (verified by `src/oauth.test.ts`).
export const CUSTOM_SCHEME_ALLOWLIST: ReadonlySet<string> = new Set([
  "goat2://oauth/callback",
  "goat2-dev://oauth/callback",
  "goat2-preview://oauth/callback",
  "goat2-native://oauth/callback",
  "goat2-native-dev://oauth/callback",
]);

const HOSTED_WEB_ALLOWLIST = new Set([
  "https://app.trygoat.ai/",
  "https://nightly.app.trygoat.ai/",
]);

const FORBIDDEN_CLIENT_SCOPE_KEYS = [
  "externalScopeId",
  "external_scope_id",
  "externalUserId",
  "external_user_id",
  "telegramUserId",
  "telegram_user_id",
  "teamId",
  "team_id",
  "guildId",
  "guild_id",
  "chatId",
  "chat_id",
] as const;

export type CallbackKind = "loopback" | "custom_scheme" | "hosted_web" | "manual";

export interface ValidatedCallbackTarget {
  readonly kind: CallbackKind;
  readonly raw: string;
}

export interface OuterOAuthState {
  readonly jti: string;
  readonly platform: "slack" | "discord";
  readonly accountId: string;
  readonly hostNodeId: string;
  readonly connectionId: string;
  readonly hostStateHash: string;
  readonly callbackTarget: string;
  readonly exp: number;
}

export function validateCallbackTarget(target: string): ValidatedCallbackTarget {
  const trimmed = target.trim();
  if (trimmed.length === 0 || /[\r\n\t\\]/.test(trimmed)) {
    throw new BridgeError(400, "invalid_callback_target", "Callback target contains forbidden characters");
  }
  if (trimmed === "manual") {
    return { kind: "manual", raw: "manual" };
  }
  if (CUSTOM_SCHEME_ALLOWLIST.has(trimmed)) {
    return { kind: "custom_scheme", raw: trimmed };
  }
  if (HOSTED_WEB_ALLOWLIST.has(trimmed)) {
    return { kind: "hosted_web", raw: trimmed };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new BridgeError(400, "invalid_callback_target", "Callback target is not a valid URL");
  }
  if (
    parsed.protocol !== "http:" ||
    (parsed.hostname !== "127.0.0.1" && parsed.hostname !== "[::1]") ||
    parsed.username.length > 0 ||
    parsed.password.length > 0 ||
    parsed.pathname !== "/api/channels/oauth/callback" ||
    parsed.search.length > 0 ||
    parsed.hash.length > 0
  ) {
    throw new BridgeError(400, "invalid_callback_target", "Callback target is not in allowlist");
  }
  if (!/^\d+$/.test(parsed.port)) {
    throw new BridgeError(400, "invalid_callback_target", "Loopback callback requires explicit port");
  }
  const port = Number.parseInt(parsed.port, 10);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    throw new BridgeError(400, "invalid_callback_target", "Loopback callback port must be 1024..65535");
  }
  return { kind: "loopback", raw: parsed.toString() };
}

export function requireStateSecret(env: Env): string {
  const secret = env.BRIDGE_STATE_SECRET?.trim() ?? "";
  if (secret.length < 16) {
    throw new BridgeError(503, "bridge_unconfigured", "BRIDGE_STATE_SECRET is not configured");
  }
  return secret;
}

export function bridgePublicOrigin(env: Env): string {
  return (env.BRIDGE_PUBLIC_ORIGIN?.trim() || DEFAULT_BRIDGE_PUBLIC_ORIGIN).replace(/\/+$/, "");
}

export function rejectClientSuppliedScope(body: Record<string, unknown>): void {
  for (const key of FORBIDDEN_CLIENT_SCOPE_KEYS) {
    if (body[key] !== undefined && body[key] !== null && body[key] !== "") {
      throw new BridgeError(
        400,
        "client_scope_forbidden",
        `Clients must not supply provider scope field '${key}'`,
      );
    }
  }
}

export async function signOuterState(secret: string, state: OuterOAuthState): Promise<string> {
  const payloadB64 = base64UrlEncode(utf8Encode(JSON.stringify(state)));
  const mac = await hmacSha256(secret, `oauth-state:${payloadB64}`);
  return `${payloadB64}.${base64UrlEncode(mac)}`;
}

export async function verifyOuterState(
  secret: string,
  token: string,
  expectedPlatform: "slack" | "discord",
  nowSec: number,
): Promise<OuterOAuthState> {
  const dot = token.indexOf(".");
  if (dot <= 0 || dot !== token.lastIndexOf(".")) {
    throw new BridgeError(400, "invalid_state", "Malformed OAuth state token");
  }
  const payloadB64 = token.slice(0, dot);
  const sigB64 = token.slice(dot + 1);
  const sigBytes = base64UrlDecode(sigB64);
  if (sigBytes === null) {
    throw new BridgeError(400, "invalid_state", "Invalid OAuth state signature encoding");
  }
  const expectedMac = await hmacSha256(secret, `oauth-state:${payloadB64}`);
  if (!constantTimeEqual(sigBytes, expectedMac)) {
    throw new BridgeError(400, "invalid_state", "Invalid OAuth state signature");
  }
  const payloadBytes = base64UrlDecode(payloadB64);
  if (payloadBytes === null) {
    throw new BridgeError(400, "invalid_state", "Invalid OAuth state payload encoding");
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(utf8Decode(payloadBytes));
  } catch {
    throw new BridgeError(400, "invalid_state", "Invalid OAuth state payload JSON");
  }
  if (!isRecord(parsed)) {
    throw new BridgeError(400, "invalid_state", "Invalid OAuth state object");
  }
  const state = parsed as unknown as OuterOAuthState;
  if (
    state.platform !== expectedPlatform ||
    typeof state.jti !== "string" ||
    state.jti.length === 0 ||
    typeof state.accountId !== "string" ||
    typeof state.hostNodeId !== "string" ||
    typeof state.connectionId !== "string" ||
    typeof state.hostStateHash !== "string" ||
    typeof state.callbackTarget !== "string" ||
    typeof state.exp !== "number"
  ) {
    throw new BridgeError(400, "invalid_state", "Incomplete OAuth state claims");
  }
  if (nowSec >= state.exp) {
    throw new BridgeError(400, "state_expired", "OAuth state has expired");
  }
  validateCallbackTarget(state.callbackTarget);
  return state;
}

export async function consumeNonceAtomically(
  db: D1Database,
  nonce: string,
  purpose: string,
  expiresAt: number,
  nowSec: number,
): Promise<boolean> {
  const res = await db
    .prepare(
      "INSERT INTO spent_nonces (nonce, purpose, expires_at, spent_at) " +
        "VALUES (?, ?, ?, ?) ON CONFLICT(nonce) DO NOTHING",
    )
    .bind(nonce, purpose, expiresAt, nowSec)
    .run();
  return (res.meta.changes ?? 0) === 1;
}

export async function claimChannelBinding(
  db: D1Database,
  platform: Platform,
  externalScopeId: string,
  accountId: string,
  hostNodeId: string,
  connectionId: string,
  nowSec: number,
): Promise<{ readonly version: number }> {
  const inserted = await db
    .prepare(
      "INSERT INTO channel_bindings " +
        "(platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at) " +
        `SELECT ?, ?, ?, ?, ?, 'active', 1, ?, ? WHERE ${ACCOUNT_NOT_DELETED_SQL} ` +
        "ON CONFLICT(platform, external_scope_id) DO NOTHING",
    )
    .bind(platform, externalScopeId, accountId, hostNodeId, connectionId, nowSec, nowSec, accountId)
    .run();

  if ((inserted.meta.changes ?? 0) === 1) {
    return { version: 1 };
  }

  const updated = await db
    .prepare(
      "UPDATE channel_bindings " +
        "SET account_id = ?, host_node_id = ?, connection_id = ?, status = 'active', version = version + 1, updated_at = ? " +
        "WHERE platform = ? AND external_scope_id = ? AND (account_id = ? OR status != 'active') " +
        `AND ${ACCOUNT_NOT_DELETED_SQL}`,
    )
    .bind(
      accountId,
      hostNodeId,
      connectionId,
      nowSec,
      platform,
      externalScopeId,
      accountId,
      accountId,
    )
    .run();

  if ((updated.meta.changes ?? 0) === 0) {
    if (await isAccountDeleted(db, accountId)) {
      throw accountDeletedError();
    }
    throw new BridgeError(
      409,
      "scope_already_bound",
      `Provider scope ${platform}:${externalScopeId} is already bound to another account`,
    );
  }

  const row = await db
    .prepare(
      "SELECT version FROM channel_bindings WHERE platform = ? AND external_scope_id = ?",
    )
    .bind(platform, externalScopeId)
    .first<{ readonly version: number }>();

  return { version: row?.version ?? 2 };
}

function escapeHtml(input: string): string {
  return input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function buildCallbackResponse(
  validatedTarget: ValidatedCallbackTarget,
  platform: "slack" | "discord",
  handoffCode: string,
  stateJti: string,
): Response {
  if (validatedTarget.kind === "manual") {
    const safeCode = escapeHtml(handoffCode);
    const safePlatform = escapeHtml(platform);
    const html =
      "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">" +
      "<title>GOAT Channels Handoff</title></head><body>" +
      `<main><h1>GOAT ${safePlatform} Connected</h1>` +
      "<p>Paste this one-time handoff code into GOAT to complete setup:</p>" +
      `<pre><code>${safeCode}</code></pre></main></body></html>`;
    return new Response(html, {
      status: 200,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
        "referrer-policy": "no-referrer",
        "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'",
      },
    });
  }

  let location: string;
  if (validatedTarget.kind === "hosted_web") {
    location = `${validatedTarget.raw}#channel_oauth=${encodeURIComponent(handoffCode)}&platform=${encodeURIComponent(platform)}&state_ref=${encodeURIComponent(stateJti)}`;
  } else {
    const sep = validatedTarget.raw.includes("?") ? "&" : "?";
    location = `${validatedTarget.raw}${sep}handoff=${encodeURIComponent(handoffCode)}&platform=${encodeURIComponent(platform)}&state_ref=${encodeURIComponent(stateJti)}`;
  }

  return new Response(null, {
    status: 302,
    headers: {
      location,
      "cache-control": "no-store",
      "referrer-policy": "no-referrer",
    },
  });
}

export function parseOAuthInitInput(body: unknown): {
  readonly connectionId: string;
  readonly hostState: string;
  readonly callbackTarget: ValidatedCallbackTarget;
} {
  if (!isRecord(body)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  rejectClientSuppliedScope(body);
  const connectionId = readStringField(body, "connectionId")?.trim() ?? "";
  const hostState = readStringField(body, "hostState")?.trim() ?? "";
  const callbackRaw = readStringField(body, "callbackTarget")?.trim() ?? "";
  if (!validAccountId(connectionId)) {
    throw new BridgeError(400, "invalid_connection_id", "Missing or invalid connectionId");
  }
  if (hostState.length < 16 || hostState.length > 256) {
    throw new BridgeError(400, "invalid_host_state", "hostState must be 16..256 characters");
  }
  const callbackTarget = validateCallbackTarget(callbackRaw);
  return { connectionId, hostState, callbackTarget };
}

export async function verifyTelegramDeepLinkNonce(
  secret: string,
  nonce: string,
): Promise<boolean> {
  if (nonce.length === 0 || nonce.length > 64) {
    return false;
  }
  const decoded = base64UrlDecode(nonce);
  if (decoded === null || decoded.byteLength !== 32) {
    return false;
  }
  const randPart = decoded.slice(0, 16);
  const sigPart = decoded.slice(16, 32);
  const mac = await hmacSha256(secret, `tg-deeplink:${hexEncode(randPart)}`);
  return constantTimeEqual(sigPart, mac.slice(0, 16));
}
