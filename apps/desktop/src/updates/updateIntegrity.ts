import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { createHash, createPublicKey, createVerify, timingSafeEqual, verify } from "node:crypto";
import { lstat, open, readdir, realpath } from "node:fs/promises";
import { join } from "node:path";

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
