/**
 * Transport negotiation (Part 9 P9-1 + Part 14/16 `client_ws.zstd/1`).
 *
 * The phone offers only what its native bridge and codec can honour:
 * - SchemaBinary (`codec/schema-binary-v1` + `flow/credit-window-v1`) when the native bridge
 *   exposes `offerSchemaBinary` / `sendSchemaBinary`.
 * - `client_ws.zstd/1` + pinned dictionary (`dict:09b78446ef28d6cc`) when the build enables
 *   client_ws.zstd/1 decoding.
 *
 * The host's grant must stay within the offer and keep SchemaBinary and the credit window together;
 * any unrecognized or mismatched zstd dictionary hash fails closed to uncompressed JSON (`zstd: "off"`).
 */

import {
  CLIENT_WS_ZSTD_MAGIC_0,
  CLIENT_WS_ZSTD_MAGIC_1,
  decodeClientWsBinaryFrame,
  type ClientWsBinaryDecodeResult,
  type ClientWsZstdGrantedMode,
} from "@goat2/client/client-ws-zstd";

export const TRANSPORT_QUIC_V1 = "transport/quic-v1";
export const CODEC_SCHEMA_BINARY_V1 = "codec/schema-binary-v1";
export const FLOW_CREDIT_WINDOW_V1 = "flow/credit-window-v1";
export const CODEC_ZSTD_V1 = "codec/zstd-v1";
export const CLIENT_WS_ZSTD_CAP = "client_ws.zstd/1";
export const CLIENT_WS_ZSTD_DICT_PREFIX = "dict:";
export const CLIENT_WS_ZSTD_DICT_CAP = "dict:09b78446ef28d6cc";

export const NEGOTIATE_TYPE = "transport_negotiate";
export const NEGOTIATED_TYPE = "transport_negotiated";

export type ClientWsZstdMode = ClientWsZstdGrantedMode;

/**
 * The native calls SchemaBinary needs (goat-pen Go Socket.OfferSchemaBinary / SendSchemaBinary). The
 * native side sends the offer and applies the host's grant in its own read loop, before the next frame,
 * so an S2 frame right behind the grant is never refused; the same grant also reaches JS as text.
 */
export interface SchemaBinaryNative {
  offerSchemaBinary(socketId: string, reqId: string): Promise<void>;
  sendSchemaBinary(socketId: string, text: string): Promise<void>;
}

/** The native module's binary calls, when it has them. */
export function schemaBinaryNative(native: unknown): SchemaBinaryNative | undefined {
  if (typeof native !== "object" || native === null) return undefined;
  // Checked with `in` first: a module namespace (or a strict mock of one) may throw on a missing export.
  if (!("offerSchemaBinary" in native) || !("sendSchemaBinary" in native)) return undefined;
  const candidate = native as Partial<Record<keyof SchemaBinaryNative, unknown>>;
  if (typeof candidate.offerSchemaBinary !== "function" || typeof candidate.sendSchemaBinary !== "function") return undefined;
  return native as SchemaBinaryNative;
}

/**
 * Native calls required before a socket may offer `client_ws.zstd/1`: the native reader must
 * decode inbound `Z1` binary frames (rather than refusing binary messages with 1003).
 */
export interface ClientWsZstdNative {
  offerClientWsZstd(socketId: string, reqId: string, offer: readonly string[]): Promise<void>;
}

/** The native module's `client_ws.zstd/1` offer hook, when the bridge can decode inbound `Z1` frames. */
export function clientWsZstdNative(native: unknown): ClientWsZstdNative | undefined {
  if (typeof native !== "object" || native === null) return undefined;
  if (!("offerClientWsZstd" in native)) return undefined;
  const candidate = native as Partial<Record<keyof ClientWsZstdNative, unknown>>;
  if (typeof candidate.offerClientWsZstd !== "function") return undefined;
  return native as ClientWsZstdNative;
}

export interface LocalOfferOptions {
  /** Include `client_ws.zstd/1` + pinned `dict:09b78446ef28d6cc` when the transport path can decode Z1 frames. */
  readonly clientWsZstd?: boolean;
}

