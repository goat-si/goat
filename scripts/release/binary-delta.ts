/**
 * The `G2DT` version 1 patch encoder of the release (the format and its applier: apps/desktop/src/updates/g2dt.ts; the Rust
 * half: crates/goat2-host-kit/src/delta_ota). The matcher makes the same decisions as diff.rs, 64-bit rolling hash
 * included, so both write the same op stream; only the zlib framing of it may differ. The goldens in
 * crates/goat2-host-kit/src/delta_ota/testdata/g2dt-interop.json hold both to that.
 */
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createDeflate } from "node:zlib";
import {
  DEFAULT_G2DT_LIMITS, G2DT_OP_ADD, G2DT_OP_COPY, G2DT_OP_INSERT, G2DT_ZLIB, encodeG2dtHeader, encodeVarint, type G2dtLimits,
} from "../../apps/desktop/src/updates/g2dt.ts";

const WINDOW = 32;
const MAX_SLOTS = 1 << 20;
const MIN_SLOTS = 1024;
const MAX_PROBES = 4;
const MAX_ADD_GAP = 4096;
const EMPTY = 0xffff_ffff;
// 0x9e3779b185ebca87, the rolling-hash multiplier, and 0xff51afd7ed558ccd, the slot mixer.
const ROLL_HI = 0x9e37_79b1;
const ROLL_LO = 0x85eb_ca87;
const MIX_HI = 0xff51_afd7;
const MIX_LO = 0xed55_8ccd;

/** The patch would break a size or op limit: this pair of files has no usable delta. */
export class DeltaTooLargeError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DeltaTooLargeError";
  }
}

export interface G2dtStats {
  readonly baseSize: number;
  readonly targetSize: number;
  readonly patchSize: number;
  readonly opCount: number;
}

/** The high 32 bits of the 64-bit product of two unsigned 32-bit integers. */
function mulHigh(a: number, b: number): number {
  const a0 = a & 0xffff;
  const a1 = a >>> 16;
  const b0 = b & 0xffff;
  const b1 = b >>> 16;
  const mid = a1 * b0 + ((a0 * b0) >>> 16);
  const low = a0 * b1 + (mid & 0xffff);
  return (a1 * b1 + (mid >>> 16) + (low >>> 16)) >>> 0;
}

/** A 64-bit value in two unsigned halves; `mul` and the rolling steps wrap modulo 2^64 like the Rust u64. */
class Hash64 {
  hi = 0;
  lo = 0;

  mul(hi: number, lo: number): void {
    const high = mulHigh(this.lo, lo) + Math.imul(this.hi, lo) + Math.imul(this.lo, hi);
    this.lo = Math.imul(this.lo, lo) >>> 0;
    this.hi = high >>> 0;
  }

  add(value: number): void {
    const sum = this.lo + value;
    if (sum > 0xffff_ffff) this.hi = (this.hi + 1) >>> 0;
    this.lo = sum >>> 0;
  }

  sub(hi: number, lo: number): void {
    const borrow = this.lo < lo ? 1 : 0;
    this.lo = (this.lo - lo) >>> 0;
    this.hi = (this.hi - hi - borrow) >>> 0;
  }

  window(bytes: Uint8Array, at: number): void {
    this.hi = 0;
    this.lo = 0;
    for (let i = at; i < at + WINDOW; i += 1) {
      this.mul(ROLL_HI, ROLL_LO);
      this.add(bytes[i] ?? 0);
    }
  }
}

const mixer = new Hash64();

function slotOf(hash: Hash64, mask: number): number {
  mixer.hi = hash.hi;
  mixer.lo = (hash.lo ^ (hash.hi >>> 1)) >>> 0;
  mixer.mul(MIX_HI, MIX_LO);
  return ((mixer.lo ^ (mixer.hi >>> 1)) & mask) >>> 0;
}

interface BaseIndex {
  readonly mask: number;
  readonly hi: Uint32Array;
  readonly lo: Uint32Array;
  readonly at: Uint32Array;
}

function buildIndex(base: Uint8Array): BaseIndex {
  const windows = Math.max(0, base.length - (WINDOW - 1));
  const wanted = Math.min(MAX_SLOTS, Math.max(MIN_SLOTS, Math.max(1, Math.floor(windows / 16)) * 2));
  let slots = MIN_SLOTS;
  while (slots < wanted) slots *= 2;
  const mask = slots - 1;
  const stride = Math.max(16, Math.floor(windows / Math.max(1, slots / 2)));
  const index: BaseIndex = { mask, hi: new Uint32Array(slots), lo: new Uint32Array(slots), at: new Uint32Array(slots).fill(EMPTY) };
  const hash = new Hash64();
  for (let pos = 0; pos + WINDOW <= base.length; pos += stride) {
    hash.window(base, pos);
    const start = slotOf(hash, mask);
    for (let probe = 0; probe < MAX_PROBES; probe += 1) {
      const slot = (start + probe) & mask;
      if (index.at[slot] === EMPTY) {
        index.hi[slot] = hash.hi;
        index.lo[slot] = hash.lo;
        index.at[slot] = pos;
        break;
      }
      if (index.hi[slot] === hash.hi && index.lo[slot] === hash.lo) break;
    }
  }
  return index;
}

