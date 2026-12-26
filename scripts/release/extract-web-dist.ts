#!/usr/bin/env node
/** Safely verify and extract the signed channel-safe web tar archive. */
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { lstat, mkdir, mkdtemp, open, rename, rm } from "node:fs/promises";
import { basename, dirname, join, resolve, sep } from "node:path";
import * as NodeProcess from "node:process";
import { pipeline } from "node:stream/promises";
import { createGunzip } from "node:zlib";
import { isMainModule } from "./release-types.ts";

const SHA256_RE = /^[0-9a-f]{64}$/u;
const MAX_ARCHIVE_BYTES = 512 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES = 1 * 1024 * 1024 * 1024;
const MAX_TAR_ENTRIES = 100_000;
const MAX_TAR_PATH_BYTES = 4 * 1024;
const MAX_PAX_BYTES = 1 * 1024 * 1024;

function fail(message: string): never {
  throw new Error(`extract-web-dist: ${message}`);
}

function take(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index + 1];
  if (value === undefined || value.startsWith("--")) fail(`${flag} requires a value`);
  return value;
}

function positiveBound(raw: string, flag: string, maximum: number): number {
  if (!/^\d+$/u.test(raw)) fail(`${flag} must be a positive integer`);
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0 || value > maximum) fail(`${flag} must be between 1 and ${maximum}`);
  return value;
}

function parseArgs(argv: readonly string[]): {
  readonly archive: string;
  readonly outputDir: string;
  readonly sha256: string;
  readonly maxDecompressedBytes?: number;
  readonly maxEntries?: number;
} {
  let archive = "";
  let outputDir = "";
  let sha256 = "";
  let maxDecompressedBytes: number | undefined;
  let maxEntries: number | undefined;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--archive") { archive = take(argv, i, arg); i += 1; }
    else if (arg === "--output-dir") { outputDir = take(argv, i, arg); i += 1; }
    else if (arg === "--sha256") { sha256 = take(argv, i, arg); i += 1; }
    else if (arg === "--max-decompressed-bytes") { maxDecompressedBytes = positiveBound(take(argv, i, arg), arg, MAX_DECOMPRESSED_BYTES); i += 1; }
    else if (arg === "--max-entries") { maxEntries = positiveBound(take(argv, i, arg), arg, MAX_TAR_ENTRIES); i += 1; }
    else fail(`unknown argument ${String(arg)}`);
  }
  if (!archive || !outputDir || !SHA256_RE.test(sha256)) fail("--archive, --output-dir and a 64-character --sha256 are required");
  return {
    archive,
    outputDir,
    sha256,
    ...(maxDecompressedBytes === undefined ? {} : { maxDecompressedBytes }),
    ...(maxEntries === undefined ? {} : { maxEntries }),
  };
}

async function hashFile(path: string): Promise<{ readonly size: number; readonly sha256: string }> {
  const digest = createHash("sha256");
  let size = 0;
  for await (const chunk of createReadStream(path)) {
    const bytes = chunk as Buffer;
    size += bytes.byteLength;
    digest.update(bytes);
  }
  return { size, sha256: digest.digest("hex") };
}

function tarString(header: Buffer, offset: number, length: number): string {
  return header.subarray(offset, offset + length).toString("utf8").replace(/\0.*$/u, "").trim();
}

function tarOctal(header: Buffer, offset: number, length: number, label: string): number {
  const raw = tarString(header, offset, length);
  if (!/^[0-7]+$/u.test(raw)) fail(`tar ${label} field is invalid`);
  const value = Number.parseInt(raw, 8);
  if (!Number.isSafeInteger(value) || value < 0) fail(`tar ${label} field is outside the safe integer range`);
  return value;
}

function verifyTarChecksum(header: Buffer): void {
  const expected = tarOctal(header, 148, 8, "checksum");
  let actual = 0;
  for (let index = 0; index < header.length; index += 1) {
    actual += index >= 148 && index < 156 ? 0x20 : (header[index] as number);
  }
  if (actual !== expected) fail(`tar header checksum mismatch, expected ${expected}, got ${actual}`);
}

function safeTarPath(rawPath: string): string {
  const path = rawPath.endsWith("/") ? rawPath.slice(0, -1) : rawPath;
  if (!path || Buffer.byteLength(path, "utf8") > MAX_TAR_PATH_BYTES || path.startsWith("/") || path.includes("\\")) {
    fail(`unsafe tar path ${JSON.stringify(rawPath)}`);
  }
  const parts = path.split("/");
  if (parts.some((part) => part === "" || part === "." || part === "..")) fail(`unsafe tar path ${JSON.stringify(rawPath)}`);
  if (parts[0] !== "dist") fail(`tar entry ${JSON.stringify(rawPath)} is outside dist/`);
  return path;
}

