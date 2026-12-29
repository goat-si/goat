import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { createHash, createPublicKey, createVerify, timingSafeEqual, verify } from "node:crypto";
import { rawFs } from "./rawFs.ts";
import { basename, join, resolve, sep } from "node:path";
import { compareSemverVersions, parseSemver } from "@goat2/client/semver";
import { isNightlyDesktopVersion, resolveDefaultDesktopUpdateChannel } from "./updateChannels.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { lstat, open, readdir, realpath } = rawFs;

export interface ArtifactFingerprint {
  readonly file: string;
  readonly size: number;
  readonly dev: number;
  readonly ino: number;
  readonly sha256Hex: string;
  readonly sha512Hex: string;
}

export interface BundleSnapshot {
  readonly path: string;
  readonly realPath: string;
  readonly dev: number;
  readonly ino: number;
  readonly size: number;
  readonly mtimeMs: number;
  readonly isDirectory: boolean;
  readonly sha256Hex: string | null;
  readonly interiorDigest: string | null;
}

const SHA512_HEX_RE = /^[0-9a-f]{128}$/iu;
const CONTENT_RANGE_RE = /^bytes (\d+)-(\d+)\/(\d+)$/iu;
// Desktop archives (e.g. macOS DMG ~357 MiB, Linux tarballs ~300 MiB) exceed 256 MiB while
// Node's single-buffer fs.readFile ceiling is 2 GiB; 1 GiB gives headroom while bounding memory.
export const DEFAULT_MAX_IN_MEMORY_ED25519_BYTES = 1024 * 1024 * 1024; // 1 GiB
export const MAX_UPDATE_MANIFEST_BYTES = 256 * 1024; // 256 KiB

const SAFE_CHANNEL_TAG_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/iu;
const CONFLICTING_STABLE_ARTIFACT_CHANNEL_RE =
  /(?:^|[/_.-])(?:nightly|preview|canary|dev)(?:[/_.-]|$)/iu;
const CONFLICTING_NIGHTLY_ARTIFACT_CHANNEL_RE =
  /(?:^|[/_.-])(?:stable|dev)(?:[/_.-]|$)/iu;
const EMBEDDED_SEMVER_RE =
  /(?:^|[^0-9a-z])v?(\d+\.\d+\.\d+)(?:-((?:nightly|preview)\.\d{8}\.\d+|pr\.\d+\.\d+|(?:rc|beta|alpha|dev|canary)(?:\.[0-9a-z]+)*))?(?=$|[^0-9a-z])/giu;

const ALLOWED_STREAM_SIGNATURE_ALGORITHMS: ReadonlySet<string> = new Set([
  "sha256",
  "sha384",
  "sha512",
]);

function normalizeStreamSignatureAlgorithm(signatureAlgorithm: string | null): string | null {
  const alg = (signatureAlgorithm ?? "sha256").trim().toLowerCase();
  return ALLOWED_STREAM_SIGNATURE_ALGORITHMS.has(alg) ? alg : null;
}

function parseIpv4Octets(host: string): readonly [number, number, number, number] | null {
  const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/u.exec(host);
  if (match === null) return null;
  const octets = [Number(match[1]), Number(match[2]), Number(match[3]), Number(match[4])] as const;
  if (octets.some((o) => !Number.isInteger(o) || o < 0 || o > 255)) return null;
  return octets;
}

function parseIpv6SegmentList(part: string): number[] | null {
  if (part === "") return [];
  const rawSegments = part.split(":");
  const out: number[] = [];
  for (let idx = 0; idx < rawSegments.length; idx += 1) {
    const seg = rawSegments[idx] ?? "";
    if (seg.includes(".")) {
      if (idx !== rawSegments.length - 1) return null;
      const ipv4 = parseIpv4Octets(seg);
      if (ipv4 === null) return null;
      out.push((ipv4[0] << 8) | ipv4[1], (ipv4[2] << 8) | ipv4[3]);
      continue;
    }
    if (!/^[0-9a-f]{1,4}$/iu.test(seg)) return null;
    out.push(Number.parseInt(seg, 16));
  }
  return out;
}

