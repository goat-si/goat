// The signed delta manifest (`delta-manifest-<os>-<arch>.json`): shape, canonical signed bytes and checks. Rust:
// crates/goat2-host-kit/src/delta_ota/manifest.rs and crates/goat2-host-service/src/update/delta_manifest.rs. Like g2dt.ts
// it imports Node built-ins only, because the release writes and checks its manifests with this code.
import { createPublicKey, verify } from "node:crypto";

/** The release's delta metadata cannot be trusted: the update stops, the full installer is not a substitute. */
export class DeltaSecurityError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DeltaSecurityError";
  }
}

export const DELTA_MANIFEST_DOMAIN = "goat2-release-delta-manifest-v1\n";
/** FIPS 204 context of the manifest's ML-DSA-65 signature. */
export const DELTA_MANIFEST_MLDSA65_CONTEXT = "goat2-release-delta-manifest-v1";
export const MAX_DELTA_MANIFEST_BYTES = 256 * 1024;
export const MAX_MANIFEST_DELTAS = 64;
const MLDSA65_SIGNATURE_BYTES = 3309;
const PATCH_HEADER_BYTES = 104;

/**
 * The release ML-DSA-65 public key this app trusts for delta manifests: the text of
 * crates/goat2-host-service/src/update/release-mldsa65-public-key.pem, which goat2-host embeds too (update/pq.rs). A copy, because
 * the packaged app has no repository to read it from; deltaOta.test.ts fails when the two differ.
 */
export const RELEASE_MLDSA65_PUBLIC_KEY_PEM: string = `-----BEGIN PUBLIC KEY-----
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
wfDLE4Vg
-----END PUBLIC KEY-----
`;

export interface DeltaDescriptor {
  readonly baseSha256: string;
  readonly fromVersion: string;
  readonly patchSha256: string;
  readonly patchSize: number;
  readonly targetSha256: string;
  readonly targetSize: number;
  readonly toVersion: string;
  readonly url: string;
}

export interface UnsignedDeltaManifest {
  readonly schemaVersion: 1;
  readonly toVersion: string;
  readonly channel?: "stable" | "nightly";
  readonly platform?: string;
  readonly serial?: number;
  readonly expiresAt?: string;
  readonly deltas: readonly DeltaDescriptor[];
}

export interface SignedDeltaManifest extends UnsignedDeltaManifest {
  readonly ed25519Signature: string;
  readonly mldsa65Signature?: string;
}

const SHA256 = /^[0-9a-f]{64}$/u;
const VERSION = /^(?!\.{1,2}$)[A-Za-z0-9._+-]{1,128}$/u;
const PLATFORM = /^[A-Za-z0-9_-]{1,64}$/u;
const RFC3339 = /^\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:[Zz]|[+-]\d{2}:\d{2})$/u;
const BASE64 = /^[A-Za-z0-9+/]+={0,2}$/u;

function invalid(what: string): DeltaSecurityError {
  return new DeltaSecurityError(`invalid delta manifest: ${what}`);
}

function fields(raw: unknown, allowed: readonly string[], what: string): Record<string, unknown> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw invalid(`${what} is not an object`);
  for (const key of Object.keys(raw)) if (!allowed.includes(key)) throw invalid(`unknown field ${key}`);
  return raw as Record<string, unknown>;
}

function text(raw: Record<string, unknown>, key: string, pattern: RegExp): string {
  const value = raw[key];
  if (typeof value !== "string" || !pattern.test(value)) throw invalid(key);
  return value;
}

function count(raw: Record<string, unknown>, key: string, min: number): number {
  const value = raw[key];
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min) throw invalid(key);
  return value;
}

