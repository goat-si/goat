// Parity-Pair: crates/goat2-client-core/src/domains/terminal/binary_frame.rs
// Binary terminal PTY output framing (`T1`, capability `terminal_ws.binary/1`) shared between
// the Rust host (`crates/goat2-host-ports/src/terminal/ws/binary.rs`) and web/client transports.
// Pure ESNext (Zone A: lib: ["ESNext"], types: []): no DOM or Node globals.

import { HOST_FRAME_MAX_BYTES } from "@goat2/contracts-rs";

declare const TextDecoder:
  | (new (
      label?: string,
      options?: { fatal?: boolean; ignoreBOM?: boolean },
    ) => { decode(input?: Uint8Array, options?: { stream?: boolean }): string })
  | undefined;

export const TERMINAL_WS_BINARY_CAP = "terminal_ws.binary/1" as const;
/** `seq` on terminal output and `finalSeq` on its end (crates/goat2-contracts/src/connection_caps.rs). */
export const TERMINAL_SEQ_CAP = "terminal_seq/1" as const;
export const TERMINAL_WS_BINARY_MAGIC_0 = 0x54; // 'T'
export const TERMINAL_WS_BINARY_MAGIC_1 = 0x31; // '1'
export const TERMINAL_WS_BINARY_VERSION = 0x01;
export const TERMINAL_WS_BINARY_FLAG_GAP = 0x01;
export const TERMINAL_WS_BINARY_FLAG_RESET = 0x02;
/** An 8-byte big-endian `seq` follows the fixed header (only with TERMINAL_SEQ_CAP). */
export const TERMINAL_WS_BINARY_FLAG_SEQ = 0x04;
export const TERMINAL_WS_BINARY_HEADER_LEN = 28;

export interface BinaryTerminalOutputFrame {
  readonly type: "terminal_output";
  readonly subId: string;
  readonly terminalId: string;
  readonly cursor: { readonly epoch: number; readonly position: number };
  /** Empty on binary frames; raw PTY bytes live in `bytes` (zero double UTF-8 encoding). */
  readonly data: string;
  readonly bytes: Uint8Array;
  readonly gap?: true;
  readonly reset?: true;
  readonly seq?: number;
}

export type TerminalBinaryDecodeError =
  | "truncated"
  | "too_large"
  | "invalid_header"
  | "unsafe_cursor"
  | "invalid_id"
  | "length_mismatch";

export type TerminalBinaryDecodeResult =
  | { readonly ok: true; readonly frame: BinaryTerminalOutputFrame }
  | { readonly ok: false; readonly reason: TerminalBinaryDecodeError };

const UTF16_CHUNK = 8192;
let cachedStrictUtf8Decoder: { decode(input?: Uint8Array): string } | null | undefined;

function decodeUtf8Strict(bytes: Uint8Array): string | null {
  if (cachedStrictUtf8Decoder === undefined) {
    cachedStrictUtf8Decoder =
      typeof TextDecoder === "function" ? new TextDecoder("utf-8", { fatal: true }) : null;
  }
  if (cachedStrictUtf8Decoder !== null) {
    try {
      return cachedStrictUtf8Decoder.decode(bytes);
    } catch {
      return null;
    }
  }
  const units: number[] = [];
  let i = 0;
  const len = bytes.length;
  while (i < len) {
    const b0 = bytes[i++] ?? 0;
    if (b0 < 0x80) {
      units.push(b0);
    } else if ((b0 & 0xe0) === 0xc0) {
      if (i >= len) return null;
      const b1 = bytes[i++] ?? 0;
      if ((b1 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f);
      if (cp < 0x80) return null;
      units.push(cp);
    } else if ((b0 & 0xf0) === 0xe0) {
      if (i + 1 >= len) return null;
      const b1 = bytes[i++] ?? 0;
      const b2 = bytes[i++] ?? 0;
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f);
      if (cp < 0x800 || (cp >= 0xd800 && cp <= 0xdfff)) return null;
      units.push(cp);
    } else if ((b0 & 0xf8) === 0xf0) {
      if (i + 2 >= len) return null;
      const b1 = bytes[i++] ?? 0;
      const b2 = bytes[i++] ?? 0;
      const b3 = bytes[i++] ?? 0;
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80 || (b3 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f);
      if (cp < 0x10000 || cp > 0x10ffff) return null;
      const s = cp - 0x10000;
      units.push(0xd800 | (s >>> 10), 0xdc00 | (s & 0x3ff));
    } else {
      return null;
    }
  }
  const parts: string[] = [];
  for (let start = 0; start < units.length; start += UTF16_CHUNK) {
    parts.push(String.fromCharCode(...units.slice(start, start + UTF16_CHUNK)));
  }
  return parts.join("");
}