function sameWindow(base: Uint8Array, at: number, target: Uint8Array, from: number): boolean {
  if (at + WINDOW > base.length) return false;
  for (let i = 0; i < WINDOW; i += 1) if (base[at + i] !== target[from + i]) return false;
  return true;
}

function findMatch(index: BaseIndex, base: Uint8Array, target: Uint8Array, from: number, hash: Hash64): number {
  const start = slotOf(hash, index.mask);
  for (let probe = 0; probe < MAX_PROBES; probe += 1) {
    const slot = (start + probe) & index.mask;
    const at = index.at[slot] ?? EMPTY;
    if (at === EMPTY) return -1;
    if (index.hi[slot] === hash.hi && index.lo[slot] === hash.lo && sameWindow(base, at, target, from)) return at;
  }
  return -1;
}

interface Match {
  readonly target: number;
  readonly base: number;
  len: number;
}

function collectMatches(base: Uint8Array, target: Uint8Array, maxOps: number): Match[] {
  const index = buildIndex(base);
  // What the byte leaving the window contributes: byte * multiplier^31.
  const power = new Hash64();
  power.lo = 1;
  for (let i = 0; i < WINDOW - 1; i += 1) power.mul(ROLL_HI, ROLL_LO);
  const outHi = new Uint32Array(256);
  const outLo = new Uint32Array(256);
  for (let byte = 0; byte < 256; byte += 1) {
    const term = new Hash64();
    term.lo = byte;
    term.mul(power.hi, power.lo);
    outHi[byte] = term.hi;
    outLo[byte] = term.lo;
  }

  const matches: Match[] = [];
  let emitted = 0;
  let pos = 0;
  const hash = new Hash64();
  hash.window(target, 0);
  while (pos + WINDOW <= target.length) {
    const found = findMatch(index, base, target, pos, hash);
    if (found >= 0) {
      let targetStart = pos;
      let baseStart = found;
      while (targetStart > emitted && baseStart > 0 && target[targetStart - 1] === base[baseStart - 1]) {
        targetStart -= 1;
        baseStart -= 1;
      }
      let targetEnd = pos + WINDOW;
      let baseEnd = found + WINDOW;
      while (targetEnd < target.length && baseEnd < base.length && target[targetEnd] === base[baseEnd]) {
        targetEnd += 1;
        baseEnd += 1;
      }
      const previous = matches[matches.length - 1];
      if (previous !== undefined && previous.target + previous.len === targetStart && previous.base + previous.len === baseStart) {
        previous.len += targetEnd - targetStart;
      } else {
        matches.push({ target: targetStart, base: baseStart, len: targetEnd - targetStart });
        if (matches.length > maxOps) throw new DeltaTooLargeError(`more than ${maxOps} delta ops`);
      }
      emitted = targetEnd;
      pos = targetEnd;
      if (pos + WINDOW <= target.length) hash.window(target, pos);
      continue;
    }
    if (pos + WINDOW < target.length) {
      const leaving = target[pos] ?? 0;
      hash.sub(outHi[leaving] ?? 0, outLo[leaving] ?? 0);
      hash.mul(ROLL_HI, ROLL_LO);
      hash.add(target[pos + WINDOW] ?? 0);
    }
    pos += 1;
  }
  return matches;
}

/** The op stream as a list of chunks: literals stay views of `target`, so nothing the size of a release is copied. */
class OpWriter {
  readonly chunks: Uint8Array[] = [];
  count = 0;
  bytes = 0;
  private pending: number[] = [];
  private readonly limits: G2dtLimits;

  constructor(limits: G2dtLimits) {
    this.limits = limits;
  }

  private header(op: number, ...values: readonly number[]): void {
    this.count += 1;
    if (this.count > this.limits.maxOps) throw new DeltaTooLargeError(`more than ${this.limits.maxOps} delta ops`);
    this.pending.push(op);
    for (const value of values) encodeVarint(value, this.pending);
    if (this.pending.length >= 16 * 1024) this.flush();
  }

  private literal(bytes: Uint8Array): void {
    this.flush();
    this.chunks.push(bytes);
    this.bytes += bytes.length;
    if (this.bytes > this.limits.maxDecompressedBytes) throw new DeltaTooLargeError("the delta op stream is too large");
  }