function headerPath(header: Buffer): string {
  const name = tarString(header, 0, 100);
  const prefix = tarString(header, 345, 155);
  return prefix ? `${prefix}/${name}` : name;
}

function parsePaxPath(bytes: Buffer): string | undefined {
  if (bytes.byteLength > MAX_PAX_BYTES) fail("PAX header exceeds its byte cap");
  let offset = 0;
  let path: string | undefined;
  while (offset < bytes.byteLength) {
    const space = bytes.indexOf(0x20, offset);
    if (space <= offset) fail("PAX record has no length separator");
    const lengthText = bytes.subarray(offset, space).toString("ascii");
    if (!/^\d+$/u.test(lengthText)) fail("PAX record length is invalid");
    const length = Number(lengthText);
    if (!Number.isSafeInteger(length) || length <= space - offset || offset + length > bytes.byteLength) fail("PAX record length is out of bounds");
    const record = bytes.subarray(space + 1, offset + length).toString("utf8").replace(/\n$/u, "");
    const equals = record.indexOf("=");
    if (equals <= 0) fail("PAX record has no key/value separator");
    if (record.slice(0, equals) === "path") path = record.slice(equals + 1);
    offset += length;
  }
  return path;
}

class ByteReader {
  private readonly iterator: AsyncIterator<Buffer>;
  private buffers: Buffer[] = [];
  private available = 0;
  private totalBytes = 0;
  private readonly maxBytes: number;

  constructor(stream: AsyncIterable<Buffer>, maxBytes: number) {
    this.maxBytes = maxBytes;
    this.iterator = stream[Symbol.asyncIterator]();
  }

  private async fill(minimum: number): Promise<void> {
    while (this.available < minimum) {
      const next = await this.iterator.next();
      if (next.done) fail("tar archive ended before a complete entry was read");
      const value = Buffer.isBuffer(next.value) ? next.value : Buffer.from(next.value);
      this.totalBytes += value.byteLength;
      if (this.totalBytes > this.maxBytes) fail(`decompressed tar exceeds the ${this.maxBytes}-byte cap`);
      this.buffers.push(value);
      this.available += value.byteLength;
    }
  }

  async read(length: number): Promise<Buffer> {
    await this.fill(length);
    const output = Buffer.allocUnsafe(length);
    let written = 0;
    while (written < length) {
      const first = this.buffers[0] as Buffer;
      const take = Math.min(first.byteLength, length - written);
      first.copy(output, written, 0, take);
      written += take;
      this.available -= take;
      if (take === first.byteLength) this.buffers.shift();
      else this.buffers[0] = first.subarray(take);
    }
    return output;
  }

  async skip(length: number): Promise<void> {
    await this.fill(length);
    let remaining = length;
    while (remaining > 0) {
      const first = this.buffers[0] as Buffer;
      const take = Math.min(first.byteLength, remaining);
      remaining -= take;
      this.available -= take;
      if (take === first.byteLength) this.buffers.shift();
      else this.buffers[0] = first.subarray(take);
    }
  }
}

async function writeFileFromReader(reader: ByteReader, path: string, size: number): Promise<void> {
  await mkdir(dirname(path), { recursive: true });
  const handle = await open(path, "wx", 0o644);
  try {
    let remaining = size;
    while (remaining > 0) {
      const chunk = await reader.read(Math.min(64 * 1024, remaining));
      remaining -= chunk.byteLength;
      await handle.write(chunk);
    }
  } catch (error) {
    await handle.close();
    await rm(path, { force: true });
    throw error;
  }
  await handle.close();
}

