// Zero-dependency pure-TypeScript RFC 8878 Zstandard decompressor with formatted dictionary
// (0xEC30A437) support, 8 MiB window cap, and strict output-size bounds (Part 14 P14-3).
// Platform-neutral ESNext only: no DOM, Node, React, or external dependencies.

const ZSTD_MAGIC = 0xfd2fb528;
const DICT_MAGIC = 0xec30a437;
const MAX_BLOCK_SIZE = 128 * 1024;
export const ZSTD_WINDOW_LOG_MAX = 23;

const LL_DEFAULT_NORM = new Int16Array([
  4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
  -1, -1, -1, -1,
]);
const OF_DEFAULT_NORM = new Int16Array([
  1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
]);
const ML_DEFAULT_NORM = new Int16Array([
  1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
  1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
]);

const LL_BASE = new Int32Array([
  0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64,
  128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536,
]);
const LL_BITS = new Uint8Array([
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11,
  12, 13, 14, 15, 16,
]);

const ML_BASE = new Int32Array([
  3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
  29, 30, 31, 32, 33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027, 2051,
  4099, 8195, 16387, 32771, 65539,
]);
const ML_BITS = new Uint8Array([
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
]);

interface FseTable {
  readonly log: number;
  readonly symbol: Uint8Array;
  readonly numBits: Uint8Array;
  readonly baseline: Uint16Array;
}

interface HufTable {
  readonly maxBits: number;
  readonly symbol: Uint8Array;
  readonly numBits: Uint8Array;
}

export interface ParsedZstdDict {
  readonly id: number;
  readonly huf: HufTable;
  readonly of: FseTable;
  readonly ml: FseTable;
  readonly ll: FseTable;
  readonly rep0: number;
  readonly rep1: number;
  readonly rep2: number;
  readonly content: Uint8Array;
}

export interface ZstdDecodeOptions {
  readonly dict?: ParsedZstdDict;
  readonly maxOutputBytes: number;
  readonly expectedOutputBytes?: number;
  readonly maxWindowLog?: number;
}

const EMPTY_U8 = new Uint8Array(0);
// Reused synchronous scratch buffer for literal decompression (JS is single-threaded, avoids 128 KiB/frame GC).
const SHARED_LIT_BUF = new Uint8Array(MAX_BLOCK_SIZE);

function u16le(b: Uint8Array, i: number): number {
  return ((b[i] ?? 0) | ((b[i + 1] ?? 0) << 8)) >>> 0;
}

function u32le(b: Uint8Array, i: number): number {
  return ((b[i] ?? 0) | ((b[i + 1] ?? 0) << 8) | ((b[i + 2] ?? 0) << 16) | ((b[i + 3] ?? 0) << 24)) >>> 0;
}

function buildRleFseTable(symbol: number): FseTable {
  const sym = new Uint8Array(1);
  sym[0] = symbol;
  return {
    log: 0,
    symbol: sym,
    numBits: new Uint8Array(1),
    baseline: new Uint16Array(1),
  };
}

function buildFseTable(norm: Int16Array, maxSymbol: number, log: number): FseTable {
  const size = 1 << log;
  const mask = size - 1;
  const step = (size >>> 1) + (size >>> 3) + 3;
  const symbol = new Uint8Array(size);
  const numBits = new Uint8Array(size);
  const baseline = new Uint16Array(size);
  const nextState = new Uint16Array(maxSymbol + 1);

  let highThreshold = size - 1;
  for (let s = 0; s <= maxSymbol; s++) {
    const n = (norm[s] ?? 0);
    if (n === -1) {
      symbol[highThreshold--] = s;
      nextState[s] = 1;
    } else if (n > 0) {
      nextState[s] = n;
    }
  }

  let pos = 0;
  for (let s = 0; s <= maxSymbol; s++) {
    const count = (norm[s] ?? 0);
    if (count <= 0) continue;
    for (let i = 0; i < count; i++) {
      symbol[pos] = s;
      do {
        pos = (pos + step) & mask;
      } while (pos > highThreshold);
    }
  }
  if (pos !== 0) throw new Error("zstd: invalid FSE distribution");

  for (let i = 0; i < size; i++) {
    const s = (symbol[i] ?? 0);
    const ns = (nextState[s] ?? 0);
    nextState[s] = ns + 1;
    const nb = log - (31 - Math.clz32(ns));
    numBits[i] = nb;
    baseline[i] = (ns << nb) - size;
  }

  return { log, symbol, numBits, baseline };
}

const PREDEFINED_LL = buildFseTable(LL_DEFAULT_NORM, 35, 6);
const PREDEFINED_OF = buildFseTable(OF_DEFAULT_NORM, 28, 5);
const PREDEFINED_ML = buildFseTable(ML_DEFAULT_NORM, 52, 6);

