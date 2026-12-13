// Binary delta OTA (format 1). The patch is verified (digest, and a detached signature when the
// manifest itself was not signed) before gunzip or opcode parsing. Any failure throws DeltaFallback
// so the caller downloads the full installer instead.
import { createHash, randomBytes } from "node:crypto";
import { open, readdir, readFile, rm } from "node:fs/promises";
import { constants } from "node:fs";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  hashFileOnDisk,
  validateFeedUrl,
  verifyDetachedSignatureBytes,
  type ValidateFeedUrlOptions,
} from "./updateIntegrity.ts";
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const SHA256_HEX = /^[0-9a-f]{64}$/iu;
const SHA512_HEX = /^[0-9a-f]{128}$/iu;
const MAGIC = Buffer.from("G2D1");
const MAX_OPS = 100_000;
const MAX_HEADER = 1024 * 1024;

export class DeltaFallback extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DeltaFallback";
  }
}

export interface DeltaOffer {
  readonly url: string;
  readonly sha256: string;
  readonly sha512Hex: string | null;
  readonly signature: Buffer | null;
  readonly signatureAlgorithm: string | null;
  readonly baseSha256: string;
  readonly size: number;
}

export function parseDeltaFromManifest(
  manifest: Record<string, unknown>,
  artifact: Record<string, unknown>,
  manifestUrl: URL,
  urlPolicy: ValidateFeedUrlOptions,
): DeltaOffer | undefined {
  const raw = artifact["delta"] ?? manifest["delta"];
  if (raw === undefined) return undefined;
  if (!isRecord(raw)) return undefined;
  try {
    const sha256 = typeof raw["sha256"] === "string" ? raw["sha256"].trim().toLowerCase() : "";
    const baseSha256 = typeof raw["baseSha256"] === "string" ? raw["baseSha256"].trim().toLowerCase() : "";
    if (!SHA256_HEX.test(sha256) || !SHA256_HEX.test(baseSha256)) return undefined;
    const sha512Raw = raw["sha512"];
    const sha512Hex = sha512Raw === undefined ? null : typeof sha512Raw === "string" ? sha512Raw.trim().toLowerCase() : "";
    if (sha512Hex !== null && !SHA512_HEX.test(sha512Hex)) return undefined;
    const size = raw["size"];
    if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0) return undefined;
    const urlRaw = raw["url"];
    if (typeof urlRaw !== "string" || urlRaw.trim().length === 0) return undefined;
    const url = validateFeedUrl(new URL(urlRaw, manifestUrl).toString(), urlPolicy).toString();
    let signature: Buffer | null = null;
    if (raw["signature"] !== undefined) {
      if (typeof raw["signature"] !== "string" || raw["signature"].trim().length === 0) return undefined;
      signature = Buffer.from(raw["signature"].trim(), "base64");
      if (signature.length < 32 || signature.length > 16 * 1024) return undefined;
    }
    const algRaw = raw["signatureAlgorithm"];
    const signatureAlgorithm = typeof algRaw === "string" && algRaw.trim().length > 0 ? algRaw.trim() : null;
    return { url, sha256, sha512Hex, signature, signatureAlgorithm, baseSha256, size };
  } catch (error) {
    if (error instanceof UpdateDiagnostic) return undefined;
    return undefined;
  }
}

export async function findCachedFileBySha256(cacheDir: string, sha256Hex: string, maxBytes: number): Promise<string> {
  const names = await readdir(cacheDir).catch(() => []);
  for (const name of names) {
    if (name.startsWith(".") || name.endsWith(".part") || name.endsWith(".json")) continue;
    const path = join(cacheDir, name);
    try {
      const hashed = await hashFileOnDisk(path);
      if (hashed.bytes > 0 && hashed.bytes <= maxBytes && hashed.sha256Hex === sha256Hex.toLowerCase()) return path;
    } catch {
      // Not a regular file, or it changed while hashing.
    }
  }
  throw new DeltaFallback("no cached base installer matches the delta");
}

/**
 * Downloads, verifies and applies a delta. Returns the path of a new exclusive scratch file in cacheDir holding the
 * reconstructed installer; the caller verifies it again as a full installer and renames it. Every failure throws
 * DeltaFallback (or another error the caller also treats as "use the full installer").
 */