function parseIpv6Groups(bareIpv6: string): readonly number[] | null {
  if (!bareIpv6.includes(":")) return null;
  const halves = bareIpv6.split("::");
  if (halves.length > 2) return null;
  const left = parseIpv6SegmentList(halves[0] ?? "");
  if (left === null) return null;
  if (halves.length === 1) {
    return left.length === 8 ? left : null;
  }
  const right = parseIpv6SegmentList(halves[1] ?? "");
  if (right === null) return null;
  const missing = 8 - (left.length + right.length);
  if (missing < 1) return null;
  return [...left, ...Array<number>(missing).fill(0), ...right];
}

function isNonPublicIpv4(ipv4: readonly [number, number, number, number]): boolean {
  const [a, b, c] = ipv4;
  if (a === 0 || a === 10 || a === 127) return true;
  if (a === 100 && b >= 64 && b <= 127) return true; // CGNAT RFC6598
  if (a === 169 && b === 254) return true; // link-local / cloud IMDS
  if (a === 172 && b >= 16 && b <= 31) return true; // RFC1918
  if (a === 192 && b === 0 && (c === 0 || c === 2)) return true; // IETF protocol / TEST-NET-1
  if (a === 192 && b === 168) return true; // RFC1918
  if (a === 198 && (b === 18 || b === 19)) return true; // benchmarking
  if (a === 198 && b === 51 && c === 100) return true; // TEST-NET-2
  if (a === 203 && b === 0 && c === 113) return true; // TEST-NET-3
  if (a >= 224) return true; // multicast (224/4) & reserved/broadcast (240/4)
  return false;
}

function isNonPublicIpv6(groups: readonly number[]): boolean {
  const g0 = groups[0] ?? 0;
  const g1 = groups[1] ?? 0;
  const g2 = groups[2] ?? 0;
  // Only global unicast (2000::/3) can be a public IPv6 target; everything outside
  // (::/96, ::1, ::ffff:0:0/96, ::ffff:0:0:0/96, 64:ff9b::/96, 64:ff9b:1::/48,
  //  100::/64, fc00::/7 ULA, fe80::/10 link-local, ff00::/8 multicast, etc.) is non-public.
  if ((g0 & 0xe000) !== 0x2000) return true;
  if (g0 === 0x2001 && g1 === 0x0db8) return true; // documentation 2001:db8::/32
  if (g0 === 0x2001 && g1 === 0x0000) return true; // Teredo 2001::/32
  if (g0 === 0x2001 && g1 === 0x0002 && g2 === 0x0000) return true; // benchmarking 2001:2::/48
  if (g0 === 0x2001 && ((g1 & 0xfff0) === 0x0010 || (g1 & 0xfff0) === 0x0020)) return true; // ORCHID / ORCHIDv2
  if (g0 === 0x2002) return true; // 6to4 2002::/16 (embeds IPv4)
  return false;
}

function normalizeHostname(hostname: string): string {
  const lower = hostname.trim().toLowerCase();
  const unwrapped = lower.startsWith("[") && lower.endsWith("]") ? lower.slice(1, -1) : lower;
  return unwrapped.replace(/\.+$/u, "");
}

export function isLoopbackHost(hostname: string): boolean {
  const bare = normalizeHostname(hostname);
  if (bare === "localhost" || bare.endsWith(".localhost")) {
    return true;
  }
  const ipv4 = parseIpv4Octets(bare);
  if (ipv4 !== null) {
    return ipv4[0] === 127;
  }
  const ipv6 = parseIpv6Groups(bare);
  if (ipv6 !== null) {
    const isZeroPrefix5 =
      ipv6[0] === 0 && ipv6[1] === 0 && ipv6[2] === 0 && ipv6[3] === 0 && ipv6[4] === 0;
    if (isZeroPrefix5 && ipv6[5] === 0 && ipv6[6] === 0 && ipv6[7] === 1) return true; // ::1
    if (isZeroPrefix5 && (ipv6[5] === 0xffff || ipv6[5] === 0) && (((ipv6[6] ?? 0) >> 8) & 0xff) === 127) {
      return true; // ::ffff:127.0.0.0/104 or ::127.0.0.0/104
    }
  }
  return false;
}

export function isPrivateOrLinkLocalHost(hostname: string): boolean {
  const bare = normalizeHostname(hostname);
  if (
    bare.length === 0 ||
    bare.includes("%") ||
    isLoopbackHost(bare) ||
    bare === "metadata.google.internal" ||
    bare === "metadata.goog"
  ) {
    return true;
  }
  const ipv4 = parseIpv4Octets(bare);
  if (ipv4 !== null) {
    return isNonPublicIpv4(ipv4);
  }
  if (bare.includes(":")) {
    const ipv6 = parseIpv6Groups(bare);
    return ipv6 === null || isNonPublicIpv6(ipv6);
  }
  return false;
}

