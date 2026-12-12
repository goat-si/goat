// Browser/Phone <-> Host `client_ws.zstd/1` framing, negotiation, and fail-open decoding (P14-3).
// Exported ONLY via `@goat2/client/client-ws-zstd` (never from root `src/index.ts`) so `apps/web`
// lazy-loads it without growing the production entry chunk.

import { HOST_FRAME_MAX_BYTES } from "@goat2/contracts-rs";
import {
  CLIENT_WS_ZSTD_CAP,
  CLIENT_WS_ZSTD_DICT_BYTES,
  CLIENT_WS_ZSTD_DICT_CAP,
  CLIENT_WS_ZSTD_DICT_ID,
  CLIENT_WS_ZSTD_DICT_SHA256_16,
  loadClientWsZstdDict,
} from "@goat2/contracts-rs/client-ws-dict";
import {
  ZSTD_WINDOW_LOG_MAX,
  parseZstdDictionary,
  zstdDecompress,
  type ParsedZstdDict,
} from "./zstdDecode.ts";

// Local WHATWG TextDecoder typing matching packages/goat2-client/src/shared/filePreview.ts:17
// (packages/goat2-client compiles with lib: ["ESNext"], types: []).
declare const TextDecoder:
  | (new (
      label?: string,
      options?: { fatal?: boolean; ignoreBOM?: boolean },
    ) => { decode(input?: Uint8Array): string })
  | undefined;

export const CLIENT_WS_ZSTD_MAGIC_0 = 0x5a; // 'Z'
export const CLIENT_WS_ZSTD_MAGIC_1 = 0x31; // '1'
export const CLIENT_WS_ZSTD_HEADER_LEN = 8;
export const CLIENT_WS_ZSTD_TAG_IDENTITY = 0x00;
export const CLIENT_WS_ZSTD_TAG_RAW = 0x01;
export const CLIENT_WS_ZSTD_TAG_DICT = 0x02;

export type ClientWsZstdGrantedMode = "off" | "raw" | "dict";

export type ClientWsBinaryDecodeError =
  | "truncated"
  | "invalid_header"
  | "not_negotiated"
  | "too_large"
  | "bad_compression"
  | "not_utf8";

export type ClientWsBinaryDecodeResult =
  | { readonly ok: true; readonly text: string }
  | { readonly ok: false; readonly reason: ClientWsBinaryDecodeError };

export interface ClientWsZstdNegotiationReply {
  readonly mode: ClientWsZstdGrantedMode;
  readonly dictMismatch: boolean;
}

export interface ClientWsZstdCodec {
  readonly dictHash: string;
  readonly offerFrame: (reqId?: string) => string;
  readonly parseNegotiated: (frame: Readonly<Record<string, unknown>>) => ClientWsZstdNegotiationReply;
  readonly decodeBinary: (
    data: ArrayBuffer | Uint8Array,
    mode: ClientWsZstdGrantedMode,
    maxBytes?: number,
  ) => ClientWsBinaryDecodeResult;
}

let cachedParsedDict: ParsedZstdDict | null = null;
let cachedUtf8Decoder: { decode(input?: Uint8Array): string } | null | undefined;

function getParsedDict(): ParsedZstdDict {
  if (cachedParsedDict === null) {
    const raw = loadClientWsZstdDict();
    if (raw.length !== CLIENT_WS_ZSTD_DICT_BYTES) {
      throw new Error("zstd: pinned dictionary byte length mismatch");
    }
    const parsed = parseZstdDictionary(raw);
    if (parsed.id !== CLIENT_WS_ZSTD_DICT_ID) {
      throw new Error("zstd: pinned dictionary id mismatch");
    }
    cachedParsedDict = parsed;
  }
  return cachedParsedDict;
}

const UTF16_CHUNK = 8192;

