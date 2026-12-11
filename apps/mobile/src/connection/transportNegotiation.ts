/**
 * Transport negotiation (Part 9 P9-1). The phone offers only what its native bridge can do: the
 * SchemaBinary codec with the credit window when the bridge exposes the binary calls, nothing
 * otherwise (and then it sends no offer at all). The host's grant must be a subset of the offer and
 * keep the codec and the credit window together, or the socket stays on text.
 */

export const TRANSPORT_QUIC_V1 = "transport/quic-v1";
export const CODEC_SCHEMA_BINARY_V1 = "codec/schema-binary-v1";
export const FLOW_CREDIT_WINDOW_V1 = "flow/credit-window-v1";
export const CODEC_ZSTD_V1 = "codec/zstd-v1";

export const NEGOTIATE_TYPE = "transport_negotiate";
export const NEGOTIATED_TYPE = "transport_negotiated";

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

/** What this phone offers: no zstd (no decoder) and no QUIC (no QUIC path on the phone yet). */
export function localOffer(native: unknown): readonly string[] {
  return schemaBinaryNative(native) === undefined ? [] : [CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1];
}

export type GrantResult =
  | { readonly kind: "not-a-grant" }
  | { readonly kind: "granted"; readonly tokens: readonly string[]; readonly binary: boolean }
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
  const frame = value as { type?: unknown; reqId?: unknown; granted?: unknown; error?: unknown };
  if (frame.type !== NEGOTIATED_TYPE || frame.reqId !== reqId) return { kind: "not-a-grant" };
  if (typeof frame.error === "string") return { kind: "refused", reason: frame.error };
  if (!Array.isArray(frame.granted) || !frame.granted.every((token) => typeof token === "string")) {
    return { kind: "refused", reason: "malformed grant" };
  }
  const tokens = frame.granted as string[];
  const beyond = tokens.find((token) => !offer.includes(token));
  if (beyond !== undefined) return { kind: "refused", reason: `grant names ${beyond}, which was not offered` };
  const codec = tokens.includes(CODEC_SCHEMA_BINARY_V1);
  if (codec !== tokens.includes(FLOW_CREDIT_WINDOW_V1)) {
    return { kind: "refused", reason: "schema-binary and credit-window come together" };
  }
  return { kind: "granted", tokens, binary: codec };
}