/** What this phone offers: SchemaBinary when native exposes it, optional `client_ws.zstd/1` + pinned dict, no QUIC. */
export function localOffer(native: unknown, options?: LocalOfferOptions): readonly string[] {
  const tokens: string[] = [];
  if (schemaBinaryNative(native) !== undefined) {
    tokens.push(CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1);
  }
  if (options?.clientWsZstd === true || clientWsZstdNative(native) !== undefined) {
    tokens.push(CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP);
  }
  return tokens;
}

export type GrantResult =
  | { readonly kind: "not-a-grant" }
  | {
      readonly kind: "granted";
      readonly tokens: readonly string[];
      readonly binary: boolean;
      readonly zstd: ClientWsZstdMode;
      readonly dictMismatch: boolean;
    }
  | { readonly kind: "refused"; readonly reason: string };

/** Reads a host message: `not-a-grant` for every other frame. */
export function readGrant(text: string, offer: readonly string[], reqId: string): GrantResult {
  if (!text.includes(NEGOTIATED_TYPE)) return { kind: "not-a-grant" };
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { kind: "not-a-grant" };
  }
  if (typeof value !== "object" || value === null) return { kind: "not-a-grant" };
  const frame = value as {
    type?: unknown;
    reqId?: unknown;
    granted?: unknown;
    error?: unknown;
    dictMismatch?: unknown;
  };
  if (frame.type !== NEGOTIATED_TYPE || frame.reqId !== reqId) return { kind: "not-a-grant" };
  if (typeof frame.error === "string") return { kind: "refused", reason: frame.error };
  if (!Array.isArray(frame.granted) || !frame.granted.every((token) => typeof token === "string")) {
    return { kind: "refused", reason: "malformed grant" };
  }
  const tokens = frame.granted as string[];
  const offeredDict = offer.find((token) => token.startsWith(CLIENT_WS_ZSTD_DICT_PREFIX));
  const beyond = tokens.find(
    (token) => !offer.includes(token) && !(offeredDict !== undefined && token.startsWith(CLIENT_WS_ZSTD_DICT_PREFIX)),
  );
  if (beyond !== undefined) return { kind: "refused", reason: `grant names ${beyond}, which was not offered` };
  const codec = tokens.includes(CODEC_SCHEMA_BINARY_V1);
  if (codec !== tokens.includes(FLOW_CREDIT_WINDOW_V1)) {
    return { kind: "refused", reason: "schema-binary and credit-window come together" };
  }

  const dictTokens = tokens.filter((token) => token.startsWith(CLIENT_WS_ZSTD_DICT_PREFIX));
  const grantedZstd = tokens.includes(CLIENT_WS_ZSTD_CAP);
  if (dictTokens.length > 0 && !grantedZstd) {
    return { kind: "refused", reason: "zstd dictionary requires client_ws.zstd/1" };
  }
  let zstd: ClientWsZstdMode = "off";
  let dictMismatch = frame.dictMismatch === true;
  if (!dictMismatch && grantedZstd) {
    if (dictTokens.length === 0) {
      zstd = "raw";
    } else if (dictTokens.length === 1 && dictTokens[0] === CLIENT_WS_ZSTD_DICT_CAP) {
      zstd = "dict";
    } else {
      // Unrecognized or mismatched dictionary hash: fail closed to uncompressed JSON.
      zstd = "off";
      dictMismatch = true;
    }
  }
  return { kind: "granted", tokens, binary: codec, zstd, dictMismatch };
}

/** True when `bytes` begins with the 2-byte `Z1` (`client_ws.zstd/1`) magic. */
export function looksLikeClientWsZstd(bytes: Uint8Array): boolean {
  return bytes.length >= 2 && bytes[0] === CLIENT_WS_ZSTD_MAGIC_0 && bytes[1] === CLIENT_WS_ZSTD_MAGIC_1;
}

/** Decodes one `Z1` binary frame under the negotiated mode, falling closed on any violation. */
export function decodeClientWsZstdFrame(
  data: ArrayBuffer | Uint8Array,
  mode: ClientWsZstdMode,
): ClientWsBinaryDecodeResult {
  return decodeClientWsBinaryFrame(data, mode);
}