function decodeUtf8Strict(bytes: Uint8Array): string | null {
  if (cachedUtf8Decoder === undefined) {
    cachedUtf8Decoder =
      typeof TextDecoder === "function" ? new TextDecoder("utf-8", { fatal: true }) : null;
  }
  if (cachedUtf8Decoder !== null) {
    try {
      return cachedUtf8Decoder.decode(bytes);
    } catch {
      return null;
    }
  }
  // Pure ESNext strict UTF-8 decoder fallback (rejects surrogates, overlongs, and > U+10FFFF).
  // Code units are collected and turned into a string once (Hermes copies a string on every +=).
  const units: number[] = [];
  let i = 0;
  const len = bytes.length;
  while (i < len) {
    const b0 = (bytes[i++] ?? 0);
    if (b0 < 0x80) {
      units.push(b0);
    } else if ((b0 & 0xe0) === 0xc0) {
      if (i >= len) return null;
      const b1 = (bytes[i++] ?? 0);
      if ((b1 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f);
      if (cp < 0x80) return null;
      units.push(cp);
    } else if ((b0 & 0xf0) === 0xe0) {
      if (i + 1 >= len) return null;
      const b1 = (bytes[i++] ?? 0);
      const b2 = (bytes[i++] ?? 0);
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f);
      if (cp < 0x800 || (cp >= 0xd800 && cp <= 0xdfff)) return null;
      units.push(cp);
    } else if ((b0 & 0xf8) === 0xf0) {
      if (i + 2 >= len) return null;
      const b1 = (bytes[i++] ?? 0);
      const b2 = (bytes[i++] ?? 0);
      const b3 = (bytes[i++] ?? 0);
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80 || (b3 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f);
      if (cp < 0x10000 || cp > 0x10ffff) return null;
      const s = cp - 0x10000;
      units.push(0xd800 | (s >>> 10), 0xdc00 | (s & 0x3ff));
    } else {
      return null;
    }
  }
  // Chunked so a large frame never exceeds the engine's argument limit for fromCharCode.
  const parts: string[] = [];
  for (let start = 0; start < units.length; start += UTF16_CHUNK) {
    parts.push(String.fromCharCode(...units.slice(start, start + UTF16_CHUNK)));
  }
  return parts.join("");
}

/** Builds a `transport_negotiate` text frame offering `client_ws.zstd/1` + pinned dictionary hash. */
export function buildClientWsZstdOffer(
  reqId = "client_ws_zstd",
  dictCap: string | null = CLIENT_WS_ZSTD_DICT_CAP,
): string {
  const offer = dictCap ? [CLIENT_WS_ZSTD_CAP, dictCap] : [CLIENT_WS_ZSTD_CAP];
  return JSON.stringify({ type: "transport_negotiate", reqId, offer });
}

/** Parses a `transport_negotiated` reply and validates the granted `client_ws.zstd/1` mode. */
export function parseClientWsZstdNegotiated(
  frame: Readonly<Record<string, unknown>>,
  expectedDictCap: string = CLIENT_WS_ZSTD_DICT_CAP,
): ClientWsZstdNegotiationReply {
  const dictMismatch = frame.dictMismatch === true;
  if (dictMismatch || !Array.isArray(frame.granted)) {
    return { mode: "off", dictMismatch };
  }
  const tokens = frame.granted.filter((t): t is string => typeof t === "string");
  if (!tokens.includes(CLIENT_WS_ZSTD_CAP)) {
    return { mode: "off", dictMismatch: false };
  }
  const dictTokens = tokens.filter((t) => t.startsWith("dict:"));
  if (dictTokens.length === 0) {
    return { mode: "raw", dictMismatch: false };
  }
  if (dictTokens.length === 1 && dictTokens[0] === expectedDictCap) {
    return { mode: "dict", dictMismatch: false };
  }
  // Host granted an unrecognized dictionary hash: fail closed to identity.
  return { mode: "off", dictMismatch: true };
}

