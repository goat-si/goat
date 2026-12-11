import {
  base64UrlDecode,
  isRecord,
  readStringField,
  utf8Decode,
  verifyEd25519JwkSignature,
} from "./crypto.ts";
import {
  assertRevocationFresh,
  fanOutRevocation,
  handleRevocationPush,
  handleRevocationSyncRequest,
  ingestRevocationEvent,
  isIdentityRevoked,
  registerHostSessionWithFence,
  requireRevocationConfig,
  retryPendingTerminations,
  syncRevocationFeed,
} from "./revocation.ts";
import {
  BridgeError,
  DEFAULT_ENTITLEMENT_AUDIENCE,
  DEFAULT_ENTITLEMENT_ISSUER,
  DEFAULT_ENTITLEMENT_JWKS_URL,
  type Ed25519PublicJwk,
  type Env,
  type FetchLike,
  type PenEntitlementClaims,
  type VerifiedHostIdentity,
} from "./types.ts";

export {
  assertRevocationFresh,
  fanOutRevocation,
  handleRevocationPush,
  handleRevocationSyncRequest,
  ingestRevocationEvent,
  isIdentityRevoked,
  registerHostSessionWithFence,
  requireRevocationConfig,
  retryPendingTerminations,
  syncRevocationFeed,
};

const MAX_ENTITLEMENT_TOKEN_LEN = 8192;
const MAX_KEY_ID_LEN = 128;
const MAX_CLAIM_LEN = 128;
const MAX_SCOPES = 64;
const MAX_SCOPE_LEN = 64;
const CLOCK_SKEW_SECS = 30;
const DEFAULT_JWKS_REFRESH_INTERVAL_MS = 30_000;

const UPLINK_SCOPES = new Set(["uplink", "relay:uplink", "channels:bridge", "*"]);

export interface AuthRuntime {
  readonly nowSec: () => number;
  readonly fetch: FetchLike;
  readonly jwksCache: JwksKeyCache;
}

function isAsciiAlphaNum(code: number): boolean {
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122)
  );
}

export function validAccountId(id: string): boolean {
  if (id.length < 1 || id.length > MAX_CLAIM_LEN || id.includes("..")) {
    return false;
  }
  const first = id.charCodeAt(0);
  if (!isAsciiAlphaNum(first)) {
    return false;
  }
  for (let i = 1; i < id.length; i += 1) {
    const c = id.charCodeAt(i);
    const ok =
      isAsciiAlphaNum(c) || c === 95 || c === 45 || c === 46 || c === 58;
    if (!ok) {
      return false;
    }
  }
  return true;
}

export function validJti(id: string): boolean {
  if (id.length < 1 || id.length > MAX_CLAIM_LEN || id.includes("..")) {
    return false;
  }
  for (let i = 0; i < id.length; i += 1) {
    const c = id.charCodeAt(i);
    const ok =
      isAsciiAlphaNum(c) || c === 95 || c === 45 || c === 46 || c === 58;
    if (!ok) {
      return false;
    }
  }
  return true;
}

function validEntitlementScope(scope: string): boolean {
  if (scope.length < 1 || scope.length > MAX_SCOPE_LEN || scope.includes("..")) {
    return false;
  }
  for (let i = 0; i < scope.length; i += 1) {
    const c = scope.charCodeAt(i);
    const ok =
      isAsciiAlphaNum(c) ||
      c === 95 ||
      c === 45 ||
      c === 46 ||
      c === 58 ||
      c === 42;
    if (!ok) {
      return false;
    }
  }
  return true;
}

export function hasUplinkScope(scopes: readonly string[]): boolean {
  for (const scope of scopes) {
    if (UPLINK_SCOPES.has(scope)) {
      return true;
    }
  }
  return false;
}

interface JwksBucket {
  readonly keys: Map<string, Ed25519PublicJwk>;
  lastFetchMs: number;
}

export class JwksKeyCache {
  private readonly buckets = new Map<string, JwksBucket>();
  private readonly minRefreshIntervalMs: number;

  constructor(minRefreshIntervalMs = DEFAULT_JWKS_REFRESH_INTERVAL_MS) {
    this.minRefreshIntervalMs = minRefreshIntervalMs;
  }