export async function readBoundedJsonResponse(
  response: Response,
  maxBytes = MAX_UPDATE_MANIFEST_BYTES,
): Promise<unknown> {
  const rawLength = response.headers.get("content-length");
  if (rawLength !== null) {
    for (const part of rawLength.split(",")) {
      const trimmed = part.trim();
      if (/^\d+$/u.test(trimmed) && Number(trimmed) > maxBytes) {
        await response.body?.cancel().catch(() => undefined);
        throw new UpdateDiagnostic("updateDiagnostic28");
      }
    }
  }

  let payloadBytes: Buffer;
  if (response.body !== null) {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let total = 0;
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value !== undefined && value.byteLength > 0) {
          total += value.byteLength;
          if (total > maxBytes) {
            await reader.cancel().catch(() => undefined);
            throw new UpdateDiagnostic("updateDiagnostic28");
          }
          chunks.push(value);
        }
      }
    } finally {
      reader.releaseLock();
    }
    payloadBytes = Buffer.concat(chunks, total);
  } else {
    const raw = Buffer.from(await response.arrayBuffer());
    if (raw.byteLength > maxBytes) {
      throw new UpdateDiagnostic("updateDiagnostic28");
    }
    payloadBytes = raw;
  }

  try {
    return JSON.parse(payloadBytes.toString("utf8")) as unknown;
  } catch {
    throw new UpdateDiagnostic("updateDiagnostic23");
  }
}

export function normalizeUpdateChannelName(channel: string): string {
  const trimmed = channel.trim().toLowerCase();
  return trimmed === "stable" ? "latest" : trimmed;
}

export function assertManifestChannelConsistency(params: {
  readonly activeChannel: string;
  readonly offerVersion: string;
  readonly allowPrerelease: boolean;
  readonly manifestChannel: unknown;
  readonly artifactChannel: unknown;
  readonly targetFileName: string;
  readonly artifactUrl: URL;
}): void {
  const expected = normalizeUpdateChannelName(params.activeChannel);

  for (const declared of [params.manifestChannel, params.artifactChannel]) {
    if (declared === undefined) continue;
    if (typeof declared !== "string" || !SAFE_CHANNEL_TAG_RE.test(declared.trim())) {
      throw new UpdateDiagnostic("updateDiagnostic15");
    }
    if (normalizeUpdateChannelName(declared) !== expected) {
      throw new UpdateDiagnostic("updateChannelMismatch");
    }
  }

  const versionChannel = resolveDefaultDesktopUpdateChannel(params.offerVersion);
  if (versionChannel === "dev" && expected !== "dev") {
    throw new UpdateDiagnostic("updateChannelMismatch");
  }
  if (expected === "nightly" && !isNightlyDesktopVersion(params.offerVersion)) {
    throw new UpdateDiagnostic("updateChannelMismatch");
  }

  const parsedVersion = parseSemver(params.offerVersion);
  const decodedPath = (() => {
    try {
      return decodeURIComponent(params.artifactUrl.pathname);
    } catch {
      return params.artifactUrl.pathname;
    }
  })();

  if (expected === "latest" && parsedVersion !== null && parsedVersion.prerelease.length === 0) {
    if (
      CONFLICTING_STABLE_ARTIFACT_CHANNEL_RE.test(params.targetFileName) ||
      CONFLICTING_STABLE_ARTIFACT_CHANNEL_RE.test(decodedPath)
    ) {
      throw new UpdateDiagnostic("updateChannelMismatch");
    }
  } else if (expected === "nightly") {
    if (
      CONFLICTING_NIGHTLY_ARTIFACT_CHANNEL_RE.test(params.targetFileName) ||
      CONFLICTING_NIGHTLY_ARTIFACT_CHANNEL_RE.test(decodedPath)
    ) {
      throw new UpdateDiagnostic("updateChannelMismatch");
    }
  }
}