/** Decodes one `Z1` binary envelope into UTF-8 JSON text under the negotiated mode and 8 MiB cap. */
export function decodeClientWsBinaryFrame(
  data: ArrayBuffer | Uint8Array,
  mode: ClientWsZstdGrantedMode,
  dict?: ParsedZstdDict,
  maxBytes: number = HOST_FRAME_MAX_BYTES,
): ClientWsBinaryDecodeResult {
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
  if (bytes.length < CLIENT_WS_ZSTD_HEADER_LEN) {
    if (
      bytes.length >= 2 &&
      bytes[0] === CLIENT_WS_ZSTD_MAGIC_0 &&
      bytes[1] === CLIENT_WS_ZSTD_MAGIC_1 &&
      mode === "off"
    ) {
      return { ok: false, reason: "not_negotiated" };
    }
    return { ok: false, reason: "truncated" };
  }
  if (bytes[0] !== CLIENT_WS_ZSTD_MAGIC_0 || bytes[1] !== CLIENT_WS_ZSTD_MAGIC_1) {
    return { ok: false, reason: "invalid_header" };
  }
  if (mode === "off") {
    return { ok: false, reason: "not_negotiated" };
  }
  const tag = (bytes[2] ?? 0);
  const flags = (bytes[3] ?? 0);
  if (flags !== 0) {
    return { ok: false, reason: "invalid_header" };
  }
  if (tag !== CLIENT_WS_ZSTD_TAG_IDENTITY && tag !== CLIENT_WS_ZSTD_TAG_RAW && tag !== CLIENT_WS_ZSTD_TAG_DICT) {
    return { ok: false, reason: "invalid_header" };
  }
  if (tag === CLIENT_WS_ZSTD_TAG_DICT && mode !== "dict") {
    return { ok: false, reason: "not_negotiated" };
  }

  const declaredLen =
    (((bytes[4] ?? 0) << 24) | ((bytes[5] ?? 0) << 16) | ((bytes[6] ?? 0) << 8) | (bytes[7] ?? 0)) >>> 0;
  const cap = Math.min(maxBytes, HOST_FRAME_MAX_BYTES);
  if (declaredLen > cap) {
    return { ok: false, reason: "too_large" };
  }

  const payload = bytes.subarray(CLIENT_WS_ZSTD_HEADER_LEN);
  let raw: Uint8Array;
  if (tag === CLIENT_WS_ZSTD_TAG_IDENTITY) {
    if (payload.length !== declaredLen) {
      return { ok: false, reason: "invalid_header" };
    }
    raw = payload;
  } else {
    const activeDict = tag === CLIENT_WS_ZSTD_TAG_DICT ? (dict ?? getParsedDict()) : undefined;
    try {
      raw = zstdDecompress(payload, {
        ...(activeDict !== undefined ? { dict: activeDict } : {}),
        maxOutputBytes: cap,
        expectedOutputBytes: declaredLen,
        maxWindowLog: ZSTD_WINDOW_LOG_MAX,
      });
    } catch {
      return { ok: false, reason: "bad_compression" };
    }
  }

  const text = decodeUtf8Strict(raw);
  if (text === null) {
    return { ok: false, reason: "not_utf8" };
  }
  return { ok: true, text };
}

/** Instantiates a ready-to-use `client_ws.zstd/1` codec with the pinned 32 KiB dictionary parsed once. */
export function createClientWsZstdCodec(): ClientWsZstdCodec {
  const dict = getParsedDict();
  return {
    dictHash: CLIENT_WS_ZSTD_DICT_SHA256_16,
    offerFrame: (reqId?: string) => buildClientWsZstdOffer(reqId, CLIENT_WS_ZSTD_DICT_CAP),
    parseNegotiated: (frame) => parseClientWsZstdNegotiated(frame, CLIENT_WS_ZSTD_DICT_CAP),
    decodeBinary: (data, mode, maxBytes = HOST_FRAME_MAX_BYTES) =>
      decodeClientWsBinaryFrame(data, mode, dict, maxBytes),
  };
}