  copy(baseAt: number, len: number): void {
    this.header(G2DT_OP_COPY, baseAt, len);
  }

  insert(literal: Uint8Array): void {
    this.header(G2DT_OP_INSERT, literal.length);
    this.literal(literal);
  }

  add(base: Uint8Array, baseAt: number, target: Uint8Array): void {
    this.header(G2DT_OP_ADD, baseAt, target.length);
    const residual = new Uint8Array(target.length);
    for (let i = 0; i < target.length; i += 1) residual[i] = (target[i] ?? 0) - (base[baseAt + i] ?? 0);
    this.literal(residual);
  }

  flush(): void {
    if (this.pending.length === 0) return;
    this.chunks.push(Uint8Array.from(this.pending));
    this.bytes += this.pending.length;
    this.pending = [];
  }
}

/** The uncompressed op stream that turns `base` into `target`. */
export function encodeG2dtOps(base: Uint8Array, target: Uint8Array, limits: G2dtLimits = DEFAULT_G2DT_LIMITS): OpWriter {
  const ops = new OpWriter(limits);
  if (target.length === 0) return ops;
  if (Buffer.compare(base, target) === 0) {
    ops.copy(0, target.length);
  } else if (base.length < WINDOW || target.length < WINDOW) {
    ops.insert(target);
  } else {
    let cursor = 0;
    let previous: Match | undefined;
    for (const match of collectMatches(base, target, limits.maxOps)) {
      if (match.target > cursor) {
        const gap = target.subarray(cursor, match.target);
        const gapBase = previous === undefined ? -1 : previous.base + previous.len;
        const aligned = previous !== undefined && previous.base - previous.target === match.base - match.target;
        if (aligned && gap.length <= MAX_ADD_GAP && gapBase + gap.length === match.base) ops.add(base, gapBase, gap);
        else ops.insert(gap);
      }
      ops.copy(match.base, match.len);
      cursor = match.target + match.len;
      previous = match;
    }
    if (cursor < target.length) ops.insert(target.subarray(cursor));
  }
  ops.flush();
  return ops;
}

async function deflateChunks(chunks: readonly Uint8Array[], maxBytes: number): Promise<Buffer> {
  const deflate = createDeflate({ level: 6, chunkSize: 256 * 1024 });
  const out: Buffer[] = [];
  let size = 0;
  let failure: Error | undefined;
  deflate.on("data", (chunk: Buffer) => {
    size += chunk.length;
    if (size > maxBytes) deflate.destroy(new DeltaTooLargeError(`the patch is larger than ${maxBytes} bytes`));
    else out.push(chunk);
  });
  const ended = once(deflate, "end").catch((error: unknown) => {
    failure = error instanceof Error ? error : new Error(String(error));
  });
  for (const chunk of chunks) {
    for (let at = 0; at < chunk.length && failure === undefined; at += 1024 * 1024) {
      if (!deflate.write(chunk.subarray(at, at + 1024 * 1024))) await Promise.race([once(deflate, "drain").catch(() => undefined), ended]);
    }
    if (failure !== undefined) break;
  }
  if (failure === undefined) deflate.end();
  await ended;
  if (failure !== undefined) throw failure;
  return Buffer.concat(out, size);
}

/**
 * Builds a `G2DT` patch from `base` to `target`. Throws [DeltaTooLargeError] as soon as it would pass `maxPatchBytes` (or
 * another limit), without finishing the compression.
 */
export async function createG2dtPatch(
  base: Uint8Array,
  target: Uint8Array,
  options: { readonly maxPatchBytes?: number; readonly limits?: G2dtLimits } = {},
): Promise<{ readonly patch: Buffer; readonly stats: G2dtStats }> {
  const limits = options.limits ?? DEFAULT_G2DT_LIMITS;
  if (base.length > limits.maxBaseBytes) throw new DeltaTooLargeError(`the base is larger than ${limits.maxBaseBytes} bytes`);
  if (target.length > limits.maxOutputBytes) throw new DeltaTooLargeError(`the target is larger than ${limits.maxOutputBytes} bytes`);
  const maxPatch = Math.min(limits.maxPatchBytes, options.maxPatchBytes ?? limits.maxPatchBytes);
  const ops = encodeG2dtOps(base, target, limits);
  const payload = await deflateChunks(ops.chunks, maxPatch - 104);
  const header = encodeG2dtHeader({
    compression: G2DT_ZLIB,
    baseSha256: createHash("sha256").update(base).digest(),
    baseSize: base.length,
    targetSha256: createHash("sha256").update(target).digest(),
    targetSize: target.length,
    opCount: ops.count,
    payloadLen: payload.length,
  });
  const patch = Buffer.concat([header, payload]);
  return { patch, stats: { baseSize: base.length, targetSize: target.length, patchSize: patch.length, opCount: ops.count } };
}