function readFseTable(
  buf: Uint8Array,
  start: number,
  end: number,
  maxSymbolLimit: number,
  maxLog: number,
): { table: FseTable; nextPos: number } {
  if (start >= end) throw new Error("zstd: truncated FSE header");
  let bytePos = start;
  let bitPos = 0;

  const ensureBits = (needed: number): number => {
    let val = 0;
    let shift = 0;
    let p = bytePos;
    let bp = bitPos;
    while (shift < needed) {
      if (p >= end) break;
      const avail = 8 - bp;
      const take = Math.min(avail, needed - shift);
      val |= (((buf[p] ?? 0) >>> bp) & ((1 << take) - 1)) << shift;
      shift += take;
      bp += take;
      if (bp === 8) {
        bp = 0;
        p++;
      }
    }
    return val >>> 0;
  };

  const consumeBits = (n: number) => {
    bitPos += n;
    bytePos += bitPos >>> 3;
    bitPos &= 7;
    if (bytePos > end || (bytePos === end && bitPos > 0)) {
      throw new Error("zstd: FSE header overrun");
    }
  };

  const accuracyLog = (ensureBits(4) & 0xf) + 5;
  consumeBits(4);
  if (accuracyLog > maxLog) throw new Error("zstd: FSE accuracyLog exceeds limit");

  const norm = new Int16Array(maxSymbolLimit + 1);
  let remaining = (1 << accuracyLog) + 1;
  let threshold = 1 << accuracyLog;
  let nbBits = accuracyLog + 1;
  let sym = 0;
  let prevZero = false;

  while (remaining > 1 && sym <= maxSymbolLimit) {
    if (prevZero) {
      let repeats = 0;
      for (;;) {
        const r = ensureBits(2);
        consumeBits(2);
        repeats += r;
        if (r < 3) break;
      }
      sym += repeats;
      prevZero = false;
      if (sym > maxSymbolLimit) break;
    }

    const max = 2 * threshold - 1 - remaining;
    let count: number;
    const low = ensureBits(nbBits - 1);
    if (low < max) {
      count = low;
      consumeBits(nbBits - 1);
    } else {
      const full = ensureBits(nbBits);
      count = full >= threshold ? full - max : full;
      consumeBits(nbBits);
    }
    count -= 1;

    if (count === -1) {
      remaining -= 1;
    } else {
      remaining -= count;
    }
    if (remaining < 1) throw new Error("zstd: corrupt FSE probability sum");
    norm[sym++] = count;
    prevZero = count === 0;

    while (remaining < threshold) {
      nbBits--;
      threshold >>>= 1;
    }
  }

  if (remaining !== 1) throw new Error("zstd: FSE probabilities do not sum to table size");
  const nextPos = bytePos + (bitPos > 0 ? 1 : 0);
  if (nextPos > end) throw new Error("zstd: FSE header truncated");
  return { table: buildFseTable(norm, Math.max(0, sym - 1), accuracyLog), nextPos };
}

class ReverseBitReader {
  private readonly buf: Uint8Array;
  private readonly start: number;
  private bitPos: number; // total bits remaining from buf[start] bit 0

  constructor(buf: Uint8Array, start: number, end: number) {
    if (end <= start) throw new Error("zstd: empty reverse bitstream");
    const lastByte = (buf[end - 1] ?? 0);
    if (lastByte === 0) throw new Error("zstd: invalid reverse bitstream padding");
    const padBits = Math.clz32(lastByte) - 24; // leading zeros in lastByte
    this.buf = buf;
    this.start = start;
    this.bitPos = (end - start) * 8 - 1 - padBits;
  }

  remaining(): number {
    return this.bitPos;
  }

  readBits(n: number): number {
    if (n === 0) return 0;
    const newPos = this.bitPos - n;
    if (newPos < 0) {
      // Zero-pad past start when peeking Huffman or trailing bits if explicitly allowed via readBitsSafe;
      // strict readers check remaining() or expect valid streams.
      throw new Error("zstd: reverse bitstream underflow");
    }
    this.bitPos = newPos;
    return this.extract(newPos, n);
  }

  peekBitsPadded(n: number): number {
    if (this.bitPos >= n) {
      return this.extract(this.bitPos - n, n);
    }
    if (this.bitPos <= 0) return 0;
    const avail = this.bitPos;
    return this.extract(0, avail) << (n - avail);
  }

  consume(n: number): void {
    this.bitPos -= n;
    if (this.bitPos < 0) throw new Error("zstd: bitstream consumed past start");
  }

  private extract(bitOffset: number, n: number): number {
    const byteIdx = this.start + (bitOffset >>> 3);
    const bitInByte = bitOffset & 7;
    // n <= 24 for zstd sequence/huffman reads (max offset code <= 23 for 8 MiB window)
    let raw = (this.buf[byteIdx] ?? 0) >>> bitInByte;
    let loaded = 8 - bitInByte;
    let idx = byteIdx + 1;
    while (loaded < n) {
      raw |= (this.buf[idx++] ?? 0) << loaded;
      loaded += 8;
    }
    return n === 32 ? raw >>> 0 : (raw & ((1 << n) - 1)) >>> 0;
  }
}

