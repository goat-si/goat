/** Maximum decoded clipboard payload allowed for OSC 52 writes (100 KiB). */
export const OSC52_MAX_BYTES = 100 * 1024;
/** Maximum valid base64 character length that can decode to <= OSC52_MAX_BYTES. */
export const OSC52_MAX_BASE64_CHARS = Math.ceil(OSC52_MAX_BYTES / 3) * 4;
const OSC52_MAX_TARGET_BYTES = 16;

const ESC = 0x1b;
const BEL = 0x07;
const CAN = 0x18;
const SUB = 0x1a;
const RBRACKET = 0x5d; // ']'
const BACKSLASH = 0x5c; // '\'
const SEMICOLON = 0x3b; // ';'
const DIGIT_5 = 0x35; // '5'
const DIGIT_2 = 0x32; // '2'

const strictUtf8Decoder = new TextDecoder("utf-8", { fatal: true });

export type Osc52RejectReason =
  | "invalid_target"
  | "query_refused"
  | "clear_refused"
  | "invalid_base64"
  | "too_large"
  | "invalid_utf8";

export type Osc52DecodeResult =
  | { readonly ok: true; readonly text: string; readonly byteLength: number }
  | { readonly ok: false; readonly reason: Osc52RejectReason };

function isValidTargetByte(byte: number): boolean {
  return (
    byte === 0x63 || // 'c'
    byte === 0x70 || // 'p'
    byte === 0x73 || // 's'
    (byte >= 0x30 && byte <= 0x37) // '0'..'7'
  );
}

function base64Value(byte: number): number {
  if (byte >= 0x41 && byte <= 0x5a) return byte - 0x41; // A-Z
  if (byte >= 0x61 && byte <= 0x7a) return byte - 0x61 + 26; // a-z
  if (byte >= 0x30 && byte <= 0x39) return byte - 0x30 + 52; // 0-9
  if (byte === 0x2b) return 62; // '+'
  if (byte === 0x2f) return 63; // '/'
  return -1;
}

/**
 * Strictly validates and decodes an OSC 52 payload (`<target>;<base64>`).
 * Fail-closed: refuses read queries (`?`), clipboard clear sequences (empty / 0 decoded bytes),
 * invalid targets, malformed base64, payloads > 100 KiB decoded bytes, and invalid UTF-8.
 */
export function decodeOsc52Write(
  targetBytes: ReadonlyArray<number> | Uint8Array,
  dataBytes: ReadonlyArray<number> | Uint8Array,
): Osc52DecodeResult {
  if (targetBytes.length > OSC52_MAX_TARGET_BYTES) {
    return { ok: false, reason: "invalid_target" };
  }
  for (let i = 0; i < targetBytes.length; i += 1) {
    if (!isValidTargetByte(targetBytes[i] ?? 0)) {
      return { ok: false, reason: "invalid_target" };
    }
  }
  const len = dataBytes.length;
  if (len === 0) {
    return { ok: false, reason: "clear_refused" };
  }
  if (len === 1 && dataBytes[0] === 0x3f /* '?' */) {
    return { ok: false, reason: "query_refused" };
  }
  if (len > OSC52_MAX_BASE64_CHARS || (len & 3) !== 0) {
    return { ok: false, reason: len > OSC52_MAX_BASE64_CHARS ? "too_large" : "invalid_base64" };
  }

  let pad = 0;
  if (dataBytes[len - 1] === 0x3d /* '=' */) pad += 1;
  if (dataBytes[len - 2] === 0x3d /* '=' */) pad += 1;
  // '=' cannot appear only at len - 2 without len - 1 also being '='.
  if (dataBytes[len - 2] === 0x3d && dataBytes[len - 1] !== 0x3d) {
    return { ok: false, reason: "invalid_base64" };
  }

  const decodedLen = (len >>> 2) * 3 - pad;
  if (decodedLen <= 0) {
    return { ok: false, reason: "clear_refused" };
  }
  if (decodedLen > OSC52_MAX_BYTES) {
    return { ok: false, reason: "too_large" };
  }

  const out = new Uint8Array(decodedLen);
  let outIndex = 0;
  for (let i = 0; i < len; i += 4) {
    const isLast = i + 4 === len;
    const v0 = base64Value(dataBytes[i] ?? 0);
    const v1 = base64Value(dataBytes[i + 1] ?? 0);
    const b2 = dataBytes[i + 2] ?? 0;
    const b3 = dataBytes[i + 3] ?? 0;
    const v2 = isLast && pad === 2 ? 0 : base64Value(b2);
    const v3 = isLast && pad >= 1 ? 0 : base64Value(b3);
    if (v0 < 0 || v1 < 0 || v2 < 0 || v3 < 0) {
      return { ok: false, reason: "invalid_base64" };
    }
    // Reject non-canonical trailing bits in padded final quantum.
    if (isLast && pad === 2 && (v1 & 0x0f) !== 0) {
      return { ok: false, reason: "invalid_base64" };
    }
    if (isLast && pad === 1 && (v2 & 0x03) !== 0) {
      return { ok: false, reason: "invalid_base64" };
    }
    const triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
    out[outIndex++] = (triple >>> 16) & 0xff;
    if (outIndex < decodedLen) out[outIndex++] = (triple >>> 8) & 0xff;
    if (outIndex < decodedLen) out[outIndex++] = triple & 0xff;
  }

  let text: string;
  try {
    text = strictUtf8Decoder.decode(out);
  } catch {
    return { ok: false, reason: "invalid_utf8" };
  }
  return { ok: true, text, byteLength: decodedLen };
}