export function assertManifestArtifactVersionConsistency(
  offerVersion: string,
  targetFileName: string,
  artifactUrl: URL,
): void {
  const decodedPath = (() => {
    try {
      return decodeURIComponent(artifactUrl.pathname);
    } catch {
      return artifactUrl.pathname;
    }
  })();
  const candidates = [targetFileName, decodedPath];
  for (const candidate of candidates) {
    EMBEDDED_SEMVER_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = EMBEDDED_SEMVER_RE.exec(candidate)) !== null) {
      const core = match[1];
      if (core === undefined) continue;
      const prerelease = match[2];
      const embeddedVersion = prerelease !== undefined ? `${core}-${prerelease}` : core;
      if (parseSemver(embeddedVersion) === null) continue;
      if (compareSemverVersions(embeddedVersion, offerVersion) !== 0) {
        throw new UpdateDiagnostic("updateDiagnostic10");
      }
    }
  }
}

function canonicalizeJsonValue(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map(canonicalizeJsonValue);
  }
  if (typeof value === "object" && value !== null) {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value as Record<string, unknown>).sort()) {
      const child = (value as Record<string, unknown>)[key];
      if (child !== undefined) {
        out[key] = canonicalizeJsonValue(child);
      }
    }
    return out;
  }
  return value;
}

export function createCanonicalManifestPayload(manifest: Readonly<Record<string, unknown>>): Buffer {
  const stripped: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(manifest)) {
    if (key === "manifestSignature" || key === "manifestSignatureAlgorithm" || value === undefined) {
      continue;
    }
    stripped[key] = value;
  }
  return Buffer.from(JSON.stringify(canonicalizeJsonValue(stripped)), "utf8");
}

export function verifyDetachedSignatureBytes(
  data: Buffer,
  signature: Buffer,
  trustedPublicKeysPem: readonly string[],
  signatureAlgorithm: string | null,
): boolean {
  const { streamKeys, oneShotKeys } = partitionVerificationKeys(trustedPublicKeysPem);
  if (streamKeys.length > 0) {
    const alg = normalizeStreamSignatureAlgorithm(signatureAlgorithm);
    if (alg !== null) {
      for (const key of streamKeys) {
        try {
          const verifier = createVerify(alg);
          verifier.update(data);
          if (verifier.verify(key, signature)) {
            return true;
          }
        } catch {
          // Try next key.
        }
      }
    }
  }
  for (const key of oneShotKeys) {
    try {
      if (verify(null, data, key, signature)) {
        return true;
      }
    } catch {
      // Try next key.
    }
  }
  return false;
}

export interface ValidateFeedUrlOptions {
  readonly allowLoopbackHttp?: boolean;
  readonly rejectNonPublicTargets?: boolean;
}

export function validateFeedUrl(rawUrl: string, options: ValidateFeedUrlOptions = {}): URL {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new UpdateDiagnostic("updateUrlMalformed");
  }
  if (parsed.username !== "" || parsed.password !== "") {
    throw new UpdateDiagnostic("updateDiagnostic01");
  }
  if (parsed.protocol === "https:") {
    if (options.rejectNonPublicTargets === true && isPrivateOrLinkLocalHost(parsed.hostname)) {
      throw new UpdateDiagnostic("updateArtifactUrlInvalid");
    }
    return parsed;
  }
  if (parsed.protocol === "http:" && options.allowLoopbackHttp !== false && isLoopbackHost(parsed.hostname)) {
    return parsed;
  }
  throw new UpdateDiagnostic("updateDiagnostic02", { v1: String(parsed.protocol) });
}

export function validateSafeFileName(candidate: string): string {
  const trimmed = candidate.trim();
  if (
    trimmed.length === 0 ||
    trimmed.length > 180 ||
    trimmed === "." ||
    trimmed === ".." ||
    trimmed.includes("/") ||
    trimmed.includes("\\") ||
    trimmed.includes("\0") ||
    trimmed.includes("..") ||
    basename(trimmed) !== trimmed
  ) {
    throw new UpdateDiagnostic("updateDiagnostic03");
  }
  if (!/^[a-zA-Z0-9._-]+$/u.test(trimmed)) {
    throw new UpdateDiagnostic("updateDiagnostic04");
  }
  return trimmed;
}

