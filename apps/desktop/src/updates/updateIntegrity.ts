import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { createHash, createPublicKey, createVerify, timingSafeEqual, verify } from "node:crypto";
import { lstat, open, readdir, realpath } from "node:fs/promises";
import { basename, join, resolve, sep } from "node:path";
import { compareSemverVersions, parseSemver } from "./semver.ts";
import { isNightlyDesktopVersion, resolveDefaultDesktopUpdateChannel } from "./updateChannels.ts";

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

function parseIpv4Octets(host: string): readonly [number, number, number, number] | null {
  const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/u.exec(host);
  if (match === null) return null;
  const octets = [Number(match[1]), Number(match[2]), Number(match[3]), Number(match[4])] as const;
  if (octets.some((o) => !Number.isInteger(o) || o < 0 || o > 255)) return null;
  return octets;
}

function extractIpv4FromMappedIpv6(bareIpv6: string): readonly [number, number, number, number] | null {
  const dotted = /^::ffff:(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})$/iu.exec(bareIpv6);
  if (dotted !== null && dotted[1] !== undefined) {
    return parseIpv4Octets(dotted[1]);
  }
  const hex = /^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/iu.exec(bareIpv6);
  if (hex !== null && hex[1] !== undefined && hex[2] !== undefined) {
    const hi = Number.parseInt(hex[1], 16);
    const lo = Number.parseInt(hex[2], 16);
    return [(hi >> 8) & 0xff, hi & 0xff, (lo >> 8) & 0xff, lo & 0xff] as const;
  }
  return null;
}

function stripIpv6Brackets(hostname: string): string {
  const lower = hostname.trim().toLowerCase();
  return lower.startsWith("[") && lower.endsWith("]") ? lower.slice(1, -1) : lower;
}

export function isLoopbackHost(hostname: string): boolean {
  const bare = stripIpv6Brackets(hostname);
  if (bare === "localhost" || bare.endsWith(".localhost") || bare === "::1") {
    return true;
  }
  const ipv4 = parseIpv4Octets(bare) ?? extractIpv4FromMappedIpv6(bare);
  return ipv4 !== null && ipv4[0] === 127;
}

export function isPrivateOrLinkLocalHost(hostname: string): boolean {
  const bare = stripIpv6Brackets(hostname);
  if (
    isLoopbackHost(bare) ||
    bare === "::" ||
    bare === "metadata.google.internal" ||
    bare === "metadata.goog"
  ) {
    return true;
  }
  const ipv4 = parseIpv4Octets(bare) ?? extractIpv4FromMappedIpv6(bare);
  if (ipv4 !== null) {
    const [a, b] = ipv4;
    if (a === 0 || a === 10 || a === 127) return true;
    if (a === 169 && b === 254) return true; // link-local / cloud IMDS
    if (a === 172 && b >= 16 && b <= 31) return true; // RFC1918
    if (a === 192 && b === 168) return true; // RFC1918
    if (a === 100 && b >= 64 && b <= 127) return true; // CGNAT RFC6598
    return false;
  }
  if (bare.includes(":")) {
    const firstHextet = bare.split(":", 1)[0] ?? "";
    if (/^fe[89ab][0-9a-f]$/iu.test(firstHextet)) return true; // fe80::/10 link-local
    if (/^f[cd][0-9a-f]{2}$/iu.test(firstHextet)) return true; // fc00::/7 ULA
  }
  return false;
}

export async function readBoundedJsonResponse(
  response: Response,
  maxBytes = MAX_UPDATE_MANIFEST_BYTES,
): Promise<unknown> {
  const rawLength = response.headers.get("content-length");
  if (rawLength !== null && rawLength.trim().length > 0) {
    const declared = Number(rawLength);
    if (Number.isSafeInteger(declared) && declared > maxBytes) {
      await response.body?.cancel().catch(() => undefined);
      throw new UpdateDiagnostic("updateDiagnostic28");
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
    const alg = signatureAlgorithm ?? "sha256";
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

export function assertManifestNotExpired(expiresAt: unknown, nowMs = Date.now()): void {
  if (expiresAt === undefined) return;
  if (typeof expiresAt !== "string" || expiresAt.trim().length === 0) {
    throw new UpdateDiagnostic("updateDiagnostic39");
  }
  const parsedMs = Date.parse(expiresAt);
  if (!Number.isFinite(parsedMs) || parsedMs <= nowMs) {
    throw new UpdateDiagnostic("updateDiagnostic39");
  }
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
    const alg = signatureAlgorithm ?? "sha256";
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

  if (oneShotKeys.length > 0) {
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