function buildHuffmanTableFromWeights(weights: Uint8Array, numWeights: number): HufTable {
  if (numWeights === 0 || numWeights > 255) throw new Error("zstd: invalid Huffman weight count");
  let weightSum = 0;
  for (let i = 0; i < numWeights; i++) {
    const w = (weights[i] ?? 0);
    if (w > 11) throw new Error("zstd: Huffman weight exceeds 11");
    if (w > 0) weightSum += 1 << (w - 1);
  }
  if (weightSum === 0) throw new Error("zstd: empty Huffman weights");
  const maxBits = 32 - Math.clz32(weightSum);
  if (maxBits > 11) throw new Error("zstd: Huffman maxBits exceeds 11");
  const leftOver = (1 << maxBits) - weightSum;
  if (leftOver <= 0 || (leftOver & (leftOver - 1)) !== 0) {
    throw new Error("zstd: invalid Huffman weight sum");
  }
  const lastWeight = 32 - Math.clz32(leftOver);
  const totalSymbols = numWeights + 1;
  const fullWeights = new Uint8Array(totalSymbols);
  fullWeights.set(weights.subarray(0, numWeights));
  fullWeights[numWeights] = lastWeight;

  const rankCount = new Uint16Array(13);
  for (let i = 0; i < totalSymbols; i++) {
    rankCount[(fullWeights[i] ?? 0)] = (rankCount[(fullWeights[i] ?? 0)] ?? 0) + 1;
  }

  const size = 1 << maxBits;
  const symbol = new Uint8Array(size);
  const numBits = new Uint8Array(size);
  const rankIdx = new Uint16Array(13);
  let nextIdx = 0;
  for (let w = 1; w <= maxBits; w++) {
    rankIdx[w] = nextIdx;
    nextIdx += (rankCount[w] ?? 0) * (1 << (w - 1));
  }
  if (nextIdx !== size) throw new Error("zstd: corrupt Huffman table layout");

  for (let s = 0; s < totalSymbols; s++) {
    const w = (fullWeights[s] ?? 0);
    if (w === 0) continue;
    const len = 1 << (w - 1);
    const nb = maxBits + 1 - w;
    const base = (rankIdx[w] ?? 0);
    rankIdx[w] = base + len;
    symbol.fill(s, base, base + len);
    numBits.fill(nb, base, base + len);
  }

  return { maxBits, symbol, numBits };
}

function readHuffmanTable(
  buf: Uint8Array,
  start: number,
  end: number,
): { table: HufTable; nextPos: number } {
  if (start >= end) throw new Error("zstd: truncated Huffman header");
  const headerByte = (buf[start] ?? 0);
  const weights = new Uint8Array(256);
  let numWeights = 0;
  let nextPos: number;

  if (headerByte >= 128) {
    numWeights = headerByte - 127;
    const byteLen = (numWeights + 1) >>> 1;
    nextPos = start + 1 + byteLen;
    if (nextPos > end) throw new Error("zstd: truncated direct Huffman weights");
    for (let i = 0; i < numWeights; i++) {
      const b = (buf[start + 1 + (i >>> 1)] ?? 0);
      weights[i] = (i & 1) === 0 ? b >>> 4 : b & 0xf;
    }
  } else {
    const compSize = headerByte;
    nextPos = start + 1 + compSize;
    if (nextPos > end || compSize === 0) throw new Error("zstd: truncated FSE Huffman weights");
    const { table: fse, nextPos: streamStart } = readFseTable(buf, start + 1, nextPos, 12, 6);
    if (streamStart >= nextPos) throw new Error("zstd: empty Huffman FSE stream");
    const br = new ReverseBitReader(buf, streamStart, nextPos);
    let s1 = br.readBits(fse.log);
    let s2 = br.readBits(fse.log);
    for (;;) {
      if (numWeights >= 255) throw new Error("zstd: too many Huffman weights");
      weights[numWeights++] = (fse.symbol[s1] ?? 0);
      const nb1 = (fse.numBits[s1] ?? 0);
      if (br.remaining() < nb1) {
        if (numWeights >= 255) throw new Error("zstd: too many Huffman weights");
        weights[numWeights++] = (fse.symbol[s2] ?? 0);
        break;
      }
      s1 = (fse.baseline[s1] ?? 0) + br.readBits(nb1);

      if (numWeights >= 255) throw new Error("zstd: too many Huffman weights");
      weights[numWeights++] = (fse.symbol[s2] ?? 0);
      const nb2 = (fse.numBits[s2] ?? 0);
      if (br.remaining() < nb2) {
        if (numWeights >= 255) throw new Error("zstd: too many Huffman weights");
        weights[numWeights++] = (fse.symbol[s1] ?? 0);
        break;
      }
      s2 = (fse.baseline[s2] ?? 0) + br.readBits(nb2);
    }
  }

  return { table: buildHuffmanTableFromWeights(weights, numWeights), nextPos };
}