export function resolveArtifactFileName(explicitFileName: unknown, artifactUrl: URL, version: string): string {
  if (explicitFileName !== undefined) {
    if (typeof explicitFileName !== "string") {
      throw new UpdateDiagnostic("updateDiagnostic05");
    }
    return validateSafeFileName(explicitFileName);
  }
  const urlBase = decodeURIComponent(basename(artifactUrl.pathname));
  if (urlBase.length > 0 && urlBase !== "/" && /^[a-zA-Z0-9._-]+$/u.test(urlBase) && !urlBase.includes("..")) {
    return validateSafeFileName(urlBase);
  }
  const safeVersion = version.replace(/[^a-zA-Z0-9._-]/gu, "_");
  return validateSafeFileName(`goat2-update-${safeVersion}.bin`);
}

export function resolveContainedPath(cacheDir: string, fileName: string): string {
  const root = resolve(cacheDir);
  const full = resolve(root, fileName);
  const prefix = root.endsWith(sep) ? root : `${root}${sep}`;
  if (!full.startsWith(prefix)) {
    throw new UpdateDiagnostic("updateDiagnostic06");
  }
  return full;
}

/**
 * The longest a signed feed may stay valid: the release signs feeds for 365 days
 * (scripts/release/release-types.ts DESKTOP_FEED_LIFETIME_DAYS), so a later expiry is not one the release wrote.
 */
export const MAX_MANIFEST_LIFETIME_MS = 400 * 24 * 60 * 60 * 1000;

/**
 * Refuses an expired feed, and one that claims to stay valid longer than {@link MAX_MANIFEST_LIFETIME_MS}.
 * With `required` (packaged builds, which also require the signature) a feed without `expiresAt` is refused too:
 * otherwise a mirror could serve an old signed feed forever (issue #4762).
 */
export function assertManifestNotExpired(
  expiresAt: unknown,
  nowMs = Date.now(),
  options: { readonly required?: boolean } = {},
): void {
  if (expiresAt === undefined) {
    if (options.required === true) throw new UpdateDiagnostic("updateDiagnostic39");
    return;
  }
  if (typeof expiresAt !== "string" || expiresAt.trim().length === 0) {
    throw new UpdateDiagnostic("updateDiagnostic39");
  }
  const parsedMs = Date.parse(expiresAt);
  if (!Number.isFinite(parsedMs) || parsedMs <= nowMs || parsedMs > nowMs + MAX_MANIFEST_LIFETIME_MS) {
    throw new UpdateDiagnostic("updateDiagnostic39");
  }
}

/**
 * A build that requires a signed feed also requires the signed fields that stop a replayed or retargeted feed: its
 * expiry and its channel (issue #4762). The channel's value is checked against the active channel when the offer is read.
 */
export function assertSignedFeedFields(manifest: Readonly<Record<string, unknown>>, nowMs = Date.now(), required = false): void {
  assertManifestNotExpired(manifest["expiresAt"], nowMs, { required });
  if (required && typeof manifest["channel"] !== "string") throw new UpdateDiagnostic("updateChannelMismatch");
}

export function parseSha512Hex(raw: unknown): string | null {
  if (raw === undefined) return null;
  if (typeof raw !== "string" || raw.trim().length === 0) {
    throw new UpdateDiagnostic("updateSha512Invalid");
  }
  const trimmed = raw.trim();
  if (SHA512_HEX_RE.test(trimmed)) {
    return trimmed.toLowerCase();
  }
  const decoded = Buffer.from(trimmed, "base64");
  if (
    decoded.length === 64 &&
    decoded.toString("base64").replace(/=+$/u, "") === trimmed.replace(/=+$/u, "")
  ) {
    return decoded.toString("hex");
  }
  throw new UpdateDiagnostic("updateDiagnostic47");
}

export function parseSignatureBytes(raw: unknown): Buffer | null {
  if (raw === undefined) return null;
  if (typeof raw !== "string" || raw.trim().length === 0) {
    throw new UpdateDiagnostic("updateDiagnostic48");
  }
  const trimmed = raw.trim();
  if (/^[0-9a-f]+$/iu.test(trimmed) && trimmed.length % 2 === 0 && trimmed.length >= 64) {
    return Buffer.from(trimmed, "hex");
  }
  const decoded = Buffer.from(trimmed, "base64");
  if (decoded.length < 32 || decoded.length > 4096) {
    throw new UpdateDiagnostic("updateDiagnostic49");
  }
  return decoded;
}