function readSafeUint64BE(bytes: Uint8Array, offset: number): number | null {
  const hi =
    (((bytes[offset] ?? 0) << 24) |
      ((bytes[offset + 1] ?? 0) << 16) |
      ((bytes[offset + 2] ?? 0) << 8) |
      (bytes[offset + 3] ?? 0)) >>>
    0;
  // Number.MAX_SAFE_INTEGER = (0x001fffff * 2^32) + 0xffffffff
  if (hi > 0x001fffff) return null;
  const lo =
    (((bytes[offset + 4] ?? 0) << 24) |
      ((bytes[offset + 5] ?? 0) << 16) |
      ((bytes[offset + 6] ?? 0) << 8) |
      (bytes[offset + 7] ?? 0)) >>>
    0;
  return hi * 0x100000000 + lo;
}

/** True when `bytes` begins with the 2-byte `T1` magic (`terminal_ws.binary/1`). */
export function isTerminalBinaryFrame(bytes: Uint8Array): boolean {
  return (
    bytes.byteLength >= 2 &&
    bytes[0] === TERMINAL_WS_BINARY_MAGIC_0 &&
    bytes[1] === TERMINAL_WS_BINARY_MAGIC_1
  );
}

/** Decodes one `T1` binary WebSocket frame into a zero-copy `Uint8Array`-backed `terminal_output`. */
export function decodeTerminalBinaryFrame(
  data: ArrayBuffer | Uint8Array,
  maxBytes: number = HOST_FRAME_MAX_BYTES,
): TerminalBinaryDecodeResult {
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
  const cap = Math.min(maxBytes, HOST_FRAME_MAX_BYTES);
  if (bytes.byteLength > cap) {
    return { ok: false, reason: "too_large" };
  }
  if (bytes.byteLength < TERMINAL_WS_BINARY_HEADER_LEN) {
    return { ok: false, reason: "truncated" };
  }
  if (
    bytes[0] !== TERMINAL_WS_BINARY_MAGIC_0 ||
    bytes[1] !== TERMINAL_WS_BINARY_MAGIC_1 ||
    bytes[2] !== TERMINAL_WS_BINARY_VERSION
  ) {
    return { ok: false, reason: "invalid_header" };
  }
  const flags = bytes[3] ?? 0;
  if ((flags & ~(TERMINAL_WS_BINARY_FLAG_GAP | TERMINAL_WS_BINARY_FLAG_RESET | TERMINAL_WS_BINARY_FLAG_SEQ)) !== 0) {
    return { ok: false, reason: "invalid_header" };
  }
  const hasSeq = (flags & TERMINAL_WS_BINARY_FLAG_SEQ) !== 0;
  const headerLen = TERMINAL_WS_BINARY_HEADER_LEN + (hasSeq ? 8 : 0);
  if (bytes.byteLength < headerLen) return { ok: false, reason: "truncated" };
  const epoch = readSafeUint64BE(bytes, 4);
  const position = readSafeUint64BE(bytes, 12);
  const seq = hasSeq ? readSafeUint64BE(bytes, TERMINAL_WS_BINARY_HEADER_LEN) : undefined;
  if (epoch === null || position === null || seq === null) {
    return { ok: false, reason: "unsafe_cursor" };
  }
  const subLen = ((bytes[20] ?? 0) << 8) | (bytes[21] ?? 0);
  const termLen = ((bytes[22] ?? 0) << 8) | (bytes[23] ?? 0);
  const dataLen =
    (((bytes[24] ?? 0) << 24) |
      ((bytes[25] ?? 0) << 16) |
      ((bytes[26] ?? 0) << 8) |
      (bytes[27] ?? 0)) >>>
    0;
  if (subLen === 0 || termLen === 0) {
    return { ok: false, reason: "invalid_id" };
  }
  const expectedLen = headerLen + subLen + termLen + dataLen;
  if (expectedLen !== bytes.byteLength) {
    return { ok: false, reason: "length_mismatch" };
  }

  const subStart = headerLen;
  const termStart = subStart + subLen;
  const dataStart = termStart + termLen;
  const subId = decodeUtf8Strict(bytes.subarray(subStart, termStart));
  const terminalId = decodeUtf8Strict(bytes.subarray(termStart, dataStart));
  if (subId === null || terminalId === null) {
    return { ok: false, reason: "invalid_id" };
  }

  const gap = (flags & TERMINAL_WS_BINARY_FLAG_GAP) !== 0;
  const reset = (flags & TERMINAL_WS_BINARY_FLAG_RESET) !== 0;
  return {
    ok: true,
    frame: {
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch, position },
      data: "",
      bytes: bytes.subarray(dataStart),
      ...(gap ? { gap: true } : {}),
      ...(reset ? { reset: true } : {}),
      ...(seq !== undefined ? { seq } : {}),
    },
  };
}