type State =
  | "ground"
  | "escape"
  | "osc_code_0"
  | "osc_code_1"
  | "osc_code_sep"
  | "osc_52_target"
  | "osc_52_data"
  | "osc_52_escape"
  | "osc_ignore"
  | "osc_ignore_escape";

export interface Osc52Scanner {
  /** Feeds raw UTF-8 bytes or a string chunk; returns validated clipboard writes completed in this chunk. */
  scan(chunk: string | Uint8Array): string[];
  /** Discards any in-progress OSC 52 sequence (used on reset / history replay). */
  reset(): void;
}

/**
 * Streaming 7-bit-only OSC 52 parser (`ESC ] 52 ; <Pc> ; <Pd> (BEL | ESC \)`).
 * Never treats bare 8-bit C1 bytes `0x9d`/`0x9c` as OSC controls, preventing collisions with
 * UTF-8 multi-byte continuation bytes (e.g. Korean Hangul `'한'` = `0xed 0x95 0x9c`, `'핝'` = `0xed 0x95 0x9d`).
 * Non-52 OSC sequences drop immediately without buffering; CAN (`0x18`) / SUB (`0x1a`) abort cleanly.
 */
export function createOsc52Scanner(): Osc52Scanner {
  let state: State = "ground";
  let target: number[] = [];
  let data: number[] = [];

  const clearBuffers = () => {
    if (target.length > 0) target = [];
    if (data.length > 0) data = [];
  };

  const abortToGround = () => {
    clearBuffers();
    state = "ground";
  };

  const finishOsc52 = (writes: string[]) => {
    const result = decodeOsc52Write(target, data);
    clearBuffers();
    state = "ground";
    if (result.ok) writes.push(result.text);
  };

  const step = (code: number, writes: string[]) => {
    // CAN (0x18) and SUB (0x1a) immediately abort any active escape or OSC sequence.
    if (code === CAN || code === SUB) {
      abortToGround();
      return;
    }

    switch (state) {
      case "ground":
        if (code === ESC) state = "escape";
        return;

      case "escape":
        if (code === RBRACKET) {
          clearBuffers();
          state = "osc_code_0";
        } else if (code !== ESC) {
          state = "ground";
        }
        return;

      case "osc_code_0":
        if (code === DIGIT_5) state = "osc_code_1";
        else if (code === BEL) state = "ground";
        else if (code === ESC) state = "osc_ignore_escape";
        else state = "osc_ignore";
        return;

      case "osc_code_1":
        if (code === DIGIT_2) state = "osc_code_sep";
        else if (code === BEL) state = "ground";
        else if (code === ESC) state = "osc_ignore_escape";
        else state = "osc_ignore";
        return;

      case "osc_code_sep":
        if (code === SEMICOLON) state = "osc_52_target";
        else if (code === BEL) state = "ground";
        else if (code === ESC) state = "osc_ignore_escape";
        else state = "osc_ignore";
        return;

      case "osc_52_target":
        if (code === SEMICOLON) {
          state = "osc_52_data";
        } else if (code === BEL) {
          abortToGround();
        } else if (code === ESC) {
          clearBuffers();
          state = "osc_ignore_escape";
        } else if (target.length < OSC52_MAX_TARGET_BYTES && isValidTargetByte(code)) {
          target.push(code);
        } else {
          clearBuffers();
          state = "osc_ignore";
        }
        return;

      case "osc_52_data":
        if (code === BEL) {
          finishOsc52(writes);
        } else if (code === ESC) {
          state = "osc_52_escape";
        } else if (data.length < OSC52_MAX_BASE64_CHARS && code <= 0x7f) {
          data.push(code);
        } else {
          // Over 100 KiB cap or non-ASCII byte inside base64 payload: drop immediately.
          clearBuffers();
          state = "osc_ignore";
        }
        return;

      case "osc_52_escape":
        if (code === BACKSLASH) {
          finishOsc52(writes);
        } else if (code === RBRACKET) {
          clearBuffers();
          state = "osc_code_0";
        } else if (code === ESC) {
          clearBuffers();
          state = "escape";
        } else {
          abortToGround();
        }
        return;

      case "osc_ignore":
        if (code === BEL) state = "ground";
        else if (code === ESC) state = "osc_ignore_escape";
        return;

      case "osc_ignore_escape":
        if (code === BACKSLASH) state = "ground";
        else if (code === RBRACKET) {
          clearBuffers();
          state = "osc_code_0";
        } else if (code === ESC) {
          state = "escape";
        } else {
          state = "ground";
        }
        return;
    }
  };

  return {
    scan(chunk) {
      const writes: string[] = [];
      if (typeof chunk === "string") {
        for (let i = 0; i < chunk.length; i += 1) {
          step(chunk.charCodeAt(i), writes);
        }
      } else {
        for (let i = 0; i < chunk.length; i += 1) {
          step(chunk[i] ?? 0, writes);
        }
      }
      return writes;
    },
    reset() {
      abortToGround();
    },
  };
}