export function parseContentRange(
  header: string | null,
): { readonly start: number; readonly end: number; readonly total: number } | null {
  if (header === null) return null;
  const match = CONTENT_RANGE_RE.exec(header.trim());
  if (!match) return null;
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = Number(match[3]);
  if (
    !Number.isSafeInteger(start) ||
    !Number.isSafeInteger(end) ||
    !Number.isSafeInteger(total) ||
    start < 0 ||
    end < start ||
    end >= total
  ) {
    return null;
  }
  return { start, end, total };
}

export function digestHexEqual(expectedHex: string, actualHex: string): boolean {
  const expectedBuf = Buffer.from(expectedHex, "hex");
  const actualBuf = Buffer.from(actualHex, "hex");
  return expectedBuf.length === actualBuf.length && timingSafeEqual(expectedBuf, actualBuf);
}

export async function hashFileOnDisk(filePath: string): Promise<{
  readonly sha256Hex: string;
  readonly sha512Hex: string;
  readonly bytes: number;
}> {
  const handle = await open(filePath, "r");
  const h256 = createHash("sha256");
  const h512 = createHash("sha512");
  const buf = Buffer.allocUnsafe(65_536);
  let total = 0;
  try {
    for (;;) {
      const { bytesRead } = await handle.read(buf, 0, buf.length, null);
      if (bytesRead === 0) break;
      const slice = buf.subarray(0, bytesRead);
      h256.update(slice);
      h512.update(slice);
      total += bytesRead;
    }
  } finally {
    await handle.close();
  }
  return {
    sha256Hex: h256.digest("hex"),
    sha512Hex: h512.digest("hex"),
    bytes: total,
  };
}

function partitionVerificationKeys(trustedPublicKeysPem: readonly string[]): {
  readonly streamKeys: Array<ReturnType<typeof createPublicKey>>;
  readonly oneShotKeys: Array<ReturnType<typeof createPublicKey>>;
} {
  const streamKeys: Array<ReturnType<typeof createPublicKey>> = [];
  const oneShotKeys: Array<ReturnType<typeof createPublicKey>> = [];
  for (const pem of trustedPublicKeysPem) {
    try {
      const key = createPublicKey(pem);
      if (key.asymmetricKeyType === "ed25519" || key.asymmetricKeyType === "ed448") {
        oneShotKeys.push(key);
      } else {
        streamKeys.push(key);
      }
    } catch {
      // Ignore unparseable key entries and keep trying remaining trusted keys.
    }
  }
  return { streamKeys, oneShotKeys };
}

/**
 * Returns true when every parseable trusted key requires one-shot in-memory Ed25519/Ed448
 * verification (no streaming RSA/ECDSA key is present).
 */
export function keysRequireInMemoryEd25519(trustedPublicKeysPem: readonly string[]): boolean {
  const { streamKeys, oneShotKeys } = partitionVerificationKeys(trustedPublicKeysPem);
  return oneShotKeys.length > 0 && streamKeys.length === 0;
}

/**
 * Verifies a detached cryptographic signature over a file on disk:
 * - RSA/ECDSA keys stream the file in 64 KiB chunks via `createVerify` (avoiding full-file buffering).
 * - Ed25519/Ed448 keys enforce a bounded single-pass read cap (checked against both reported and
 *   on-disk descriptor size) before calling `crypto.verify`.
 */