export async function applyVerifiedDelta(input: {
  readonly delta: DeltaOffer;
  readonly urlPolicy: ValidateFeedUrlOptions;
  readonly cacheDir: string;
  readonly basePath: string;
  readonly expectedSha256: string | null;
  readonly expectedSha512Hex: string | null;
  readonly expectedSize: number;
  readonly requirePatchSignature: boolean;
  readonly trustedPublicKeysPem: readonly string[];
  readonly maxBytes: number;
  readonly fetchValidated: (url: string, init: { urlPolicy: ValidateFeedUrlOptions }) => Promise<Response>;
}): Promise<string> {
  const url = validateFeedUrl(input.delta.url, input.urlPolicy);
  if (input.requirePatchSignature && input.delta.signature === null) {
    throw new DeltaFallback("delta signature is required when the manifest is unsigned");
  }
  if (input.delta.size > input.maxBytes || input.expectedSize > input.maxBytes) {
    throw new DeltaFallback("delta or target exceeds the download cap");
  }
  const response = await input.fetchValidated(url.toString(), { urlPolicy: input.urlPolicy });
  if (!response.ok) {
    await response.body?.cancel().catch(() => undefined);
    throw new DeltaFallback(`delta download status ${response.status}`);
  }
  // One buffer, capped while it streams: the digest, the signature and gunzip all read these exact bytes.
  const bytes = await readCapped(response, input.delta.size);
  if (bytes.length !== input.delta.size) throw new DeltaFallback("delta size does not match the feed");
  const sha256 = createHash("sha256").update(bytes).digest("hex");
  const sha512 = createHash("sha512").update(bytes).digest("hex");
  if (sha256 !== input.delta.sha256 || (input.delta.sha512Hex !== null && sha512 !== input.delta.sha512Hex)) {
    throw new DeltaFallback("delta digest does not match the feed");
  }
  if (input.delta.signature !== null || input.requirePatchSignature) {
    if (input.delta.signature === null || input.trustedPublicKeysPem.length === 0) {
      throw new DeltaFallback("delta signature cannot be checked");
    }
    const ok = verifyDetachedSignatureBytes(bytes, input.delta.signature, input.trustedPublicKeysPem, input.delta.signatureAlgorithm);
    if (!ok) throw new DeltaFallback("delta signature did not verify");
  }
  let container: Buffer;
  try {
    container = gunzipSync(bytes, { maxOutputLength: input.maxBytes });
  } catch {
    throw new DeltaFallback("delta does not inflate within the cap");
  }
  const base = await readFile(input.basePath);
  if (base.length > input.maxBytes) throw new DeltaFallback("base installer is too large");
  if (createHash("sha256").update(base).digest("hex") !== input.delta.baseSha256) {
    throw new DeltaFallback("base installer does not match the delta");
  }
  const reconstructed = reconstruct(container, base, input.expectedSize);
  if (input.expectedSha256 !== null && createHash("sha256").update(reconstructed).digest("hex") !== input.expectedSha256.toLowerCase()) {
    throw new DeltaFallback("reconstructed installer sha256 mismatch");
  }
  if (input.expectedSha512Hex !== null && createHash("sha512").update(reconstructed).digest("hex") !== input.expectedSha512Hex.toLowerCase()) {
    throw new DeltaFallback("reconstructed installer sha512 mismatch");
  }
  const outPath = join(input.cacheDir, `.delta.${process.pid}.${randomBytes(8).toString("hex")}.reconstructed`);
  const exclusiveWrite = constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY | (constants.O_NOFOLLOW ?? 0);
  const outFd = await open(outPath, exclusiveWrite, 0o600);
  try {
    await outFd.writeFile(reconstructed);
  } catch (error) {
    await outFd.close().catch(() => undefined);
    await rm(outPath, { force: true }).catch(() => undefined);
    throw error;
  }
  await outFd.close();
  return outPath;
}

async function readCapped(response: Response, cap: number): Promise<Buffer> {
  if (response.body === null) throw new DeltaFallback("delta response has no body");
  const reader = response.body.getReader();
  const chunks: Buffer[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value === undefined) continue;
      total += value.byteLength;
      if (total > cap) {
        await reader.cancel().catch(() => undefined);
        throw new DeltaFallback("delta body exceeds its declared size");
      }
      chunks.push(Buffer.from(value));
    }
  } finally {
    reader.releaseLock();
  }
  return Buffer.concat(chunks, total);
}

function reconstruct(container: Buffer, base: Buffer, expectedSize: number): Buffer {
  if (container.length < 8 || !container.subarray(0, 4).equals(MAGIC)) {
    throw new DeltaFallback("delta container magic mismatch");
  }
  const headerLen = container.readUInt32BE(4);
  if (headerLen === 0 || headerLen > MAX_HEADER || 8 + headerLen > container.length) {
    throw new DeltaFallback("delta header length is invalid");
  }
  let header: unknown;
  try {
    header = JSON.parse(container.subarray(8, 8 + headerLen).toString("utf8"));
  } catch {
    throw new DeltaFallback("delta header is not json");
  }
  if (!isRecord(header) || header["format"] !== 1) throw new DeltaFallback("delta format is not 1");
  const targetSize = header["targetSize"];
  if (typeof targetSize !== "number" || !Number.isSafeInteger(targetSize) || targetSize !== expectedSize) {
    throw new DeltaFallback("delta target size does not match the installer");
  }
  const ops = header["ops"];
  if (!Array.isArray(ops) || ops.length > MAX_OPS) throw new DeltaFallback("delta ops are invalid");
  const payload = container.subarray(8 + headerLen);
  const out = Buffer.alloc(targetSize);
  let outAt = 0;
  let insertAt = 0;
  for (const op of ops) {
    if (!Array.isArray(op) || op.length < 2) throw new DeltaFallback("delta op is invalid");
    if (op[0] === "c") {
      const offset = op[1];
      const len = op[2];
      if (!safeLen(offset) || !safeLen(len) || offset + len > base.length || outAt + len > targetSize) {
        throw new DeltaFallback("delta copy is out of range");
      }
      base.copy(out, outAt, offset, offset + len);
      outAt += len;
    } else if (op[0] === "i") {
      const len = op[1];
      if (!safeLen(len) || insertAt + len > payload.length || outAt + len > targetSize) {
        throw new DeltaFallback("delta insert is out of range");
      }
      payload.copy(out, outAt, insertAt, insertAt + len);
      insertAt += len;
      outAt += len;
    } else {
      throw new DeltaFallback("delta op is unknown");
    }
  }
  if (outAt !== targetSize || insertAt !== payload.length) throw new DeltaFallback("delta did not consume its inputs");
  return out;
}

function safeLen(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

