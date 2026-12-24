// The `G2DT` version 1 binary patch: format and streaming applier (Rust: crates/goat2-host-kit/src/delta_ota). It imports
// Node built-ins only: the release (scripts/release/binary-delta.ts) checks every patch it publishes with this code, from a
// checkout without installed packages.
import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { lstat, open, rm, type FileHandle } from "node:fs/promises";
import { createInflate } from "node:zlib";

/** The delta cannot be used; the full installer can. */
export class DeltaFallback extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DeltaFallback";
  }
}

export const G2DT_HEADER_LEN = 104;
export const G2DT_OP_COPY = 0x01;
export const G2DT_OP_INSERT = 0x02;
export const G2DT_OP_ADD = 0x03;
export const G2DT_UNCOMPRESSED = 0;
export const G2DT_ZLIB = 1;

const MAGIC = Buffer.from("G2DT");
const VERSION = 1;
const CHUNK = 64 * 1024;
const BASE_WINDOW = 256 * 1024;
const OUT_BUFFER = 1024 * 1024;
/** An op tag and two varints of at most 10 bytes. */
const MAX_OP_HEAD = 21;

export interface G2dtLimits {
  readonly maxBaseBytes: number;
  readonly maxOutputBytes: number;
  readonly maxPatchBytes: number;
  readonly maxDecompressedBytes: number;
  readonly maxOps: number;
}

const MIB = 1024 * 1024;
/** Equal to DeltaLimits::default in delta_ota/mod.rs. */
export const DEFAULT_G2DT_LIMITS: G2dtLimits = {
  maxBaseBytes: 512 * MIB,
  maxOutputBytes: 512 * MIB,
  maxPatchBytes: 256 * MIB,
  maxDecompressedBytes: 528 * MIB,
  maxOps: 1_000_000,
};

export interface G2dtHeader {
  readonly compression: number;
  readonly baseSha256: Buffer;
  readonly baseSize: number;
  readonly targetSha256: Buffer;
  readonly targetSize: number;
  readonly opCount: number;
  readonly payloadLen: number;
}

export function encodeG2dtHeader(header: G2dtHeader): Buffer {
  const out = Buffer.alloc(G2DT_HEADER_LEN);
  MAGIC.copy(out, 0);
  out.writeUInt16LE(VERSION, 4);
  out[6] = header.compression;
  header.baseSha256.copy(out, 8);
  out.writeBigUInt64LE(BigInt(header.baseSize), 40);
  header.targetSha256.copy(out, 48);
  out.writeBigUInt64LE(BigInt(header.targetSize), 80);
  out.writeBigUInt64LE(BigInt(header.opCount), 88);
  out.writeBigUInt64LE(BigInt(header.payloadLen), 96);
  return out;
}

export function decodeG2dtHeader(bytes: Buffer): G2dtHeader {
  if (bytes.length !== G2DT_HEADER_LEN) throw new DeltaFallback("truncated delta header");
  if (!bytes.subarray(0, 4).equals(MAGIC)) throw new DeltaFallback("invalid delta header magic bytes");
  const version = bytes.readUInt16LE(4);
  if (version !== VERSION) throw new DeltaFallback(`unsupported delta format version: ${version}`);
  const compression = bytes[6] ?? -1;
  if (compression !== G2DT_UNCOMPRESSED && compression !== G2DT_ZLIB) throw new DeltaFallback(`unsupported delta compression kind: ${compression}`);
  if (bytes[7] !== 0) throw new DeltaFallback("unsupported delta header flags");
  const size = (at: number): number => {
    const value = bytes.readBigUInt64LE(at);
    if (value > BigInt(Number.MAX_SAFE_INTEGER)) throw new DeltaFallback("delta header size is out of range");
    return Number(value);
  };
  return {
    compression,
    baseSha256: Buffer.from(bytes.subarray(8, 40)),
    baseSize: size(40),
    targetSha256: Buffer.from(bytes.subarray(48, 80)),
    targetSize: size(80),
    opCount: size(88),
    payloadLen: size(96),
  };
}