export async function verifyDetachedSignatureFile(
  filePath: string,
  fileSizeBytes: number,
  signature: Buffer,
  trustedPublicKeysPem: readonly string[],
  signatureAlgorithm: string | null,
  maxEd25519Bytes = DEFAULT_MAX_IN_MEMORY_ED25519_BYTES,
): Promise<boolean> {
  const { streamKeys, oneShotKeys } = partitionVerificationKeys(trustedPublicKeysPem);

  if (streamKeys.length > 0) {
    const alg = normalizeStreamSignatureAlgorithm(signatureAlgorithm);
    if (alg !== null) {
      const verifiers = streamKeys.map((key) => ({ key, verifier: createVerify(alg) }));
      const handle = await open(filePath, "r");
      const buf = Buffer.allocUnsafe(65_536);
      try {
        for (;;) {
          const { bytesRead } = await handle.read(buf, 0, buf.length, null);
          if (bytesRead === 0) break;
          const slice = buf.subarray(0, bytesRead);
          for (const item of verifiers) {
            item.verifier.update(slice);
          }
        }
      } finally {
        await handle.close();
      }
      for (const item of verifiers) {
        try {
          if (item.verifier.verify(item.key, signature)) {
            return true;
          }
        } catch {
          // Try next key.
        }
      }
    }
  }

  if (oneShotKeys.length > 0) {
    const normalizedAlg = (signatureAlgorithm ?? "").trim().toLowerCase();
    // Versioned streaming pre-hash signature mode ("ed25519-sha512"): streams any-size file in 64 KiB
    // chunks without hitting the 1 GiB single-buffer ceiling, while keeping legacy "ed25519" untouched.
    if (normalizedAlg === "ed25519-sha512") {
      const hash = createHash("sha512");
      const handle = await open(filePath, "r");
      const buf = Buffer.allocUnsafe(65_536);
      try {
        const st = await handle.stat();
        if (!st.isFile()) return false;
        for (;;) {
          const { bytesRead } = await handle.read(buf, 0, buf.length, null);
          if (bytesRead === 0) break;
          hash.update(buf.subarray(0, bytesRead));
        }
      } finally {
        await handle.close();
      }
      const prehashPayload = Buffer.concat([Buffer.from("goat2-ed25519-sha512\0", "utf8"), hash.digest()]);
      for (const key of oneShotKeys) {
        try {
          if (verify(null, prehashPayload, key, signature)) {
            return true;
          }
        } catch {
          // Try next key.
        }
      }
      return false;
    }

    if (fileSizeBytes > maxEd25519Bytes) {
      throw new UpdateDiagnostic("updateDiagnostic50");
    }
    const handle = await open(filePath, "r");
    let data: Buffer;
    try {
      const st = await handle.stat();
      if (!st.isFile()) {
        return false;
      }
      if (st.size > maxEd25519Bytes) {
        throw new UpdateDiagnostic("updateDiagnostic50");
      }
      data = await handle.readFile();
    } finally {
      await handle.close();
    }
    if (data.byteLength > maxEd25519Bytes) {
      throw new UpdateDiagnostic("updateDiagnostic50");
    }
    for (const key of oneShotKeys) {
      try {
        if (verify(null, data, key, signature)) {
          return true;
        }
      } catch {
        // Try next key.
      }
    }
  }

  return false;
}

async function fingerprintDirectoryBundle(bundlePath: string): Promise<string> {
  const hash = createHash("sha256");
  const infoPlistPath = join(bundlePath, "Contents", "Info.plist");
  try {
    const plistStat = await lstat(infoPlistPath);
    if (plistStat.isFile() && !plistStat.isSymbolicLink()) {
      const plistHash = await hashFileOnDisk(infoPlistPath);
      hash.update(`plist:${plistStat.size}:${plistStat.mtimeMs}:${plistHash.sha256Hex}\n`);
    } else {
      hash.update("plist:non-file\n");
    }
  } catch {
    hash.update("plist:absent\n");
  }

  const macosDir = join(bundlePath, "Contents", "MacOS");
  try {
    const entries = (await readdir(macosDir)).sort();
    for (const name of entries) {
      const entryPath = join(macosDir, name);
      const st = await lstat(entryPath);
      const entryDigest =
        st.isFile() && !st.isSymbolicLink() ? (await hashFileOnDisk(entryPath)).sha256Hex : "other";
      hash.update(`macos:${name}:${st.size}:${st.mtimeMs}:${st.ino}:${entryDigest}\n`);
    }
  } catch {
    hash.update("macos:absent\n");
  }

  try {
    const topEntries = (await readdir(bundlePath)).sort();
    for (const name of topEntries) {
      const st = await lstat(join(bundlePath, name));
      hash.update(`top:${name}:${st.isDirectory() ? "d" : "f"}:${st.size}:${st.mtimeMs}:${st.ino}\n`);
    }
  } catch {
    hash.update("top:unreadable\n");
  }

  return hash.digest("hex");
}

export async function captureBundleSnapshot(bundlePath: string): Promise<BundleSnapshot | null> {
  try {
    const info = await lstat(bundlePath);
    const resolved = await realpath(bundlePath);
    const isDirectory = info.isDirectory();
    const sha256Hex =
      !isDirectory && info.isFile() ? (await hashFileOnDisk(bundlePath)).sha256Hex : null;
    const interiorDigest = isDirectory ? await fingerprintDirectoryBundle(bundlePath) : null;
    return {
      path: bundlePath,
      realPath: resolved,
      dev: info.dev,
      ino: info.ino,
      size: info.size,
      mtimeMs: info.mtimeMs,
      isDirectory,
      sha256Hex,
      interiorDigest,
    };
  } catch {
    return null;
  }
}

