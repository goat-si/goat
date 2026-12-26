#!/usr/bin/env node
/** Safely verify and extract the signed channel-safe web tar archive. */
import { createHash } from "node:crypto";
import { createReadStream, createWriteStream } from "node:fs";
import { lstat, mkdir, rm } from "node:fs/promises";
import { dirname, resolve, sep } from "node:path";
import { Readable } from "node:stream";
import { createGunzip } from "node:zlib";
import { isMainModule } from "./release-types.ts";

const SHA256_RE = /^[0-9a-f]{64}$/u;
const MAX_ARCHIVE_BYTES = 512 * 1024 * 1024;

function fail(message: string): never {
  throw new Error(`extract-web-dist: ${message}`);
}

function take(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index + 1];
  if (value === undefined || value.startsWith("--")) fail(`${flag} requires a value`);
  return value;
}

function parseArgs(argv: readonly string[]): { readonly archive: string; readonly outputDir: string; readonly sha256: string } {
  let archive = "";
  let outputDir = "";
  let sha256 = "";
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--archive") { archive = take(argv, i, arg); i += 1; }
    else if (arg === "--output-dir") { outputDir = take(argv, i, arg); i += 1; }
    else if (arg === "--sha256") { sha256 = take(argv, i, arg); i += 1; }
    else fail(`unknown argument ${String(arg)}`);
  }
  if (!archive || !outputDir || !SHA256_RE.test(sha256)) fail("--archive, --output-dir and a 64-character --sha256 are required");
  return { archive, outputDir, sha256 };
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

function tarSize(header: Buffer): number {
  const raw = tarString(header, 124, 12);
  if (!/^[0-7]+$/u.test(raw)) fail(`tar entry has an invalid size field ${JSON.stringify(raw)}`);
  const size = Number.parseInt(raw, 8);
  if (!Number.isSafeInteger(size) || size < 0) fail("tar entry size is outside the safe integer range");
  return size;
}

function safeTarPath(header: Buffer): string {
  const name = tarString(header, 0, 100);
  const prefix = tarString(header, 345, 155);
  const rawPath = prefix ? `${prefix}/${name}` : name;
  const path = rawPath.endsWith("/") ? rawPath.slice(0, -1) : rawPath;
  if (!path || path.startsWith("/") || path.includes("\\")) fail(`unsafe tar path ${JSON.stringify(rawPath)}`);
  const parts = path.split("/");
  if (parts.some((part) => part === "" || part === "." || part === "..")) fail(`unsafe tar path ${JSON.stringify(rawPath)}`);
  if (parts[0] !== "dist") fail(`tar entry ${JSON.stringify(rawPath)} is outside dist/`);
  return path;
}

class ByteReader {
  private readonly iterator: AsyncIterator<Buffer>;
  private buffers: Buffer[] = [];
  private available = 0;

  constructor(stream: AsyncIterable<Buffer>) {
    this.iterator = stream[Symbol.asyncIterator]();
  }

  private async fill(minimum: number): Promise<void> {
    while (this.available < minimum) {
      const next = await this.iterator.next();
      if (next.done) fail("tar archive ended before a complete entry was read");
      const value = Buffer.isBuffer(next.value) ? next.value : Buffer.from(next.value);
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
  const stream = createWriteStream(path, { flags: "wx", mode: 0o644 });
  try {
    let remaining = size;
    while (remaining > 0) {
      const chunk = await reader.read(Math.min(64 * 1024, remaining));
      remaining -= chunk.byteLength;
      if (!stream.write(chunk)) await new Promise<void>((resolvePromise) => stream.once("drain", resolvePromise));
    }
    await new Promise<void>((resolvePromise, reject) => {
      stream.once("error", reject);
      stream.end(resolvePromise);
    });
  } catch (error) {
    stream.destroy();
    await rm(path, { force: true });
    throw error;
  }
}

async function extractTar(archive: string, outputDir: string): Promise<void> {
  const reader = new ByteReader(Readable.from(createReadStream(archive).pipe(createGunzip())) as AsyncIterable<Buffer>);
  const seen = new Set<string>();
  const outputRoot = resolve(outputDir);
  let sawIndex = false;
  let zeroBlocks = 0;
  for (;;) {
    const header = await reader.read(512);
    if (header.every((byte) => byte === 0)) {
      zeroBlocks += 1;
      if (zeroBlocks === 2) break;
      continue;
    }
    zeroBlocks = 0;
    const relative = safeTarPath(header);
    if (seen.has(relative)) fail(`tar archive contains duplicate entry ${relative}`);
    seen.add(relative);
    const type = header[156] === 0 ? "0" : String.fromCharCode(header[156] as number);
    const destination = resolve(outputRoot, relative);
    if (destination !== outputRoot && !destination.startsWith(`${outputRoot}${sep}`)) fail(`tar entry escapes output directory: ${relative}`);
    const size = tarSize(header);
    if (type === "5") {
      if (size !== 0) fail(`directory entry ${relative} carries file data`);
      await mkdir(destination, { recursive: true });
    } else if (type === "0") {
      await writeFileFromReader(reader, destination, size);
      if (relative === "dist/index.html") sawIndex = true;
    } else {
      fail(`tar entry ${relative} has unsupported type ${JSON.stringify(type)}`);
    }
    const padding = (512 - (size % 512)) % 512;
    if (padding > 0) await reader.skip(padding);
  }
  if (!sawIndex) fail("tar archive has no dist/index.html");
}

export async function extractVerifiedWebDist(options: { readonly archive: string; readonly outputDir: string; readonly sha256: string }): Promise<void> {
  const info = await lstat(options.archive);
  if (!info.isFile() || info.isSymbolicLink()) fail("archive is not a regular file");
  if (info.size > MAX_ARCHIVE_BYTES) fail("archive exceeds the 512 MiB byte cap");
  const digest = await hashFile(options.archive);
  if (digest.sha256 !== options.sha256) fail(`archive SHA-256 mismatch, expected ${options.sha256}, got ${digest.sha256}`);
  await extractTar(options.archive, options.outputDir);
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