/** Appends `value` as a canonical unsigned LEB128 varint. */
export function encodeVarint(value: number, out: number[]): void {
  let rest = value;
  while (rest >= 0x80) {
    out.push((rest % 0x80) | 0x80);
    rest = Math.floor(rest / 0x80);
  }
  out.push(rest);
}

async function openRegular(path: string, label: string): Promise<FileHandle> {
  const info = await lstat(path);
  if (!info.isFile()) throw new DeltaFallback(`${label} is not a regular file`);
  const handle = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
  try {
    if (!(await handle.stat()).isFile()) throw new DeltaFallback(`${label} is not a regular file`);
    return handle;
  } catch (error) {
    await handle.close();
    throw error;
  }
}

async function hashHandle(handle: FileHandle, size: number, label: string): Promise<Buffer> {
  const hash = createHash("sha256");
  const buffer = Buffer.allocUnsafe(OUT_BUFFER);
  let at = 0;
  for (;;) {
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, at);
    if (bytesRead === 0) break;
    at += bytesRead;
    if (at > size) break;
    hash.update(buffer.subarray(0, bytesRead));
  }
  if (at !== size) throw new DeltaFallback(`${label} changed while it was read`);
  return hash.digest();
}

/** The op stream, decompressed as it is read; every byte counts against the limit before it is used. */
class OpReader {
  private chunk: Buffer = Buffer.alloc(0);
  private at = 0;
  private ended = false;
  private total = 0;
  private readonly source: AsyncIterator<Buffer>;
  private readonly maxBytes: number;

  constructor(source: AsyncIterator<Buffer>, maxBytes: number) {
    this.source = source;
    this.maxBytes = maxBytes;
  }

  available(): number {
    return this.chunk.length - this.at;
  }

  private async more(): Promise<boolean> {
    if (this.ended) return false;
    const next = await this.source.next();
    if (next.done === true) {
      this.ended = true;
      return false;
    }
    this.total += next.value.length;
    if (this.total > this.maxBytes) throw new DeltaFallback("delta decompressed limit exceeded");
    this.chunk = this.available() === 0 ? next.value : Buffer.concat([this.chunk.subarray(this.at), next.value]);
    this.at = 0;
    return true;
  }

  /** Buffers a whole op head, or what is left of the stream. */
  async fillHead(): Promise<void> {
    while (this.available() < MAX_OP_HEAD && (await this.more()));
  }

  byte(): number {
    const value = this.chunk[this.at];
    if (value === undefined) throw new DeltaFallback("truncated delta op stream");
    this.at += 1;
    return value;
  }

  varint(): number {
    let value = 0;
    let scale = 1;
    for (let i = 0; i < 10; i += 1) {
      const byte = this.byte();
      value += (byte & 0x7f) * scale;
      if (byte < 0x80) {
        if (i > 0 && byte === 0) throw new DeltaFallback("non-canonical varint in the delta op stream");
        if (!Number.isSafeInteger(value)) throw new DeltaFallback("delta op value is out of range");
        return value;
      }
      scale *= 0x80;
    }
    throw new DeltaFallback("varint exceeded 10 bytes in the delta op stream");
  }

  /** At most `max` literal bytes, valid until the next read. */
  async take(max: number): Promise<Buffer> {
    if (this.available() === 0 && !(await this.more())) throw new DeltaFallback("truncated delta op stream");
    const part = this.chunk.subarray(this.at, this.at + max);
    this.at += part.length;
    return part;
  }

  async assertEnd(): Promise<void> {
    if (this.available() > 0 || (await this.more())) throw new DeltaFallback("trailing bytes in the delta op stream");
  }
}

