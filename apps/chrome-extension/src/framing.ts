// Symmetric 768 KiB UTF-8 chunking, bounded ChunkReassembler, and strict RFC 8259
// duplicate-key JSON scanner matching crates/goat2-host-screen/src/chrome_bridge/framing.rs.

import {
  CHUNK_STREAM_TTL_MS,
  CHUNK_THRESHOLD_BYTES,
  MAX_CHUNK_COUNT,
  MAX_CLIENT_FRAME_BYTES,
  MAX_CONCURRENT_CHUNK_STREAMS,
  MAX_HOST_FRAME_BYTES,
  PROTOCOL_VERSION,
  isRecord,
  type ChunkFrame,
} from "./protocol.ts";

const MAX_JSON_DEPTH = 128;
const CHUNK_ENVELOPE_OVERHEAD_BYTES = 256;
const CHUNK_ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;
const UTF8_ENCODER = new TextEncoder();

export type FramingErrorCode =
  | "empty_frame"
  | "frame_too_large"
  | "invalid_json"
  | "duplicate_json_key"
  | "invalid_chunk"
  | "chunk_stream_limit"
  | "chunk_reassembly_too_large"
  | "chunk_expired";

export class FramingError extends Error {
  readonly code: FramingErrorCode;

  constructor(code: FramingErrorCode, message: string) {
    super(message);
    this.name = "FramingError";
    this.code = code;
  }
}