  async resolveKey(
    jwksUrl: string,
    kid: string,
    nowMs: number,
    fetchFn: FetchLike,
  ): Promise<Ed25519PublicJwk | null> {
    let bucket = this.buckets.get(jwksUrl);
    if (bucket !== undefined) {
      const cached = bucket.keys.get(kid);
      if (cached !== undefined) {
        return cached;
      }
      if (nowMs - bucket.lastFetchMs < this.minRefreshIntervalMs) {
        return null;
      }
    }
    const fetched = await this.fetchJwks(jwksUrl, fetchFn);
    if (fetched === null) {
      return bucket?.keys.get(kid) ?? null;
    }
    bucket = { keys: fetched, lastFetchMs: nowMs };
    this.buckets.set(jwksUrl, bucket);
    return bucket.keys.get(kid) ?? null;
  }

  private async fetchJwks(
    jwksUrl: string,
    fetchFn: FetchLike,
  ): Promise<Map<string, Ed25519PublicJwk> | null> {
    let resp: Response;
    try {
      resp = await fetchFn(jwksUrl, {
        method: "GET",
        headers: { accept: "application/json" },
      });
    } catch {
      return null;
    }
    if (!resp.ok) {
      return null;
    }
    let body: unknown;
    try {
      body = await resp.json();
    } catch {
      return null;
    }
    if (!isRecord(body) || !Array.isArray(body["keys"])) {
      return null;
    }
    const keys = new Map<string, Ed25519PublicJwk>();
    for (const item of body["keys"]) {
      if (!isRecord(item)) {
        continue;
      }
      const kty = readStringField(item, "kty");
      const crv = readStringField(item, "crv");
      const kid = readStringField(item, "kid");
      const x = readStringField(item, "x");
      if (
        kty === "OKP" &&
        crv === "Ed25519" &&
        kid !== undefined &&
        kid.length > 0 &&
        x !== undefined &&
        x.length > 0
      ) {
        const use = readStringField(item, "use");
        const alg = readStringField(item, "alg");
        keys.set(kid, {
          kty: "OKP",
          crv: "Ed25519",
          kid,
          x,
          ...(use !== undefined ? { use } : {}),
          ...(alg !== undefined ? { alg } : {}),
        });
      }
    }
    return keys;
  }
}

export function extractBearerToken(request: Request): string | null {
  const auth = request.headers.get("authorization")?.trim() ?? "";
  if (auth.length > 7 && auth.slice(0, 7).toLowerCase() === "bearer ") {
    const tok = auth.slice(7).trim();
    if (tok.length > 0) {
      return tok;
    }
  }
  const penHeader = request.headers.get("x-pen-entitlement")?.trim() ?? "";
  return penHeader.length > 0 ? penHeader : null;
}