async function* payloadChunks(patch: FileHandle, header: G2dtHeader): AsyncGenerator<Buffer> {
  const source = patch.createReadStream({ start: G2DT_HEADER_LEN, autoClose: false, highWaterMark: CHUNK });
  if (header.compression === G2DT_UNCOMPRESSED) {
    yield* source as AsyncIterable<Buffer>;
    return;
  }
  const inflate = createInflate({ chunkSize: CHUNK });
  source.on("error", (error) => inflate.destroy(error));
  source.pipe(inflate);
  try {
    yield* inflate as AsyncIterable<Buffer>;
    // zlib stops at the end of its stream (Adler-32 checked): bytes after it are not part of the patch.
    if (inflate.bytesWritten !== header.payloadLen) throw new DeltaFallback("trailing compressed bytes in the delta payload");
  } finally {
    source.unpipe(inflate);
    source.destroy();
    inflate.destroy();
  }
}

/** Random reads of the base through one buffer, so runs of short ops do not cost a system call each. */
class BaseReader {
  private readonly window = Buffer.allocUnsafe(BASE_WINDOW);
  private start = 0;
  private len = 0;
  private readonly handle: FileHandle;

  constructor(handle: FileHandle) {
    this.handle = handle;
  }

  async read(at: number, max: number): Promise<Buffer> {
    if (at < this.start || at >= this.start + this.len) {
      const { bytesRead } = await this.handle.read(this.window, 0, BASE_WINDOW, at);
      if (bytesRead === 0) throw new DeltaFallback("unexpected end of the base file");
      this.start = at;
      this.len = bytesRead;
    }
    const from = at - this.start;
    return this.window.subarray(from, Math.min(this.len, from + max));
  }
}

class TargetWriter {
  readonly sha256 = createHash("sha256");
  readonly sha512 = createHash("sha512");
  written = 0;
  private readonly buffer = Buffer.allocUnsafe(OUT_BUFFER);
  private used = 0;
  private readonly handle: FileHandle;

  constructor(handle: FileHandle) {
    this.handle = handle;
  }

  /** Room for at most `max` bytes; the caller fills it and calls [advance]. */
  async room(max: number): Promise<Buffer> {
    if (this.used === OUT_BUFFER) await this.flush();
    return this.buffer.subarray(this.used, Math.min(OUT_BUFFER, this.used + max));
  }

  advance(len: number): void {
    this.used += len;
    this.written += len;
  }

  async flush(): Promise<void> {
    const bytes = this.buffer.subarray(0, this.used);
    this.sha256.update(bytes);
    this.sha512.update(bytes);
    for (let at = 0; at < bytes.length;) at += (await this.handle.write(bytes, at, bytes.length - at)).bytesWritten;
    this.used = 0;
  }
}

async function applyOps(ops: OpReader, base: BaseReader, out: TargetWriter, header: G2dtHeader): Promise<void> {
  for (let i = 0; i < header.opCount; i += 1) {
    if (ops.available() < MAX_OP_HEAD) await ops.fillHead();
    const op = ops.byte();
    if (op !== G2DT_OP_COPY && op !== G2DT_OP_INSERT && op !== G2DT_OP_ADD) throw new DeltaFallback(`unknown delta opcode: ${op}`);
    let at = op === G2DT_OP_INSERT ? 0 : ops.varint();
    let left = ops.varint();
    if (left === 0) throw new DeltaFallback("zero-length delta op");
    if (op !== G2DT_OP_INSERT && at + left > header.baseSize) throw new DeltaFallback("delta op reads past the base file");
    if (out.written + left > header.targetSize) throw new DeltaFallback("delta op writes past the target size");
    while (left > 0) {
      const room = await out.room(left);
      let len: number;
      if (op === G2DT_OP_INSERT) {
        len = (await ops.take(room.length)).copy(room);
      } else {
        const from = await base.read(at, room.length);
        if (op === G2DT_OP_COPY) {
          len = from.copy(room);
        } else {
          const residual = await ops.take(from.length);
          len = residual.length;
          for (let k = 0; k < len; k += 1) room[k] = (from[k] ?? 0) + (residual[k] ?? 0);
        }
        at += len;
      }
      out.advance(len);
      left -= len;
    }
  }
}