/** https, or http to this machine, with nothing but a host and a path (validate_delta_url in manifest.rs). */
function checkDeltaUrl(raw: unknown): string {
  let url: URL;
  try {
    url = new URL(typeof raw === "string" ? raw : "");
  } catch {
    throw invalid("url");
  }
  const host = url.hostname;
  const loopback = host === "localhost" || host === "[::1]" || /^127(?:\.\d{1,3}){3}$/u.test(host);
  // The URL parser writes every spelling of the unspecified address as one of these three.
  const unspecified = /^(?:0(?:\.0){3}|\[::(?:ffff:0:0)?\])$/u.test(host);
  const allowed = url.protocol === "https:" || (url.protocol === "http:" && loopback);
  const bare = url.username === "" && url.password === "" && !/[?#\s]/u.test(String(raw));
  if (!allowed || !bare || unspecified) throw new DeltaSecurityError("the delta manifest names a disallowed URL");
  return String(raw);
}

const DESCRIPTOR_FIELDS = ["baseSha256", "fromVersion", "patchSha256", "patchSize", "targetSha256", "targetSize", "toVersion", "url"];
const MANIFEST_FIELDS = ["channel", "deltas", "ed25519Signature", "expiresAt", "mldsa65Signature", "platform", "schemaVersion", "serial", "toVersion"];

function parseDescriptor(raw: unknown): DeltaDescriptor {
  const entry = fields(raw, DESCRIPTOR_FIELDS, "a delta");
  return {
    baseSha256: text(entry, "baseSha256", SHA256),
    fromVersion: text(entry, "fromVersion", VERSION),
    patchSha256: text(entry, "patchSha256", SHA256),
    patchSize: count(entry, "patchSize", PATCH_HEADER_BYTES),
    targetSha256: text(entry, "targetSha256", SHA256),
    targetSize: count(entry, "targetSize", 0),
    toVersion: text(entry, "toVersion", VERSION),
    url: checkDeltaUrl(entry["url"]),
  };
}

/** Checks everything about a manifest but its signatures. The result has its fields in canonical (sorted) order. */
export function parseDeltaManifest(raw: unknown): SignedDeltaManifest {
  const body = fields(raw, MANIFEST_FIELDS, "the manifest");
  if (body["schemaVersion"] !== 1) throw invalid("schemaVersion");
  const channel = body["channel"];
  if (channel !== undefined && channel !== "stable" && channel !== "nightly") throw invalid("channel");
  const list = body["deltas"];
  if (!Array.isArray(list) || list.length > MAX_MANIFEST_DELTAS) throw invalid("deltas");
  const toVersion = text(body, "toVersion", VERSION);
  const deltas = list.map(parseDescriptor);
  const bases = new Set<string>();
  for (const delta of deltas) {
    if (delta.toVersion !== toVersion || delta.fromVersion === toVersion) throw invalid("a delta's versions");
    if (bases.has(delta.baseSha256)) throw invalid("two deltas share a base");
    bases.add(delta.baseSha256);
  }
  const expiresAt = body["expiresAt"] === undefined ? undefined : text(body, "expiresAt", RFC3339);
  if (expiresAt !== undefined && !Number.isFinite(Date.parse(expiresAt))) throw invalid("expiresAt");
  const signature = body["ed25519Signature"];
  if (typeof signature !== "string") throw invalid("ed25519Signature");
  const mldsa = body["mldsa65Signature"];
  if (mldsa !== undefined && typeof mldsa !== "string") throw invalid("mldsa65Signature");
  return {
    ...(channel !== undefined ? { channel } : {}),
    deltas,
    ed25519Signature: signature,
    ...(expiresAt !== undefined ? { expiresAt } : {}),
    ...(mldsa !== undefined ? { mldsa65Signature: mldsa } : {}),
    ...(body["platform"] !== undefined ? { platform: text(body, "platform", PLATFORM) } : {}),
    schemaVersion: 1,
    ...(body["serial"] !== undefined ? { serial: count(body, "serial", 1) } : {}),
    toVersion,
  };
}

/** The bytes both signatures cover: the domain, then the checked manifest without its signatures as sorted JSON. */
export function deltaManifestPayload(manifest: UnsignedDeltaManifest): Buffer {
  const { ed25519Signature: _ed25519, mldsa65Signature: _mldsa65, ...signed } = parseDeltaManifest({ ed25519Signature: "", ...manifest });
  return Buffer.from(DELTA_MANIFEST_DOMAIN + JSON.stringify(signed), "utf8");
}

/** The published bytes of a manifest: one line of sorted JSON (SignedDeltaManifest::to_canonical_json). */
export function serializeDeltaManifest(manifest: SignedDeltaManifest): string {
  return JSON.stringify(parseDeltaManifest(manifest));
}

function signatureBytes(value: string, length: number): Buffer | null {
  const bytes = BASE64.test(value) ? Buffer.from(value, "base64") : null;
  return bytes?.length === length ? bytes : null;
}

export interface DeltaTrust {
  readonly ed25519KeysPem: readonly string[];
  /** With a key, a signature that is there must verify; `requireMldsa65` refuses a missing one. */
  readonly mldsa65KeyPem: string | null;
  readonly requireMldsa65: boolean;
}

export function verifyDeltaManifest(manifest: SignedDeltaManifest, trust: DeltaTrust): void {
  const payload = deltaManifestPayload(manifest);
  const ed25519 = signatureBytes(manifest.ed25519Signature, 64);
  const signed = ed25519 !== null && trust.ed25519KeysPem.some((pem) => {
    try {
      const key = createPublicKey(pem);
      return key.asymmetricKeyType === "ed25519" && verify(null, payload, key, ed25519);
    } catch {
      return false;
    }
  });
  if (!signed) throw new DeltaSecurityError("the delta manifest's Ed25519 signature did not verify");
  if (trust.mldsa65KeyPem === null) {
    if (trust.requireMldsa65) throw new DeltaSecurityError("an ML-DSA-65 signature is required but no key is trusted");
    return;
  }
  if (manifest.mldsa65Signature === undefined) {
    if (trust.requireMldsa65) throw new DeltaSecurityError("the delta manifest has no ML-DSA-65 signature");
    return;
  }
  const mldsa = signatureBytes(manifest.mldsa65Signature, MLDSA65_SIGNATURE_BYTES);
  let ok = false;
  try {
    const key = createPublicKey(trust.mldsa65KeyPem);
    ok = mldsa !== null && key.asymmetricKeyType === "ml-dsa-65" &&
      verify(null, payload, { key, context: Buffer.from(DELTA_MANIFEST_MLDSA65_CONTEXT) }, mldsa);
  } catch {
    ok = false;
  }
  if (!ok) throw new DeltaSecurityError("the delta manifest's ML-DSA-65 signature did not verify");
}

/** `<os>-<arch>` as manifests and host archives name it. */
export function deltaPlatform(platform: string, arch: string): string {
  return `${platform === "win32" ? "windows" : platform}-${arch}`;
}

export function deltaManifestFileName(platform: string): string {
  return `delta-manifest-${platform}.json`;
}

/** Refuses a verified manifest that is not for this release, platform and moment. */
export function checkDeltaManifestTarget(
  manifest: SignedDeltaManifest,
  expected: { readonly toVersion: string; readonly platform: string; readonly now: number },
): void {
  if (manifest.toVersion !== expected.toVersion) throw new DeltaSecurityError(`the delta manifest targets ${manifest.toVersion}`);
  if (manifest.platform !== expected.platform) throw new DeltaSecurityError("the delta manifest is for another platform");
  const channel = expected.toVersion.includes("-nightly.") ? "nightly" : "stable";
  if (manifest.channel !== undefined && manifest.channel !== channel) throw new DeltaSecurityError("the delta manifest is for another channel");
  if (manifest.expiresAt !== undefined && Date.parse(manifest.expiresAt) <= expected.now) throw new DeltaSecurityError(`the delta manifest expired at ${manifest.expiresAt}`);
}