export interface StreamingUtf8Decoder {
  /** Decodes one raw UTF-8 chunk, holding any split multi-byte tail until the next chunk. */
  decode(bytes: Uint8Array): string;
  /** Drops any buffered incomplete trailing UTF-8 bytes (on attach reset / gap). */
  reset(): void;
}

function utf8ExpectedLength(lead: number): number {
  if (lead < 0x80) return 1;
  if (lead >= 0xc2 && lead <= 0xdf) return 2;
  if (lead >= 0xe0 && lead <= 0xef) return 3;
  if (lead >= 0xf0 && lead <= 0xf4) return 4;
  return 1;
}

/**
 * Streaming UTF-8 decoder for string-only metadata consumers (OSC title/cwd/tail, predictive echo)
 * that preserves multi-byte UTF-8 characters (Korean/emoji) split across arbitrary chunk boundaries.
 */
export function createStreamingUtf8Decoder(): StreamingUtf8Decoder {
  if (typeof TextDecoder === "function") {
    let decoder = new TextDecoder("utf-8", { ignoreBOM: true });
    return {
      decode(bytes) {
        return bytes.byteLength === 0 ? "" : decoder.decode(bytes, { stream: true });
      },
      reset() {
        decoder = new TextDecoder("utf-8", { ignoreBOM: true });
      },
    };
  }
  let pending: number[] = [];
  return {
    decode(bytes) {
      if (bytes.byteLength === 0) return "";
      const input = pending.length === 0 ? bytes : new Uint8Array([...pending, ...bytes]);
      pending = [];
      const units: number[] = [];
      let i = 0;
      const len = input.length;
      while (i < len) {
        const b0 = input[i] ?? 0;
        if (b0 < 0x80) {
          units.push(b0);
          i += 1;
          continue;
        }
        const need = utf8ExpectedLength(b0);
        if (need === 1) {
          units.push(0xfffd);
          i += 1;
          continue;
        }
        if (i + need > len) {
          // Verify all available trailing bytes are valid continuation bytes before holding back.
          let validPrefix = true;
          for (let j = i + 1; j < len; j += 1) {
            if (((input[j] ?? 0) & 0xc0) !== 0x80) {
              validPrefix = false;
              break;
            }
          }
          if (validPrefix) {
            for (let j = i; j < len; j += 1) pending.push(input[j] ?? 0);
            break;
          }
          units.push(0xfffd);
          i += 1;
          continue;
        }
        const slice = input.subarray(i, i + need);
        const decoded = decodeUtf8Strict(slice);
        if (decoded !== null) {
          for (let k = 0; k < decoded.length; k += 1) units.push(decoded.charCodeAt(k));
          i += need;
        } else {
          units.push(0xfffd);
          i += 1;
        }
      }
      const parts: string[] = [];
      for (let start = 0; start < units.length; start += UTF16_CHUNK) {
        parts.push(String.fromCharCode(...units.slice(start, start + UTF16_CHUNK)));
      }
      return parts.join("");
    },
    reset() {
      pending = [];
    },
  };
}