export async function verifyEntitlementJws(
  token: string,
  env: Env,
  runtime: AuthRuntime,
): Promise<VerifiedHostIdentity> {
  if (token.length === 0 || token.length > MAX_ENTITLEMENT_TOKEN_LEN) {
    throw new BridgeError(401, "malformed_entitlement", "Invalid entitlement token length");
  }
  const parts = token.split(".");
  if (parts.length !== 3) {
    throw new BridgeError(401, "malformed_entitlement", "Entitlement must be a compact 3-part JWS");
  }
  const hdrB64 = parts[0] ?? "";
  const payB64 = parts[1] ?? "";
  const sigB64 = parts[2] ?? "";
  if (hdrB64.length === 0 || payB64.length === 0 || sigB64.length === 0) {
    throw new BridgeError(401, "malformed_entitlement", "Empty JWS segment");
  }

  const hdrBytes = base64UrlDecode(hdrB64);
  if (hdrBytes === null) {
    throw new BridgeError(401, "malformed_entitlement", "Invalid JWS header encoding");
  }
  let hdrObj: unknown;
  try {
    hdrObj = JSON.parse(utf8Decode(hdrBytes));
  } catch {
    throw new BridgeError(401, "malformed_entitlement", "Invalid JWS header JSON");
  }
  if (!isRecord(hdrObj)) {
    throw new BridgeError(401, "malformed_entitlement", "JWS header must be an object");
  }
  const alg = readStringField(hdrObj, "alg");
  const typ = readStringField(hdrObj, "typ");
  const kid = readStringField(hdrObj, "kid");
  if (alg !== "EdDSA") {
    throw new BridgeError(401, "malformed_entitlement", "Unsupported JWS alg");
  }
  if (typ !== undefined && typ.length > 0) {
    const lowerTyp = typ.toLowerCase();
    if (lowerTyp !== "jwt" && lowerTyp !== "pen-entitlement+jwt") {
      throw new BridgeError(401, "malformed_entitlement", "Unsupported JWS typ");
    }
  }
  if (kid === undefined || kid.length === 0 || kid.length > MAX_KEY_ID_LEN) {
    throw new BridgeError(401, "malformed_entitlement", "Missing or invalid kid");
  }

  const sigBytes = base64UrlDecode(sigB64);
  if (sigBytes === null || sigBytes.byteLength !== 64) {
    throw new BridgeError(401, "malformed_entitlement", "Invalid Ed25519 signature encoding");
  }

  const nowSec = runtime.nowSec();
  const jwksUrl = env.ENTITLEMENT_JWKS_URL?.trim() || DEFAULT_ENTITLEMENT_JWKS_URL;
  const jwk = await runtime.jwksCache.resolveKey(jwksUrl, kid, nowSec * 1000, runtime.fetch);
  if (jwk === null) {
    throw new BridgeError(401, "untrusted_entitlement", "Unknown entitlement signing key");
  }

  const signingInput = `${hdrB64}.${payB64}`;
  const sigValid = await verifyEd25519JwkSignature(jwk, signingInput, sigBytes);
  if (!sigValid) {
    throw new BridgeError(401, "untrusted_entitlement", "Invalid Ed25519 signature");
  }

  const payBytes = base64UrlDecode(payB64);
  if (payBytes === null) {
    throw new BridgeError(401, "malformed_entitlement", "Invalid JWS payload encoding");
  }
  let rawClaims: unknown;
  try {
    rawClaims = JSON.parse(utf8Decode(payBytes));
  } catch {
    throw new BridgeError(401, "malformed_entitlement", "Invalid JWS payload JSON");
  }
  if (!isRecord(rawClaims)) {
    throw new BridgeError(401, "malformed_entitlement", "JWS payload must be an object");
  }

  const claims = rawClaims as PenEntitlementClaims;
  const rawAccountId = typeof claims.accountId === "string" ? claims.accountId : "";
  const rawSub = typeof claims.sub === "string" ? claims.sub : "";
  if (rawAccountId.length > 0 && rawSub.length > 0 && rawAccountId !== rawSub) {
    throw new BridgeError(401, "conflicting_account_id", "Conflicting accountId and sub claims");
  }
  const canonicalAccountId = rawAccountId.length > 0 ? rawAccountId : rawSub;
  if (!validAccountId(canonicalAccountId)) {
    throw new BridgeError(401, "invalid_account_id", "Invalid or missing canonical accountId");
  }

  const nodeId = typeof claims.nodeId === "string" ? claims.nodeId : "";
  if (!validAccountId(nodeId)) {
    throw new BridgeError(401, "missing_node_id", "Missing or invalid host nodeId claim");
  }

  const jti = typeof claims.jti === "string" ? claims.jti : "";
  if (jti.length > 0 && !validJti(jti)) {
    throw new BridgeError(401, "invalid_jti", "Invalid jti claim");
  }

  const expectedIssuer = env.ENTITLEMENT_ISSUER?.trim() || DEFAULT_ENTITLEMENT_ISSUER;
  const iss = typeof claims.iss === "string" ? claims.iss : "";
  if (iss !== expectedIssuer) {
    throw new BridgeError(401, "issuer_mismatch", "Entitlement issuer mismatch");
  }

  const expectedAudience = env.ENTITLEMENT_AUDIENCE?.trim() || DEFAULT_ENTITLEMENT_AUDIENCE;
  const aud = typeof claims.aud === "string" ? claims.aud : "";
  if (aud !== expectedAudience) {
    throw new BridgeError(401, "audience_mismatch", "Entitlement audience mismatch");
  }

  const exp = claims.exp;
  if (typeof exp !== "number" || !Number.isFinite(exp) || !Number.isInteger(exp) || exp <= 0) {
    throw new BridgeError(401, "malformed_entitlement", "Missing or invalid exp claim");
  }
  if (nowSec >= exp) {
    throw new BridgeError(401, "entitlement_expired", "Entitlement has expired");
  }

  const nbf = claims.nbf;
  if (nbf !== undefined) {
    if (typeof nbf !== "number" || !Number.isFinite(nbf) || !Number.isInteger(nbf)) {
      throw new BridgeError(401, "malformed_entitlement", "Invalid nbf claim");
    }
    if (nbf > nowSec + CLOCK_SKEW_SECS) {
      throw new BridgeError(401, "entitlement_not_yet_valid", "Entitlement is not yet valid");
    }
  }

  const iat = claims.iat;
  let validatedIat = 0;
  if (iat !== undefined) {
    if (typeof iat !== "number" || !Number.isFinite(iat) || !Number.isInteger(iat) || iat < 0) {
      throw new BridgeError(401, "malformed_entitlement", "Invalid iat claim");
    }
    if (iat > nowSec + CLOCK_SKEW_SECS) {
      throw new BridgeError(401, "entitlement_issued_in_future", "Entitlement issued in the future");
    }
    validatedIat = iat;
  }

  const scopesRaw = claims.scopes;
  if (!Array.isArray(scopesRaw) || scopesRaw.length === 0) {
    throw new BridgeError(403, "insufficient_host_scope", "Entitlement scopes are required");
  }
  if (scopesRaw.length > MAX_SCOPES) {
    throw new BridgeError(401, "malformed_entitlement", "Too many entitlement scopes");
  }
  const seenScopes = new Set<string>();
  const validatedScopes: string[] = [];
  for (const item of scopesRaw) {
    if (typeof item !== "string" || !validEntitlementScope(item)) {
      throw new BridgeError(401, "malformed_entitlement", "Invalid entitlement scope value");
    }
    if (seenScopes.has(item)) {
      throw new BridgeError(401, "malformed_entitlement", "Duplicate entitlement scope");
    }
    seenScopes.add(item);
    validatedScopes.push(item);
  }

  const tier = typeof claims.tier === "string" ? claims.tier : "";
  if (tier.trim().toLowerCase() === "anonymous") {
    throw new BridgeError(403, "insufficient_host_scope", "Anonymous entitlements are denied");
  }

  if (claims.relayAllowed !== true) {
    throw new BridgeError(403, "insufficient_host_scope", "Entitlement does not permit relay");
  }

  if (!hasUplinkScope(validatedScopes)) {
    throw new BridgeError(403, "insufficient_host_scope", "Entitlement lacks host uplink scope");
  }

  return {
    accountId: canonicalAccountId,
    nodeId,
    jti,
    iat: validatedIat,
    exp,
    scopes: validatedScopes,
    tier,
    keyId: kid,
  };
}

export async function authenticateHostRequest(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<VerifiedHostIdentity> {
  const nowSec = runtime.nowSec();
  await assertRevocationFresh(env, nowSec);

  const token = extractBearerToken(request);
  if (token === null) {
    throw new BridgeError(401, "missing_entitlement", "Missing host entitlement token");
  }

  const identity = await verifyEntitlementJws(token, env, runtime);

  const suppliedNodeId = request.headers.get("x-goat-node-id");
  if (suppliedNodeId !== null && suppliedNodeId.trim() !== identity.nodeId) {
    throw new BridgeError(
      403,
      "node_id_mismatch",
      "X-Goat-Node-Id header does not match entitlement nodeId",
    );
  }

  const revoked = await isIdentityRevoked(env.DB, identity, nowSec);
  if (revoked) {
    throw new BridgeError(401, "entitlement_revoked", "Entitlement has been revoked");
  }

  return identity;
}