function decodeHuffmanStream(
  buf: Uint8Array,
  start: number,
  end: number,
  table: HufTable,
  out: Uint8Array,
  outOffset: number,
  expectedLen: number,
): void {
  const br = new ReverseBitReader(buf, start, end);
  const maxBits = table.maxBits;
  const sym = table.symbol;
  const nb = table.numBits;
  let written = 0;
  while (br.remaining() > 0) {
    if (written >= expectedLen) throw new Error("zstd: Huffman stream overflow");
    const idx = br.peekBitsPadded(maxBits);
    const bits = (nb[idx] ?? 0);
    br.consume(bits);
    out[outOffset + written++] = (sym[idx] ?? 0);
  }
  if (written !== expectedLen) throw new Error("zstd: Huffman stream length mismatch");
}

/** Parses a formatted RFC 8878 Zstandard dictionary (`0xEC30A437`) once for reuse across frames. */
export function parseZstdDictionary(dictBytes: Uint8Array): ParsedZstdDict {
  if (dictBytes.length < 24) throw new Error("zstd: dictionary too short");
  if (u32le(dictBytes, 0) !== DICT_MAGIC) throw new Error("zstd: invalid dictionary magic");
  const id = u32le(dictBytes, 4);
  const end = dictBytes.length;
  const hufRes = readHuffmanTable(dictBytes, 8, end);
  const ofRes = readFseTable(dictBytes, hufRes.nextPos, end, 31, 8);
  const mlRes = readFseTable(dictBytes, ofRes.nextPos, end, 52, 9);
  const llRes = readFseTable(dictBytes, mlRes.nextPos, end, 35, 9);
  const repPos = llRes.nextPos;
  if (repPos + 12 > end) throw new Error("zstd: truncated dictionary repeat offsets");
  const rep0 = u32le(dictBytes, repPos);
  const rep1 = u32le(dictBytes, repPos + 4);
  const rep2 = u32le(dictBytes, repPos + 8);
  const content = dictBytes.subarray(repPos + 12);
  if (
    rep0 === 0 ||
    rep1 === 0 ||
    rep2 === 0 ||
    rep0 > content.length ||
    rep1 > content.length ||
    rep2 > content.length
  ) {
    throw new Error("zstd: invalid dictionary repeat offsets");
  }
  return {
    id,
    huf: hufRes.table,
    of: ofRes.table,
    ml: mlRes.table,
    ll: llRes.table,
    rep0,
    rep1,
    rep2,
    content,
  };
}

// 64-bit xxHash64 (seed 0) for optional RFC 8878 content checksum verification.
const XXH_P1 = 0x9e3779b185ebca87n;
const XXH_P2 = 0xc2b2ae3d27d4eb4fn;
const XXH_P3 = 0x165667b19e3779f9n;
const XXH_P4 = 0x85ebca77c2b2ae63n;
const XXH_P5 = 0x27d4eb2f165667c5n;
const MASK64 = 0xffffffffffffffffn;

function rotl64(v: bigint, r: bigint): bigint {
  return ((v << r) | (v >> (64n - r))) & MASK64;
}

function readU64LE(b: Uint8Array, i: number): bigint {
  return BigInt(u32le(b, i)) | (BigInt(u32le(b, i + 4)) << 32n);
}

function xxhash64Low32(data: Uint8Array): number {
  const len = data.length;
  let i = 0;
  let h: bigint;
  if (len >= 32) {
    let v1 = (XXH_P1 + XXH_P2) & MASK64;
    let v2 = XXH_P2;
    let v3 = 0n;
    let v4 = (-XXH_P1) & MASK64;
    const limit = len - 32;
    while (i <= limit) {
      v1 = (rotl64((v1 + ((readU64LE(data, i) * XXH_P2) & MASK64)) & MASK64, 31n) * XXH_P1) & MASK64;
      v2 = (rotl64((v2 + ((readU64LE(data, i + 8) * XXH_P2) & MASK64)) & MASK64, 31n) * XXH_P1) & MASK64;
      v3 = (rotl64((v3 + ((readU64LE(data, i + 16) * XXH_P2) & MASK64)) & MASK64, 31n) * XXH_P1) & MASK64;
      v4 = (rotl64((v4 + ((readU64LE(data, i + 24) * XXH_P2) & MASK64)) & MASK64, 31n) * XXH_P1) & MASK64;
      i += 32;
    }
    h = (rotl64(v1, 1n) + rotl64(v2, 7n) + rotl64(v3, 12n) + rotl64(v4, 18n)) & MASK64;
    for (const v of [v1, v2, v3, v4]) {
      const m = (rotl64((v * XXH_P2) & MASK64, 31n) * XXH_P1) & MASK64;
      h = ((((h ^ m) * XXH_P1) & MASK64) + XXH_P4) & MASK64;
    }
  } else {
    h = XXH_P5;
  }
  h = (h + BigInt(len)) & MASK64;
  while (i + 8 <= len) {
    const k1 = (rotl64((readU64LE(data, i) * XXH_P2) & MASK64, 31n) * XXH_P1) & MASK64;
    h = ((((rotl64(h ^ k1, 27n) * XXH_P1) & MASK64) + XXH_P4) & MASK64);
    i += 8;
  }
  if (i + 4 <= len) {
    h = ((((rotl64(h ^ ((BigInt(u32le(data, i)) * XXH_P1) & MASK64), 23n) * XXH_P2) & MASK64) + XXH_P3) & MASK64);
    i += 4;
  }
  while (i < len) {
    h = (rotl64(h ^ ((BigInt((data[i] ?? 0)) * XXH_P5) & MASK64), 11n) * XXH_P1) & MASK64;
    i++;
  }
  h ^= h >> 33n;
  h = (h * XXH_P2) & MASK64;
  h ^= h >> 29n;
  h = (h * XXH_P3) & MASK64;
  h ^= h >> 32n;
  return Number(h & 0xffffffffn) >>> 0;
}