export interface G2dtPins {
  readonly patchSha256: string;
  readonly patchSize: number;
  readonly baseSha256: string;
  readonly targetSha256: string;
  readonly targetSize: number;
}

/**
 * Rebuilds the target at `outPath` (a new file, mode 0600) from the base and the patch. The patch digest is checked before
 * anything is decompressed, the base digest before anything is written, and the target size and digest before this returns.
 * Memory use does not depend on the file sizes. Every failure removes `outPath` and throws; format and digest problems are
 * [DeltaFallback].
 */
export async function applyG2dtPatch(input: {
  readonly basePath: string;
  readonly patchPath: string;
  readonly outPath: string;
  readonly pins: G2dtPins;
  readonly limits?: G2dtLimits;
}): Promise<{ readonly size: number; readonly sha256: string; readonly sha512: string }> {
  const { pins } = input;
  const limits = input.limits ?? DEFAULT_G2DT_LIMITS;
  const handles: FileHandle[] = [];
  let created = false;
  let done = false;
  try {
    const patch = await openRegular(input.patchPath, "the delta patch");
    handles.push(patch);
    const patchSize = (await patch.stat()).size;
    if (patchSize > limits.maxPatchBytes) throw new DeltaFallback("the delta patch exceeds the size limit");
    if (patchSize !== pins.patchSize) throw new DeltaFallback("the delta patch size does not match its descriptor");
    if ((await hashHandle(patch, patchSize, "the delta patch")).toString("hex") !== pins.patchSha256) {
      throw new DeltaFallback("the delta patch digest does not match its descriptor");
    }
    const head = Buffer.alloc(G2DT_HEADER_LEN);
    const { bytesRead } = await patch.read(head, 0, G2DT_HEADER_LEN, 0);
    const header = decodeG2dtHeader(head.subarray(0, bytesRead));
    if (header.baseSize > limits.maxBaseBytes || header.targetSize > limits.maxOutputBytes || header.opCount > limits.maxOps) {
      throw new DeltaFallback("the delta exceeds a resource limit");
    }
    if (G2DT_HEADER_LEN + header.payloadLen !== patchSize) throw new DeltaFallback("the delta payload length does not match the patch");
    if (header.baseSha256.toString("hex") !== pins.baseSha256) throw new DeltaFallback("the delta names another base file");
    if (header.targetSize !== pins.targetSize || header.targetSha256.toString("hex") !== pins.targetSha256) {
      throw new DeltaFallback("the delta names another target size or digest");
    }

    const base = await openRegular(input.basePath, "the base file");
    handles.push(base);
    if ((await base.stat()).size !== header.baseSize) throw new DeltaFallback("the base file size does not match the delta");
    if ((await hashHandle(base, header.baseSize, "the base file")).toString("hex") !== pins.baseSha256) {
      throw new DeltaFallback("the base file does not match the delta");
    }

    const target = await open(input.outPath, constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY | (constants.O_NOFOLLOW ?? 0), 0o600);
    handles.push(target);
    created = true;
    const out = new TargetWriter(target);
    const payload = payloadChunks(patch, header);
    try {
      const ops = new OpReader(payload, limits.maxDecompressedBytes);
      await applyOps(ops, new BaseReader(base), out, header);
      await ops.assertEnd();
    } catch (error) {
      if (error instanceof Error && "code" in error && String(error.code).startsWith("Z_")) throw new DeltaFallback(`corrupt delta payload (${String(error.code)})`);
      throw error;
    } finally {
      await payload.return(undefined);
    }
    await out.flush();
    const sha256 = out.sha256.digest("hex");
    if (out.written !== pins.targetSize || sha256 !== pins.targetSha256) throw new DeltaFallback("the rebuilt file does not match the delta target");
    await target.sync();
    done = true;
    return { size: out.written, sha256, sha512: out.sha512.digest("hex") };
  } finally {
    for (const handle of handles.reverse()) await handle.close().catch(() => undefined);
    if (created && !done) await rm(input.outPath, { force: true });
  }
}