export async function isArtifactFingerprintSwapped(
  fingerprint: ArtifactFingerprint,
): Promise<boolean> {
  try {
    const info = await lstat(fingerprint.file);
    if (
      info.isSymbolicLink() ||
      !info.isFile() ||
      info.size !== fingerprint.size ||
      info.ino !== fingerprint.ino ||
      info.dev !== fingerprint.dev
    ) {
      return true;
    }
    const live = await hashFileOnDisk(fingerprint.file);
    return (
      !digestHexEqual(fingerprint.sha256Hex, live.sha256Hex) ||
      !digestHexEqual(fingerprint.sha512Hex, live.sha512Hex)
    );
  } catch {
    return true;
  }
}

export async function isBundleSnapshotSwapped(snapshot: BundleSnapshot): Promise<boolean> {
  const current = await captureBundleSnapshot(snapshot.path);
  if (
    current === null ||
    current.dev !== snapshot.dev ||
    current.ino !== snapshot.ino ||
    current.realPath !== snapshot.realPath ||
    current.isDirectory !== snapshot.isDirectory ||
    current.size !== snapshot.size ||
    current.mtimeMs !== snapshot.mtimeMs
  ) {
    return true;
  }
  if (snapshot.sha256Hex !== null) {
    if (current.sha256Hex === null || !digestHexEqual(snapshot.sha256Hex, current.sha256Hex)) {
      return true;
    }
  }
  if (snapshot.interiorDigest !== null) {
    if (
      current.interiorDigest === null ||
      !digestHexEqual(snapshot.interiorDigest, current.interiorDigest)
    ) {
      return true;
    }
  }
  return false;
}

const ALLOWED_INSTALLER_EXTENSIONS_BY_PLATFORM: Readonly<
  Record<string, readonly string[]>
> = {
  darwin: [".dmg", ".zip", ".pkg"],
  win32: [".exe", ".msi", ".msix"],
  linux: [".appimage", ".deb", ".rpm", ".tar.gz"],
};

function isAllowedInstallerFileName(filePath: string, platform: NodeJS.Platform): boolean {
  const lowerName = basename(filePath).toLowerCase();
  const allowed = ALLOWED_INSTALLER_EXTENSIONS_BY_PLATFORM[platform] ?? [];
  return allowed.some((ext) => lowerName.endsWith(ext));
}

/** Whether file lies inside dir; Windows paths compare without regard to case (#4764). */
function isInsideDir(file: string, dir: string, platform: NodeJS.Platform): boolean {
  const prefix = dir.endsWith(sep) ? dir : `${dir}${sep}`;
  return platform === "win32" ? file.toLowerCase().startsWith(prefix.toLowerCase()) : file.startsWith(prefix);
}

export async function validateVerifiedArtifactForInstall(
  downloadedFile: string,
  cacheDir: string,
  platform: NodeJS.Platform,
): Promise<void> {
  const resolvedCacheDir = resolve(cacheDir);
  const resolvedFile = resolve(downloadedFile);
  if (!isInsideDir(resolvedFile, resolvedCacheDir, platform)) {
    throw new UpdateDiagnostic("updateDiagnostic72");
  }

  let fileStat: Awaited<ReturnType<typeof lstat>>;
  try {
    fileStat = await lstat(resolvedFile);
  } catch {
    throw new UpdateDiagnostic("updateDiagnostic73");
  }
  if (fileStat.isSymbolicLink() || !fileStat.isFile() || fileStat.size <= 0) {
    throw new UpdateDiagnostic("updateDiagnostic74");
  }

  const realCacheDir = await realpath(resolvedCacheDir);
  const realFile = await realpath(resolvedFile);
  if (!isInsideDir(realFile, realCacheDir, platform)) {
    throw new UpdateDiagnostic("updateDiagnostic75");
  }

  if (!isAllowedInstallerFileName(resolvedFile, platform)) {
    throw new UpdateDiagnostic("updateDiagnostic76", { v1: String(platform) });
  }
}