/**
 * Decodes one single Zstandard frame under strict window and output size caps.
 * Rejects skippable frames, concatenated frames, trailing bytes, oversized windows (> 8 MiB),
 * and any decoded length exceeding `maxOutputBytes` or disagreeing with `expectedOutputBytes`.
 */
export function zstdDecompress(src: Uint8Array, options: ZstdDecodeOptions): Uint8Array {
  const maxOut = options.maxOutputBytes;
  const maxWin = 1 << Math.min(options.maxWindowLog ?? ZSTD_WINDOW_LOG_MAX, ZSTD_WINDOW_LOG_MAX);
  const dict = options.dict;
  if (src.length < 6) throw new Error("zstd: frame too short");
  if (u32le(src, 0) !== ZSTD_MAGIC) throw new Error("zstd: bad frame magic");

  let pos = 4;
  const fhd = (src[pos++] ?? 0);
  const fcsFlag = (fhd >>> 6) & 3;
  const singleSegment = (fhd & 0x20) !== 0;
  if ((fhd & 0x18) !== 0) throw new Error("zstd: reserved header bits set");
  const checksumFlag = (fhd & 0x04) !== 0;
  const dictIdFlag = fhd & 3;

  let windowSize = 0;
  if (!singleSegment) {
    if (pos >= src.length) throw new Error("zstd: truncated window descriptor");
    const wd = (src[pos++] ?? 0);
    const exponent = wd >>> 3;
    const mantissa = wd & 7;
    const windowLog = 10 + exponent;
    if (windowLog > 30) throw new Error("zstd: window size exceeds limit");
    const base = 1 << windowLog;
    windowSize = base + (base >>> 3) * mantissa;
    if (windowSize > maxWin) throw new Error("zstd: window size exceeds 8 MiB limit");
  }

  let frameDictId = 0;
  if (dictIdFlag === 1) {
    if (pos + 1 > src.length) throw new Error("zstd: truncated dictId");
    frameDictId = (src[pos++] ?? 0);
  } else if (dictIdFlag === 2) {
    if (pos + 2 > src.length) throw new Error("zstd: truncated dictId");
    frameDictId = u16le(src, pos);
    pos += 2;
  } else if (dictIdFlag === 3) {
    if (pos + 4 > src.length) throw new Error("zstd: truncated dictId");
    frameDictId = u32le(src, pos);
    pos += 4;
  }
  if (frameDictId !== 0) {
    if (!dict || dict.id !== frameDictId) throw new Error("zstd: dictionary id mismatch");
  }

  let frameContentSize: number | null = null;
  if (fcsFlag === 0) {
    if (singleSegment) {
      if (pos + 1 > src.length) throw new Error("zstd: truncated content size");
      frameContentSize = (src[pos++] ?? 0);
    }
  } else if (fcsFlag === 1) {
    if (pos + 2 > src.length) throw new Error("zstd: truncated content size");
    frameContentSize = u16le(src, pos) + 256;
    pos += 2;
  } else if (fcsFlag === 2) {
    if (pos + 4 > src.length) throw new Error("zstd: truncated content size");
    frameContentSize = u32le(src, pos);
    pos += 4;
  } else {
    if (pos + 8 > src.length) throw new Error("zstd: truncated content size");
    const lo = u32le(src, pos);
    const hi = u32le(src, pos + 4);
    pos += 8;
    if (hi !== 0 || lo > maxOut) throw new Error("zstd: declared content size exceeds cap");
    frameContentSize = lo;
  }

  if (frameContentSize !== null) {
    if (frameContentSize > maxOut) throw new Error("zstd: declared content size exceeds cap");
    if (options.expectedOutputBytes !== undefined && frameContentSize !== options.expectedOutputBytes) {
      throw new Error("zstd: content size does not match envelope declared length");
    }
    if (singleSegment) {
      windowSize = frameContentSize;
      if (windowSize > maxWin) throw new Error("zstd: single-segment window exceeds 8 MiB limit");
    }
  }

  const targetCap = options.expectedOutputBytes !== undefined ? Math.min(options.expectedOutputBytes, maxOut) : maxOut;
  const initCap = frameContentSize ?? options.expectedOutputBytes ?? Math.min(Math.max(src.length * 4, 256), targetCap);
  let out = new Uint8Array(Math.min(initCap, targetCap));
  let outPos = 0;

  const ensureCapacity = (extra: number) => {
    const needed = outPos + extra;
    if (needed > targetCap) throw new Error("zstd: decoded output exceeds cap");
    if (needed <= out.length) return;
    let nextCap = Math.max(out.length * 2, needed);
    if (nextCap > targetCap) nextCap = targetCap;
    const grown = new Uint8Array(nextCap);
    grown.set(out.subarray(0, outPos));
    out = grown;
  };

  let hufTable: HufTable | null = dict ? dict.huf : null;
  let llTable: FseTable | null = dict ? dict.ll : null;
  let ofTable: FseTable | null = dict ? dict.of : null;
  let mlTable: FseTable | null = dict ? dict.ml : null;
  let rep0 = dict ? dict.rep0 : 1;
  let rep1 = dict ? dict.rep1 : 4;
  let rep2 = dict ? dict.rep2 : 8;
  const dictContent = dict ? dict.content : EMPTY_U8;
  const maxBlock = Math.min(MAX_BLOCK_SIZE, Math.max(windowSize, 1));
  const litBuf = SHARED_LIT_BUF;

  for (;;) {
    if (pos + 3 > src.length) throw new Error("zstd: truncated block header");
    const hdr = (src[pos] ?? 0) | ((src[pos + 1] ?? 0) << 8) | ((src[pos + 2] ?? 0) << 16);
    pos += 3;
    const lastBlock = (hdr & 1) !== 0;
    const blockType = (hdr >>> 1) & 3;
    const blockSize = hdr >>> 3;

    if (blockType === 0) {
      // Raw block
      if (blockSize > maxBlock || pos + blockSize > src.length) throw new Error("zstd: invalid raw block");
      ensureCapacity(blockSize);
      out.set(src.subarray(pos, pos + blockSize), outPos);
      outPos += blockSize;
      pos += blockSize;
    } else if (blockType === 1) {
      // RLE block
      if (blockSize > maxBlock || pos + 1 > src.length) throw new Error("zstd: invalid RLE block");
      const val = (src[pos++] ?? 0);
      ensureCapacity(blockSize);
      out.fill(val, outPos, outPos + blockSize);
      outPos += blockSize;
    } else if (blockType === 2) {
      // Compressed block
      if (blockSize > MAX_BLOCK_SIZE || pos + blockSize > src.length) {
        throw new Error("zstd: invalid compressed block size");
      }
      const blockEnd = pos + blockSize;
      const blockStartOut = outPos;

      // 1. Literals section
      if (pos >= blockEnd) throw new Error("zstd: truncated literals header");
      const litHdr0 = (src[pos] ?? 0);
      const litType = litHdr0 & 3;
      const sizeFormat = (litHdr0 >>> 2) & 3;
      let litSize = 0;
      let litData: Uint8Array;

      if (litType === 0 || litType === 1) {
        // Raw or RLE literals
        if (sizeFormat === 0 || sizeFormat === 2) {
          litSize = litHdr0 >>> 3;
          pos += 1;
        } else if (sizeFormat === 1) {
          if (pos + 2 > blockEnd) throw new Error("zstd: truncated raw literal size");
          litSize = (litHdr0 >>> 4) | ((src[pos + 1] ?? 0) << 4);
          pos += 2;
        } else {
          if (pos + 3 > blockEnd) throw new Error("zstd: truncated raw literal size");
          litSize = (litHdr0 >>> 4) | ((src[pos + 1] ?? 0) << 4) | ((src[pos + 2] ?? 0) << 12);
          pos += 3;
        }
        if (litSize > MAX_BLOCK_SIZE) throw new Error("zstd: literals exceed block max");
        if (litType === 0) {
          if (pos + litSize > blockEnd) throw new Error("zstd: truncated raw literals");
          litData = src.subarray(pos, pos + litSize);
          pos += litSize;
        } else {
          if (pos + 1 > blockEnd) throw new Error("zstd: truncated RLE literal");
          litBuf.fill((src[pos++] ?? 0), 0, litSize);
          litData = litBuf.subarray(0, litSize);
        }
      } else {
        // Compressed (2) or Treeless (3) Huffman literals
        let compSize: number;
        let singleStream = false;
        if (sizeFormat === 0 || sizeFormat === 1) {
          singleStream = sizeFormat === 0;
          if (pos + 3 > blockEnd) throw new Error("zstd: truncated Huffman literal header");
          const h = (src[pos] ?? 0) | ((src[pos + 1] ?? 0) << 8) | ((src[pos + 2] ?? 0) << 16);
          litSize = (h >>> 4) & 0x3ff;
          compSize = (h >>> 14) & 0x3ff;
          pos += 3;
        } else if (sizeFormat === 2) {
          if (pos + 4 > blockEnd) throw new Error("zstd: truncated Huffman literal header");
          const h = u32le(src, pos);
          litSize = (h >>> 4) & 0x3fff;
          compSize = (h >>> 18) & 0x3fff;
          pos += 4;
        } else {
          if (pos + 5 > blockEnd) throw new Error("zstd: truncated Huffman literal header");
          const lo = u32le(src, pos);
          const hi = (src[pos + 4] ?? 0);
          litSize = (lo >>> 4) & 0x3ffff;
          compSize = ((lo >>> 22) | (hi << 10)) & 0x3ffff;
          pos += 5;
        }
        if (litSize > MAX_BLOCK_SIZE || pos + compSize > blockEnd) {
          throw new Error("zstd: invalid Huffman literal size");
        }
        const litEnd = pos + compSize;
        if (litType === 2) {
          const parsed = readHuffmanTable(src, pos, litEnd);
          hufTable = parsed.table;
          pos = parsed.nextPos;
        } else if (hufTable === null) {
          throw new Error("zstd: treeless literals without prior Huffman table");
        }
        if (singleStream) {
          decodeHuffmanStream(src, pos, litEnd, hufTable, litBuf, 0, litSize);
        } else {
          if (pos + 6 > litEnd) throw new Error("zstd: truncated 4-stream jump table");
          const s1Len = u16le(src, pos);
          const s2Len = u16le(src, pos + 2);
          const s3Len = u16le(src, pos + 4);
          const s1Start = pos + 6;
          const s2Start = s1Start + s1Len;
          const s3Start = s2Start + s2Len;
          const s4Start = s3Start + s3Len;
          if (s4Start > litEnd) throw new Error("zstd: invalid 4-stream jump table");
          const part = (litSize + 3) >>> 2;
          decodeHuffmanStream(src, s1Start, s2Start, hufTable, litBuf, 0, part);
          decodeHuffmanStream(src, s2Start, s3Start, hufTable, litBuf, part, part);
          decodeHuffmanStream(src, s3Start, s4Start, hufTable, litBuf, part * 2, part);
          decodeHuffmanStream(src, s4Start, litEnd, hufTable, litBuf, part * 3, litSize - part * 3);
        }
        pos = litEnd;
        litData = litBuf.subarray(0, litSize);
      }

      // 2. Sequences section
      if (pos >= blockEnd) throw new Error("zstd: truncated sequences header");
      const seqByte0 = (src[pos++] ?? 0);
      let numSeq: number;
      if (seqByte0 === 0) {
        numSeq = 0;
      } else if (seqByte0 < 128) {
        numSeq = seqByte0;
      } else if (seqByte0 < 255) {
        if (pos >= blockEnd) throw new Error("zstd: truncated sequence count");
        numSeq = ((seqByte0 - 128) << 8) + (src[pos++] ?? 0);
      } else {
        if (pos + 2 > blockEnd) throw new Error("zstd: truncated sequence count");
        numSeq = (src[pos] ?? 0) + ((src[pos + 1] ?? 0) << 8) + 0x7f00;
        pos += 2;
      }

      let litPos = 0;
      if (numSeq > 0) {
        if (pos >= blockEnd) throw new Error("zstd: truncated symbol compression modes");
        const modes = (src[pos++] ?? 0);
        if ((modes & 3) !== 0) throw new Error("zstd: reserved sequence mode bits set");
        const llMode = (modes >>> 6) & 3;
        const ofMode = (modes >>> 4) & 3;
        const mlMode = (modes >>> 2) & 3;

        const readSeqTable = (
          mode: number,
          predefined: FseTable,
          prev: FseTable | null,
          maxSym: number,
          maxLog: number,
        ): FseTable => {
          if (mode === 0) return predefined;
          if (mode === 1) {
            if (pos >= blockEnd) throw new Error("zstd: truncated RLE sequence symbol");
            const sym = (src[pos++] ?? 0);
            if (sym > maxSym) throw new Error("zstd: RLE sequence symbol out of range");
            return buildRleFseTable(sym);
          }
          if (mode === 2) {
            const parsed = readFseTable(src, pos, blockEnd, maxSym, maxLog);
            pos = parsed.nextPos;
            return parsed.table;
          }
          if (prev === null) throw new Error("zstd: repeat sequence mode without prior table");
          return prev;
        };

        llTable = readSeqTable(llMode, PREDEFINED_LL, llTable, 35, 9);
        ofTable = readSeqTable(ofMode, PREDEFINED_OF, ofTable, 31, 8);
        mlTable = readSeqTable(mlMode, PREDEFINED_ML, mlTable, 52, 9);

        const br = new ReverseBitReader(src, pos, blockEnd);
        let llState = br.readBits(llTable.log);
        let ofState = br.readBits(ofTable.log);
        let mlState = br.readBits(mlTable.log);

        const llSymArr = llTable.symbol;
        const llNbArr = llTable.numBits;
        const llBaseArr = llTable.baseline;
        const ofSymArr = ofTable.symbol;
        const ofNbArr = ofTable.numBits;
        const ofBaseArr = ofTable.baseline;
        const mlSymArr = mlTable.symbol;
        const mlNbArr = mlTable.numBits;
        const mlBaseArr = mlTable.baseline;

        for (let i = 0; i < numSeq; i++) {
          const ofCode = (ofSymArr[ofState] ?? 0);
          const mlCode = (mlSymArr[mlState] ?? 0);
          const llCode = (llSymArr[llState] ?? 0);
          if (llCode > 35 || mlCode > 52 || ofCode > 31) {
            throw new Error("zstd: sequence code out of range");
          }
          if (ofCode > ZSTD_WINDOW_LOG_MAX) {
            throw new Error("zstd: match offset exceeds 8 MiB window limit");
          }

          const ofVal = (1 << ofCode) + br.readBits(ofCode);
          const ml = (ML_BASE[mlCode] ?? 0) + br.readBits((ML_BITS[mlCode] ?? 0));
          const ll = (LL_BASE[llCode] ?? 0) + br.readBits((LL_BITS[llCode] ?? 0));

          if (i < numSeq - 1) {
            llState = (llBaseArr[llState] ?? 0) + br.readBits((llNbArr[llState] ?? 0));
            mlState = (mlBaseArr[mlState] ?? 0) + br.readBits((mlNbArr[mlState] ?? 0));
            ofState = (ofBaseArr[ofState] ?? 0) + br.readBits((ofNbArr[ofState] ?? 0));
          }

          let actualOffset: number;
          if (ofVal > 3) {
            actualOffset = ofVal - 3;
            rep2 = rep1;
            rep1 = rep0;
            rep0 = actualOffset;
          } else {
            const idx = ofVal - (ll === 0 ? 0 : 1);
            if (idx === 0) {
              actualOffset = rep0;
            } else if (idx === 1) {
              actualOffset = rep1;
              rep1 = rep0;
              rep0 = actualOffset;
            } else if (idx === 2) {
              actualOffset = rep2;
              rep2 = rep1;
              rep1 = rep0;
              rep0 = actualOffset;
            } else {
              actualOffset = rep0 - 1;
              if (actualOffset <= 0) throw new Error("zstd: invalid repeat offset 0");
              rep2 = rep1;
              rep1 = rep0;
              rep0 = actualOffset;
            }
          }

          if (litPos + ll > litSize) throw new Error("zstd: sequence literal overrun");
          if (outPos - blockStartOut + ll + ml > maxBlock) {
            throw new Error("zstd: decompressed block exceeds block cap");
          }
          ensureCapacity(ll + ml);
          if (ll > 0) {
            if (ll <= 16) {
              for (let k = 0; k < ll; k++) out[outPos++] = litData[litPos++] ?? 0;
            } else {
              out.set(litData.subarray(litPos, litPos + ll), outPos);
              litPos += ll;
              outPos += ll;
            }
          }

          if (actualOffset > maxWin) throw new Error("zstd: match offset exceeds 8 MiB window");
          if (actualOffset <= outPos) {
            let matchPos = outPos - actualOffset;
            if (actualOffset >= ml) {
              out.copyWithin(outPos, matchPos, matchPos + ml);
              outPos += ml;
            } else {
              for (let k = 0; k < ml; k++) {
                out[outPos++] = (out[matchPos++] ?? 0);
              }
            }
          } else {
            // Offset reaches back into dictionary content
            const dictBack = actualOffset - outPos;
            if (dictBack > dictContent.length) {
              throw new Error("zstd: match offset exceeds available history");
            }
            const dictStart = dictContent.length - dictBack;
            const fromDict = Math.min(ml, dictBack);
            if (fromDict <= 16) {
              for (let k = 0; k < fromDict; k++) out[outPos++] = dictContent[dictStart + k] ?? 0;
            } else {
              out.set(dictContent.subarray(dictStart, dictStart + fromDict), outPos);
              outPos += fromDict;
            }
            let rem = ml - fromDict;
            let wrapPos = 0;
            while (rem > 0) {
              out[outPos++] = (out[wrapPos++] ?? 0);
              rem--;
            }
          }
        }
        if (br.remaining() !== 0) throw new Error("zstd: trailing bits in sequence bitstream");
      } else if (pos !== blockEnd) {
        throw new Error("zstd: trailing bytes in zero-sequence block");
      }

      const remLit = litSize - litPos;
      if (remLit > 0) {
        if (outPos - blockStartOut + remLit > maxBlock) {
          throw new Error("zstd: trailing literals exceed block cap");
        }
        ensureCapacity(remLit);
        out.set(litData.subarray(litPos, litSize), outPos);
        outPos += remLit;
      }
      pos = blockEnd;
    } else {
      throw new Error("zstd: reserved block type");
    }

    if (lastBlock) break;
  }

  const result = outPos === out.length ? out : out.subarray(0, outPos);
  if (checksumFlag) {
    if (pos + 4 !== src.length) throw new Error("zstd: invalid content checksum length");
    const expected = u32le(src, pos);
    if (xxhash64Low32(result) !== expected) throw new Error("zstd: content checksum mismatch");
    pos += 4;
  }
  if (pos !== src.length) throw new Error("zstd: trailing bytes after frame");
  if (frameContentSize !== null && result.length !== frameContentSize) {
    throw new Error("zstd: decoded size mismatches frame content size");
  }
  if (options.expectedOutputBytes !== undefined && result.length !== options.expectedOutputBytes) {
    throw new Error("zstd: decoded size mismatches expected length");
  }
  return result;
}