export function utf8ByteLength(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

function codePointUtf8Length(cp: number): number {
  if (cp <= 0x7f) return 1;
  if (cp <= 0x7ff) return 2;
  if (cp <= 0xffff) return 3;
  return 4;
}

function codePointJsonEscapedLength(cp: number): number {
  switch (cp) {
    case 0x22: // '"'
    case 0x5c: // '\\'
    case 0x08: // '\b'
    case 0x0c: // '\f'
    case 0x0a: // '\n'
    case 0x0d: // '\r'
    case 0x09: // '\t'
      return 2;
    default:
      if (cp < 0x20) return 6; // \u00XX
      return codePointUtf8Length(cp);
  }
}

function generateChunkId(): string {
  const bytes = new Uint8Array(8);
  crypto.getRandomValues(bytes);
  const parts: string[] = [];
  for (const byte of bytes) {
    parts.push(byte.toString(16).padStart(2, "0"));
  }
  return `chk_${parts.join("")}`;
}

/**
 * Split a serialized JSON UTF-8 string into one or more outbound wire frames.
 * Payloads <= chunkThreshold bytes (and <= maxSingleFrameBytes) stay as a single frame.
 * Larger payloads are split symmetrically into `{ v: 1, t: "chunk", id, seq, total, data }`
 * envelopes guaranteed to stay within `maxSingleFrameBytes` without splitting UTF-8 / surrogate pairs.
 */
export function encodeOutboundFrames(
  payload: string,
  chunkThreshold: number = CHUNK_THRESHOLD_BYTES,
  maxSingleFrameBytes: number = MAX_HOST_FRAME_BYTES,
  idGenerator: () => string = generateChunkId,
): string[] {
  if (payload.length === 0) {
    throw new FramingError("empty_frame", "frame payload must not be empty");
  }
  const totalBytes = utf8ByteLength(payload);
  if (totalBytes > MAX_CLIENT_FRAME_BYTES) {
    throw new FramingError(
      "frame_too_large",
      `frame size ${totalBytes} exceeds limit ${MAX_CLIENT_FRAME_BYTES}`,
    );
  }

  const effectiveThreshold = Math.min(chunkThreshold, maxSingleFrameBytes, CHUNK_THRESHOLD_BYTES);
  if (totalBytes <= effectiveThreshold && totalBytes <= maxSingleFrameBytes) {
    return [payload];
  }
  if (maxSingleFrameBytes <= CHUNK_ENVELOPE_OVERHEAD_BYTES + 16) {
    throw new FramingError("invalid_chunk", "single frame limit too small for chunk envelope");
  }

  const maxEncodedDataBytes = Math.min(
    maxSingleFrameBytes - CHUNK_ENVELOPE_OVERHEAD_BYTES,
    Math.max(effectiveThreshold, 1024),
  );

  const slices: string[] = [];
  let start = 0;
  while (start < payload.length) {
    let idx = start;
    let encodedBytes = 0;
    let rawBytes = 0;
    while (idx < payload.length) {
      const cp = payload.codePointAt(idx);
      if (cp === undefined) break;
      const unitLen = cp > 0xffff ? 2 : 1;
      const charRaw = codePointUtf8Length(cp);
      const charEscaped = codePointJsonEscapedLength(cp);
      if (
        rawBytes > 0 &&
        (encodedBytes + charEscaped > maxEncodedDataBytes ||
          rawBytes + charRaw > effectiveThreshold)
      ) {
        break;
      }
      rawBytes += charRaw;
      encodedBytes += charEscaped;
      idx += unitLen;
    }
    if (idx === start) {
      throw new FramingError("invalid_chunk", "single UTF-8 character exceeds chunk budget");
    }
    slices.push(payload.slice(start, idx));
    start = idx;
    if (slices.length > MAX_CHUNK_COUNT) {
      throw new FramingError("invalid_chunk", "chunk count exceeds MAX_CHUNK_COUNT");
    }
  }

  const id = idGenerator();
  const total = slices.length;
  const frames: string[] = [];
  for (let seq = 0; seq < total; seq++) {
    const data = slices[seq];
    if (data === undefined) {
      throw new FramingError("invalid_chunk", "missing chunk slice");
    }
    const envelope: ChunkFrame = {
      v: PROTOCOL_VERSION,
      t: "chunk",
      id,
      seq,
      total,
      data,
    };
    const encoded = JSON.stringify(envelope);
    const encodedLen = utf8ByteLength(encoded);
    if (encodedLen > maxSingleFrameBytes) {
      throw new FramingError(
        "frame_too_large",
        `chunk frame size ${encodedLen} exceeds limit ${maxSingleFrameBytes}`,
      );
    }
    frames.push(encoded);
  }
  return frames;
}

export function isChunkFrame(value: unknown): value is ChunkFrame {
  if (!isRecord(value)) return false;
  return (
    value["t"] === "chunk" &&
    typeof value["v"] === "number" &&
    typeof value["id"] === "string" &&
    typeof value["seq"] === "number" &&
    typeof value["total"] === "number" &&
    typeof value["data"] === "string"
  );
}

interface InFlightChunkStream {
  readonly createdAtMs: number;
  readonly total: number;
  nextSeq: number;
  byteCount: number;
  readonly parts: string[];
}

/**
 * Bounded fail-closed chunk reassembler (`total <= 12`, `<= 8 MiB`, `<= 8` streams, `30 s` TTL).
 */
export class ChunkReassembler {
  private readonly streams = new Map<string, InFlightChunkStream>();
  private readonly maxReassembledBytes: number;
  private readonly maxStreams: number;
  private readonly ttlMs: number;

  constructor(
    maxReassembledBytes: number = MAX_CLIENT_FRAME_BYTES,
    maxStreams: number = MAX_CONCURRENT_CHUNK_STREAMS,
    ttlMs: number = CHUNK_STREAM_TTL_MS,
  ) {
    this.maxReassembledBytes = maxReassembledBytes;
    this.maxStreams = maxStreams;
    this.ttlMs = ttlMs;
  }

  activeStreamCount(): number {
    return this.streams.size;
  }

  evictExpired(nowMs: number): void {
    for (const [id, stream] of this.streams) {
      if (nowMs - stream.createdAtMs > this.ttlMs) {
        this.streams.delete(id);
      }
    }
  }

  clear(): void {
    this.streams.clear();
  }

  feed(frame: ChunkFrame, nowMs: number): string | null {
    if (frame.v !== PROTOCOL_VERSION || frame.t !== "chunk") {
      this.evictExpired(nowMs);
      throw new FramingError("invalid_chunk", "invalid chunk version or type");
    }
    if (!CHUNK_ID_PATTERN.test(frame.id)) {
      this.evictExpired(nowMs);
      throw new FramingError("invalid_chunk", "invalid chunk stream id");
    }

    // Check expiration on the addressed stream before general sweep so follow-up chunks
    // on an expired stream report `chunk_expired` instead of `invalid_chunk`.
    if (frame.seq > 0) {
      const existing = this.streams.get(frame.id);
      if (existing && nowMs - existing.createdAtMs > this.ttlMs) {
        this.streams.delete(frame.id);
        this.evictExpired(nowMs);
        throw new FramingError("chunk_expired", "chunk stream expired");
      }
    }

    this.evictExpired(nowMs);
    if (
      !Number.isInteger(frame.total) ||
      frame.total <= 0 ||
      frame.total > MAX_CHUNK_COUNT
    ) {
      this.streams.delete(frame.id);
      throw new FramingError("invalid_chunk", "chunk total out of range (1..=12)");
    }
    if (!Number.isInteger(frame.seq) || frame.seq < 0 || frame.seq >= frame.total) {
      this.streams.delete(frame.id);
      throw new FramingError("invalid_chunk", "chunk seq out of range");
    }

    const dataBytes = utf8ByteLength(frame.data);
    if (frame.seq === 0) {
      if (this.streams.has(frame.id)) {
        this.streams.delete(frame.id);
        throw new FramingError("invalid_chunk", "duplicate initial chunk seq=0");
      }
      if (this.streams.size >= this.maxStreams) {
        throw new FramingError("chunk_stream_limit", "concurrent chunk stream limit exceeded");
      }
      if (dataBytes > this.maxReassembledBytes) {
        throw new FramingError(
          "chunk_reassembly_too_large",
          `reassembled chunk payload exceeds limit ${this.maxReassembledBytes}`,
        );
      }
      if (frame.total === 1) {
        return frame.data;
      }
      this.streams.set(frame.id, {
        createdAtMs: nowMs,
        total: frame.total,
        nextSeq: 1,
        byteCount: dataBytes,
        parts: [frame.data],
      });
      return null;
    }

    const stream = this.streams.get(frame.id);
    if (!stream) {
      throw new FramingError(
        "invalid_chunk",
        "received non-zero chunk for unknown or expired stream",
      );
    }
    if (nowMs - stream.createdAtMs > this.ttlMs) {
      this.streams.delete(frame.id);
      throw new FramingError("chunk_expired", "chunk stream expired");
    }
    if (stream.total !== frame.total) {
      this.streams.delete(frame.id);
      throw new FramingError("invalid_chunk", "chunk total mismatch");
    }
    if (stream.nextSeq !== frame.seq) {
      this.streams.delete(frame.id);
      throw new FramingError("invalid_chunk", "out-of-order or duplicate chunk seq");
    }
    if (stream.byteCount + dataBytes > this.maxReassembledBytes) {
      this.streams.delete(frame.id);
      throw new FramingError(
        "chunk_reassembly_too_large",
        `reassembled chunk payload exceeds limit ${this.maxReassembledBytes}`,
      );
    }

    stream.parts.push(frame.data);
    stream.byteCount += dataBytes;
    stream.nextSeq += 1;

    if (stream.nextSeq === stream.total) {
      this.streams.delete(frame.id);
      return stream.parts.join("");
    }
    return null;
  }
}

class JsonDuplicateKeyScanner {
  private readonly text: string;
  private pos = 0;
  hasDuplicate = false;

  constructor(text: string) {
    this.text = text;
  }

  scanRoot(): boolean {
    this.skipWs();
    this.scanValue(0);
    this.skipWs();
    if (this.pos !== this.text.length) {
      throw new FramingError("invalid_json", "trailing data after JSON value");
    }
    return this.hasDuplicate;
  }

  private peek(): number | undefined {
    return this.pos < this.text.length ? this.text.charCodeAt(this.pos) : undefined;
  }

  private skipWs(): void {
    while (this.pos < this.text.length) {
      const ch = this.text.charCodeAt(this.pos);
      if (ch === 0x20 || ch === 0x09 || ch === 0x0d || ch === 0x0a) {
        this.pos += 1;
      } else {
        break;
      }
    }
  }

  private scanValue(depth: number): void {
    if (depth > MAX_JSON_DEPTH) {
      throw new FramingError("invalid_json", "JSON nesting depth exceeded");
    }
    this.skipWs();
    const ch = this.peek();
    switch (ch) {
      case 0x7b: // '{'
        this.scanObject(depth + 1);
        return;
      case 0x5b: // '['
        this.scanArray(depth + 1);
        return;
      case 0x22: // '"'
        this.parseString();
        return;
      case 0x74: // 't'
        this.expectLiteral("true");
        return;
      case 0x66: // 'f'
        this.expectLiteral("false");
        return;
      case 0x6e: // 'n'
        this.expectLiteral("null");
        return;
      default:
        if (ch !== undefined && (ch === 0x2d || (ch >= 0x30 && ch <= 0x39))) {
          this.scanNumber();
          return;
        }
        throw new FramingError("invalid_json", "unexpected JSON token");
    }
  }

  private scanObject(depth: number): void {
    this.pos += 1; // '{'
    this.skipWs();
    if (this.peek() === 0x7d) {
      this.pos += 1;
      return;
    }
    const keys = new Set<string>();
    while (true) {
      this.skipWs();
      if (this.peek() !== 0x22) {
        throw new FramingError("invalid_json", "expected object key string");
      }
      const key = this.parseString();
      if (keys.has(key)) {
        this.hasDuplicate = true;
      } else {
        keys.add(key);
      }
      this.skipWs();
      if (this.peek() !== 0x3a) {
        throw new FramingError("invalid_json", "expected ':' after object key");
      }
      this.pos += 1;
      this.scanValue(depth);
      this.skipWs();
      const next = this.peek();
      if (next === 0x2c) {
        this.pos += 1;
      } else if (next === 0x7d) {
        this.pos += 1;
        return;
      } else {
        throw new FramingError("invalid_json", "expected ',' or '}' in object");
      }
    }
  }

  private scanArray(depth: number): void {
    this.pos += 1; // '['
    this.skipWs();
    if (this.peek() === 0x5d) {
      this.pos += 1;
      return;
    }
    while (true) {
      this.scanValue(depth);
      this.skipWs();
      const next = this.peek();
      if (next === 0x2c) {
        this.pos += 1;
      } else if (next === 0x5d) {
        this.pos += 1;
        return;
      } else {
        throw new FramingError("invalid_json", "expected ',' or ']' in array");
      }
    }
  }

  private expectLiteral(literal: string): void {
    if (this.text.startsWith(literal, this.pos)) {
      this.pos += literal.length;
      return;
    }
    throw new FramingError("invalid_json", "invalid JSON literal");
  }

  private scanNumber(): void {
    if (this.peek() === 0x2d) {
      this.pos += 1;
    }
    const first = this.peek();
    if (first === 0x30) {
      this.pos += 1;
    } else if (first !== undefined && first >= 0x31 && first <= 0x39) {
      this.pos += 1;
      while (true) {
        const d = this.peek();
        if (d !== undefined && d >= 0x30 && d <= 0x39) {
          this.pos += 1;
        } else {
          break;
        }
      }
    } else {
      throw new FramingError("invalid_json", "invalid JSON number");
    }

    if (this.peek() === 0x2e) {
      this.pos += 1;
      const frac = this.peek();
      if (frac === undefined || frac < 0x30 || frac > 0x39) {
        throw new FramingError("invalid_json", "invalid JSON fractional number");
      }
      while (true) {
        const d = this.peek();
        if (d !== undefined && d >= 0x30 && d <= 0x39) {
          this.pos += 1;
        } else {
          break;
        }
      }
    }

    const exp = this.peek();
    if (exp === 0x65 || exp === 0x45) {
      this.pos += 1;
      const sign = this.peek();
      if (sign === 0x2b || sign === 0x2d) {
        this.pos += 1;
      }
      const expDigit = this.peek();
      if (expDigit === undefined || expDigit < 0x30 || expDigit > 0x39) {
        throw new FramingError("invalid_json", "invalid JSON exponent");
      }
      while (true) {
        const d = this.peek();
        if (d !== undefined && d >= 0x30 && d <= 0x39) {
          this.pos += 1;
        } else {
          break;
        }
      }
    }
  }

  private parseString(): string {
    if (this.peek() !== 0x22) {
      throw new FramingError("invalid_json", 'expected \'"\'');
    }
    this.pos += 1;
    const parts: string[] = [];
    while (this.pos < this.text.length) {
      const ch = this.text.charCodeAt(this.pos);
      if (ch === 0x22) {
        this.pos += 1;
        return parts.join("");
      }
      if (ch === 0x5c) {
        this.pos += 1;
        const esc = this.peek();
        if (esc === undefined) {
          throw new FramingError("invalid_json", "unterminated escape");
        }
        this.pos += 1;
        switch (esc) {
          case 0x22:
            parts.push('"');
            break;
          case 0x5c:
            parts.push("\\");
            break;
          case 0x2f:
            parts.push("/");
            break;
          case 0x62:
            parts.push("\b");
            break;
          case 0x66:
            parts.push("\f");
            break;
          case 0x6e:
            parts.push("\n");
            break;
          case 0x72:
            parts.push("\r");
            break;
          case 0x74:
            parts.push("\t");
            break;
          case 0x75: {
            const code = this.parseHex4();
            if (code >= 0xd800 && code <= 0xdbff) {
              if (!this.text.startsWith("\\u", this.pos)) {
                throw new FramingError("invalid_json", "unpaired high surrogate");
              }
              this.pos += 2;
              const low = this.parseHex4();
              if (low < 0xdc00 || low > 0xdfff) {
                throw new FramingError("invalid_json", "invalid low surrogate");
              }
              const scalar = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
              parts.push(String.fromCodePoint(scalar));
            } else if (code >= 0xdc00 && code <= 0xdfff) {
              throw new FramingError("invalid_json", "unpaired low surrogate");
            } else {
              parts.push(String.fromCharCode(code));
            }
            break;
          }
          default:
            throw new FramingError("invalid_json", "invalid escape character");
        }
      } else if (ch < 0x20) {
        throw new FramingError("invalid_json", "unescaped control character");
      } else if (ch >= 0xd800 && ch <= 0xdbff) {
        const low = this.pos + 1 < this.text.length ? this.text.charCodeAt(this.pos + 1) : 0;
        if (low < 0xdc00 || low > 0xdfff) {
          throw new FramingError("invalid_json", "unpaired literal high surrogate");
        }
        parts.push(this.text.slice(this.pos, this.pos + 2));
        this.pos += 2;
      } else if (ch >= 0xdc00 && ch <= 0xdfff) {
        throw new FramingError("invalid_json", "unpaired literal low surrogate");
      } else {
        parts.push(this.text.charAt(this.pos));
        this.pos += 1;
      }
    }
    throw new FramingError("invalid_json", "unterminated JSON string");
  }

  private parseHex4(): number {
    if (this.pos + 4 > this.text.length) {
      throw new FramingError("invalid_json", "truncated \\uXXXX escape");
    }
    let val = 0;
    for (let i = 0; i < 4; i++) {
      const b = this.text.charCodeAt(this.pos + i);
      let digit: number;
      if (b >= 0x30 && b <= 0x39) {
        digit = b - 0x30;
      } else if (b >= 0x61 && b <= 0x66) {
        digit = b - 0x61 + 10;
      } else if (b >= 0x41 && b <= 0x46) {
        digit = b - 0x41 + 10;
      } else {
        throw new FramingError("invalid_json", "invalid hex digit in \\uXXXX");
      }
      val = (val << 4) | digit;
    }
    this.pos += 4;
    return val;
  }
}

/**
 * Scan raw JSON text and return `true` if any JSON object anywhere in the payload contains
 * duplicate keys (after full RFC 8259 string/Unicode unescaping). Throws `FramingError` on
 * malformed JSON or excessive nesting depth.
 */
export function hasDuplicateJsonObjectKeys(text: string): boolean {
  const scanner = new JsonDuplicateKeyScanner(text);
  return scanner.scanRoot();
}

/**
 * Reject any JSON text that fails RFC 8259 syntax or contains duplicate object keys.
 */
export function rejectDuplicateJsonObjectKeys(text: string): void {
  if (hasDuplicateJsonObjectKeys(text)) {
    throw new FramingError("duplicate_json_key", "duplicate JSON object key rejected");
  }
}