async function extractTar(
  archive: string,
  outputDir: string,
  maxDecompressedBytes: number,
  maxEntries: number,
): Promise<void> {
  const gunzip = createGunzip();
  const pipelineDone = pipeline(createReadStream(archive), gunzip);
  const reader = new ByteReader(gunzip as AsyncIterable<Buffer>, maxDecompressedBytes);
  const seen = new Set<string>();
  const outputRoot = resolve(outputDir);
  let pendingPaxPath: string | undefined;
  let globalPaxPath: string | undefined;
  let pendingLongPath: string | undefined;
  let sawIndex = false;
  let zeroBlocks = 0;
  let entries = 0;
  try {
    for (;;) {
      const header = await reader.read(512);
      if (header.every((byte) => byte === 0)) {
        zeroBlocks += 1;
        if (zeroBlocks === 2) break;
        continue;
      }
      zeroBlocks = 0;
      verifyTarChecksum(header);
      entries += 1;
      if (entries > maxEntries) fail(`tar entry count exceeds the ${maxEntries}-entry cap`);
      const type = header[156] === 0 ? "0" : String.fromCharCode(header[156] as number);
      const size = tarOctal(header, 124, 12, "size");
      if (type === "L") {
        if (size > MAX_TAR_PATH_BYTES + 1) fail("GNU LongLink path exceeds its byte cap");
        pendingLongPath = (await reader.read(size)).toString("utf8").replace(/\0.*$/u, "");
      } else if (type === "x" || type === "g") {
        if (size > MAX_PAX_BYTES) fail("PAX header exceeds its byte cap");
        const paxPath = parsePaxPath(await reader.read(size));
        if (paxPath !== undefined) {
          if (type === "g") globalPaxPath = paxPath;
          else pendingPaxPath = paxPath;
        }
      } else {
        const relative = safeTarPath(pendingPaxPath ?? pendingLongPath ?? globalPaxPath ?? headerPath(header));
        pendingPaxPath = undefined;
        pendingLongPath = undefined;
        const destination = resolve(outputRoot, relative);
        if (destination !== outputRoot && !destination.startsWith(`${outputRoot}${sep}`)) fail(`tar entry escapes output directory: ${relative}`);
        if (seen.has(relative)) fail(`tar archive contains duplicate entry ${relative}`);
        seen.add(relative);
        if (type === "5") {
          if (size !== 0) fail(`directory entry ${relative} carries file data`);
          await mkdir(destination, { recursive: true });
        } else if (type === "0") {
          await writeFileFromReader(reader, destination, size);
          if (relative === "dist/index.html") sawIndex = true;
        } else {
          fail(`tar entry ${relative} has unsupported type ${JSON.stringify(type)}`);
        }
      }
      const padding = (512 - (size % 512)) % 512;
      if (padding > 0) await reader.skip(padding);
    }
    if (!sawIndex) fail("tar archive has no dist/index.html");
    await pipelineDone;
  } finally {
    if (!gunzip.destroyed) gunzip.destroy();
    await pipelineDone.catch(() => undefined);
  }
}

async function atomicallyReplaceDirectory(tempDir: string, outputDir: string): Promise<void> {
  const outputRoot = resolve(outputDir);
  const parent = dirname(outputRoot);
  await mkdir(parent, { recursive: true });
  let backup: string | undefined;
  try {
    await lstat(outputRoot);
    backup = await mkdtemp(join(parent, `.${basename(outputRoot)}.backup-`));
    await rm(backup, { recursive: true, force: true });
    await rename(outputRoot, backup);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  try {
    await rename(tempDir, outputRoot);
  } catch (error) {
    if (backup !== undefined) await rename(backup, outputRoot).catch(() => undefined);
    throw error;
  }
  if (backup !== undefined) await rm(backup, { recursive: true, force: true });
}

export async function extractVerifiedWebDist(options: {
  readonly archive: string;
  readonly outputDir: string;
  readonly sha256: string;
  readonly maxDecompressedBytes?: number;
  readonly maxEntries?: number;
}): Promise<void> {
  const info = await lstat(options.archive);
  if (!info.isFile() || info.isSymbolicLink()) fail("archive is not a regular file");
  if (info.size > MAX_ARCHIVE_BYTES) fail("archive exceeds the 512 MiB byte cap");
  const digest = await hashFile(options.archive);
  if (digest.sha256 !== options.sha256) fail(`archive SHA-256 mismatch, expected ${options.sha256}, got ${digest.sha256}`);
  const outputRoot = resolve(options.outputDir);
  const tempDir = await mkdtemp(join(dirname(outputRoot), `.${basename(outputRoot)}.tmp-`));
  try {
    await extractTar(options.archive, tempDir, options.maxDecompressedBytes ?? MAX_DECOMPRESSED_BYTES, options.maxEntries ?? MAX_TAR_ENTRIES);
    // The checkout owns apps/web and its source files. The signed archive owns only its dist/ subtree.
    // Swap that subtree atomically after the complete archive has passed every validation.
    await atomicallyReplaceDirectory(join(tempDir, "dist"), join(outputRoot, "dist"));
  } finally {
    await rm(tempDir, { recursive: true, force: true });
  }
}

if (isMainModule(import.meta.url)) {
  extractVerifiedWebDist(parseArgs(NodeProcess.argv.slice(2))).then(
    () => NodeProcess.stdout.write("extract-web-dist: OK\n"),
    (error: unknown) => {
      NodeProcess.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
      NodeProcess.exit(1);
    },
  );
}
