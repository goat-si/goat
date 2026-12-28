// The pairing QR (design 9.1), its relay rules (9.3) and the pairing derivations (5.1), for the phone.
import { asciiEncode, concatBytes, fromBase64Url, toBase64Url } from "./bytes.ts";
import { hkdfSha256, sha256 } from "./crypto.ts";
import { PenError } from "./errors.ts";

/** Default Pen relay origins (dedicated Oracle Seoul relay first, then managed Worker fallbacks). */
export const DEFAULT_PEN_RELAYS = Object.freeze([
  "wss://158-180-76-7.sslip.io",
  "wss://goat2-pen-relay.pos090001.workers.dev",
  "wss://pen-relay.pos090001.workers.dev",
] as const);

/**
 * The relays that only stand by: a session dials one once every primary relay failed or stayed silent. The Rust clients
 * read the same from `role=standby` in their compiled lists. No relay stands by today.
 */
export const STANDBY_PEN_RELAYS: ReadonlyArray<string> = Object.freeze([]);

/** The schemes a GOAT 2 app build registers (packages/goat2-client/src/shared/mobileAppIdentity.ts APP_SCHEMES). */
export const PAIR_LINK_SCHEMES = Object.freeze(["goat2", "goat2-dev", "goat2-preview"] as const);
/** Legacy GOAT 1 schemes still accepted on scanned QR links while desktop/host binaries migrate. */
export const LEGACY_PAIR_LINK_SCHEMES = Object.freeze([
  "goat",
  "goat-dev",
  "goat-preview",
] as const);
const ACCEPTED_PAIR_LINK_SCHEMES: ReadonlyArray<string> = Object.freeze([
  ...PAIR_LINK_SCHEMES,
  ...LEGACY_PAIR_LINK_SCHEMES,
]);
export const PAIR_QR_VERSION = 1;
/** Version 2 adds the machine's direct addresses and allows a QR without relays (CONTRACT v1.7 "Pairing QR"). */
export const PAIR_QR_VERSION_DIRECT = 2;
export const PAIR_QR_MIN = 88;
/** The longest version 1 QR. */
export const PAIR_QR_MAX = 216;
/** The longest version 2 QR: the head, two 64-byte relays and four IPv6 addresses. */
export const PAIR_QR_V2_MAX = 86 + 2 * 65 + 1 + 4 * 19;
/** The most direct addresses a version 2 QR carries. */
export const PAIR_QR_MAX_DIRECT = 4;
/** An expiry this far past is still accepted: it is display and early refusal only; the daemon enforces the real one. */
export const PAIR_QR_SKEW_SECONDS = 60;
export const GOAT_SERVICE = "goat";

const HEAD = 86;

export interface PairQrFields {
  readonly nodeId: string;
  readonly serverNoisePub: Uint8Array;
  readonly secret: Uint8Array;
  /** Unix seconds. */
  readonly expiresAt: number;
  readonly relays: ReadonlyArray<string>;
  /**
   * The machine's direct addresses as canonical `ip:port` (`10.0.0.1:47021`, `[fd7a:115c:a1e0::9]:47021`), each in
   * RFC 1918, 100.64.0.0/10 or fc00::/7. Any address makes a version 2 QR; none (or absent) a version 1 QR.
   */
  readonly direct?: ReadonlyArray<string>;
}

export interface PairQr extends PairQrFields {
  /** Normalized wss origins, each on the compiled list. */
  readonly relays: ReadonlyArray<string>;
  /** Canonical `ip:port` texts in the QR's order; empty for a version 1 QR. Hints only: the Noise handshake decides. */
  readonly direct: ReadonlyArray<string>;
}

const qrError = (rule: string, message: string) => new PenError("qr/" + rule, message);

const BASE32 = "abcdefghijklmnopqrstuvwxyz234567";

function base32Encode(bytes: Uint8Array): string {
  const parts: string[] = [];
  let bits = 0;
  let value = 0;
  for (const byte of bytes) {
    value = (value << 8) | byte;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      parts.push(BASE32[(value >> bits) & 31] ?? "");
    }
    value &= (1 << bits) - 1;
  }
  if (bits > 0) parts.push(BASE32[(value << (5 - bits)) & 31] ?? "");
  return parts.join("");
}

function base32Decode(text: string): Uint8Array | null {
  if (!/^[a-z2-7]*$/.test(text)) return null;
  const out = new Uint8Array(Math.floor((text.length * 5) / 8));
  let bits = 0;
  let value = 0;
  let at = 0;
  for (const char of text) {
    value = (value << 5) | BASE32.indexOf(char);
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      out[at++] = (value >> bits) & 255;
      value &= (1 << bits) - 1;
    }
  }
  return base32Encode(out) === text ? out : null;
}

const HOST = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$/;

/** `wss://<host>` for an https or wss URL on port 443 with no userinfo, path, query or fragment; otherwise null. */
export function normalizeRelayOrigin(url: string): string | null {
  const match = /^(https|wss):\/\/([^/?#@:]+)(?::([0-9]{1,5}))?\/?$/i.exec(url);
  if (match === null) return null;
  const host = (match[2] ?? "").toLowerCase();
  if (match[3] !== undefined && match[3] !== "443") return null;
  return HOST.test(host) ? "wss://" + host : null;
}

/** A node's relays with those that only stand by named apart, as `SessionOptions` in race.ts takes them. */
export function withStandbyRelays(
  relays: ReadonlyArray<string>,
  standby: ReadonlyArray<string> = STANDBY_PEN_RELAYS,
): { readonly relays: ReadonlyArray<string>; readonly standbyRelays: ReadonlyArray<string> } {
  const marked = compiledOrigins(standby);
  const standsBy = (url: string) => marked.has(normalizeRelayOrigin(url) ?? "");
  return { relays, standbyRelays: relays.filter(standsBy) };
}

function compiledOrigins(compiled: ReadonlyArray<string>): Set<string> {
  const out = new Set<string>();
  for (const url of compiled) {
    const origin = normalizeRelayOrigin(url);
    if (origin !== null) out.add(origin);
  }
  return out;
}

/** A later relay list, kept to the compiled list; an empty result keeps the current list (design 9.3). */
export function filterRelays(
  compiled: ReadonlyArray<string>,
  offered: ReadonlyArray<string>,
  current: ReadonlyArray<string>,
): ReadonlyArray<string> {
  const allowed = compiledOrigins(compiled);
  const kept: Array<string> = [];
  for (const url of offered) {
    const origin = normalizeRelayOrigin(url);
    if (origin !== null && allowed.has(origin) && !kept.includes(origin)) kept.push(origin);
  }
  return kept.length > 0 ? kept : current;
}

/** RFC 1918, 100.64.0.0/10 (Tailscale's IPv4 range) or fc00::/7 (Tailscale's fd7a:115c:a1e0::/48 included). */
function directAddressAllowed(ip: Uint8Array): boolean {
  if (ip.length === 16) return ((ip[0] ?? 0) & 0xfe) === 0xfc;
  const a = ip[0] ?? 0;
  const b = ip[1] ?? 0;
  return (
    a === 10 ||
    (a === 172 && (b & 0xf0) === 16) ||
    (a === 192 && b === 168) ||
    (a === 100 && (b & 0xc0) === 64)
  );
}

/** RFC 5952 text of 16 bytes: lowercase, no leading zeros, the first longest run of two or more zero groups as ::. */
function ipv6Text(ip: Uint8Array): string {
  const groups: Array<number> = [];
  for (let i = 0; i < 16; i += 2) groups.push(((ip[i] ?? 0) << 8) | (ip[i + 1] ?? 0));
  let best = -1;
  let bestLength = 1;
  for (let i = 0; i < 8; ) {
    if (groups[i] !== 0) {
      i++;
      continue;
    }
    let j = i;
    while (j < 8 && groups[j] === 0) j++;
    if (j - i > bestLength) {
      best = i;
      bestLength = j - i;
    }
    i = j;
  }
  const hex = (part: ReadonlyArray<number>) => part.map((g) => g.toString(16)).join(":");
  return best < 0
    ? hex(groups)
    : hex(groups.slice(0, best)) + "::" + hex(groups.slice(best + bestLength));
}

function directText(ip: Uint8Array, port: number): string {
  return ip.length === 4 ? ip.join(".") + ":" + port : "[" + ipv6Text(ip) + "]:" + port;
}

function parseIpv6(text: string): Uint8Array | null {
  const halves = text.split("::");
  if (halves.length > 2) return null;
  const groups = (part: string) => (part === "" ? [] : part.split(":"));
  const head = groups(halves[0] ?? "");
  const tail = halves.length === 2 ? groups(halves[1] ?? "") : [];
  const missing = 8 - head.length - tail.length;
  if (halves.length === 2 ? missing < 1 : missing !== 0) return null;
  const all = [...head, ...new Array<string>(halves.length === 2 ? missing : 0).fill("0"), ...tail];
  const out = new Uint8Array(16);
  for (const [index, group] of all.entries()) {
    if (!/^[0-9a-f]{1,4}$/.test(group)) return null;
    const value = parseInt(group, 16);
    out[index * 2] = value >> 8;
    out[index * 2 + 1] = value & 255;
  }
  return out;
}

/** The family, address bytes and port of a canonical `ip:port` text, or null. */
function parseDirect(text: string): { readonly ip: Uint8Array; readonly port: number } | null {
  const v4 = /^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3}):([0-9]{1,5})$/.exec(text);
  const v6 = /^\[([0-9a-f:]+)\]:([0-9]{1,5})$/.exec(text);
  let ip: Uint8Array | null = null;
  let port = -1;
  if (v4 !== null) {
    const octets = v4.slice(1, 5).map(Number);
    if (octets.every((octet) => octet <= 255)) ip = Uint8Array.from(octets);
    port = Number(v4[5]);
  } else if (v6 !== null) {
    ip = parseIpv6(v6[1] ?? "");
    port = Number(v6[2]);
  }
  if (ip === null || port > 65535) return null;
  return directText(ip, port) === text ? { ip, port } : null;
}

function encodeDirect(direct: ReadonlyArray<string>): Uint8Array {
  if (direct.length > PAIR_QR_MAX_DIRECT)
    throw qrError("direct-count", "a pairing QR names at most four direct addresses");
  const seen = new Set<string>();
  const out: Array<number> = [direct.length];
  for (const text of direct) {
    const parsed = parseDirect(text);
    if (parsed === null || !directAddressAllowed(parsed.ip))
      throw qrError("direct-address", "a direct address is a private or Tailscale ip:port");
    if (parsed.port === 0) throw qrError("direct-port", "a direct address has a port 1 to 65535");
    if (seen.has(text)) throw qrError("direct-duplicate", "a direct address is named twice");
    seen.add(text);
    out.push(parsed.ip.length === 4 ? 4 : 6, ...parsed.ip, parsed.port >> 8, parsed.port & 255);
  }
  return Uint8Array.from(out);
}

export function encodePairQr(fields: PairQrFields): Uint8Array {
  const nodeId = base32Decode(fields.nodeId);
  if (nodeId === null || nodeId.length !== 16)
    throw qrError("node-id", "node id is not 26 base32 characters");
  // Never write what decodePairQr refuses.
  if (fields.serverNoisePub.length !== 32 || fields.serverNoisePub.every((byte) => byte === 0))
    throw qrError("server-key", "server key is not 32 bytes or is zero");
  if (fields.secret.length !== 32) throw qrError("secret", "the secret is not 32 bytes");
  const direct = fields.direct ?? [];
  const version = direct.length > 0 ? PAIR_QR_VERSION_DIRECT : PAIR_QR_VERSION;
  if (fields.relays.length > 2 || (version === PAIR_QR_VERSION && fields.relays.length < 1))
    throw qrError("relay-count", "a pairing QR names one or two relays, or none beside a direct address");
  const origins: Array<string> = [];
  for (const relay of fields.relays) {
    if (relay.length < 1 || relay.length > 64)
      throw qrError("relay-length", "a relay URL is 1 to 64 bytes");
    const origin = normalizeRelayOrigin(relay);
    if (origin === null)
      throw qrError("relay-url", "a relay URL must be https or wss on port 443 with no path");
    if (origins.includes(origin)) throw qrError("relay-duplicate", "a relay is named twice");
    origins.push(origin);
  }
  const relays = fields.relays.map((relay) => asciiEncode(relay));
  const head = new Uint8Array(HEAD);
  head[0] = version;
  head.set(nodeId, 1);
  head.set(fields.serverNoisePub, 17);
  head.set(fields.secret, 49);
  new DataView(head.buffer).setUint32(81, fields.expiresAt);
  head[85] = relays.length;
  const tail = version === PAIR_QR_VERSION ? [] : [encodeDirect(direct)];
  return concatBytes(
    head,
    ...relays.flatMap((relay) => [Uint8Array.of(relay.length), relay]),
    ...tail,
  );
}

/** The longest payload parameter: unpadded base64url of PAIR_QR_V2_MAX bytes. */
const PAIR_LINK_PAYLOAD_MAX = Math.ceil((PAIR_QR_V2_MAX * 4) / 3);

function payloadOf(input: string | Uint8Array): Uint8Array {
  if (input instanceof Uint8Array) return input;
  // A scanned link is bounded before anything is matched or decoded: a long one costs nothing to refuse.
  const prefixMax =
    Math.max(...ACCEPTED_PAIR_LINK_SCHEMES.map((scheme) => scheme.length)) + "://pair?pen=".length;
  if (input.length > prefixMax + PAIR_LINK_PAYLOAD_MAX) {
    throw qrError("length", "a pairing QR is 88 to 293 bytes");
  }
  const match = /^([a-z0-9-]+):\/\/pair\?pen=([A-Za-z0-9_-]+)$/.exec(input);
  const scheme = match?.[1];
  const bytes = match?.[2] === undefined ? null : fromBase64Url(match[2]);
  if (scheme === undefined || !ACCEPTED_PAIR_LINK_SCHEMES.includes(scheme) || bytes === null) {
    throw qrError("link", "not a GOAT Pen pairing link");
  }
  return bytes;
}

/** Decodes a scanned Pen pairing QR, refusing the whole QR on any rule of design 9.1 and 9.3. */
export function decodePairQr(
  input: string | Uint8Array,
  options: { readonly compiledRelays: ReadonlyArray<string>; readonly nowSeconds: number },
): PairQr {
  const bytes = payloadOf(input);
  if (bytes.length < PAIR_QR_MIN || bytes.length > PAIR_QR_V2_MAX) {
    throw qrError("length", "a pairing QR is 88 to 293 bytes");
  }
  const version = bytes[0];
  if (version !== PAIR_QR_VERSION && version !== PAIR_QR_VERSION_DIRECT)
    throw qrError("version", "unknown pairing QR version");
  if (version === PAIR_QR_VERSION && bytes.length > PAIR_QR_MAX) {
    throw qrError("length", "a version 1 pairing QR is 88 to 216 bytes");
  }
  const nodeId = base32Encode(bytes.subarray(1, 17));
  const serverNoisePub = bytes.slice(17, 49);
  if (serverNoisePub.every((byte) => byte === 0)) throw qrError("server-key", "server key is zero");
  const secret = bytes.slice(49, 81);
  const expiresAt = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(81);
  const count = bytes[85] ?? 0;
  if (count > 2 || (version === PAIR_QR_VERSION && count < 1))
    throw qrError("relay-count", "a pairing QR names one or two relays, or none beside a direct address");
  const allowed = compiledOrigins(options.compiledRelays);
  const relays: Array<string> = [];
  let at = HEAD;
  for (let i = 0; i < count; i++) {
    const length = bytes[at] ?? 0;
    if (length < 1 || length > 64) throw qrError("relay-length", "a relay URL is 1 to 64 bytes");
    if (at + 1 + length > bytes.length) throw qrError("length", "the QR ends inside a relay URL");
    const raw = bytes.subarray(at + 1, at + 1 + length);
    at += 1 + length;
    const text = raw.every((byte) => byte >= 0x21 && byte <= 0x7e)
      ? String.fromCharCode(...raw)
      : "";
    const origin = normalizeRelayOrigin(text);
    if (origin === null)
      throw qrError("relay-url", "a relay URL must be https or wss on port 443 with no path");
    if (relays.includes(origin)) throw qrError("relay-duplicate", "a relay is named twice");
    if (!allowed.has(origin))
      throw qrError("relay-not-allowed", "a relay is not one this app dials");
    relays.push(origin);
  }
  const direct: Array<string> = [];
  if (version === PAIR_QR_VERSION_DIRECT) {
    if (at >= bytes.length) throw qrError("length", "the QR ends before its address count");
    const n = bytes[at] ?? 0;
    at += 1;
    if (n > PAIR_QR_MAX_DIRECT)
      throw qrError("direct-count", "a pairing QR names at most four direct addresses");
    for (let i = 0; i < n; i++) {
      const family = bytes[at];
      if (family === undefined) throw qrError("length", "the QR ends inside a direct address");
      if (family !== 4 && family !== 6)
        throw qrError("direct-family", "a direct address is IPv4 (4) or IPv6 (6)");
      const size = family === 4 ? 4 : 16;
      if (at + 1 + size + 2 > bytes.length)
        throw qrError("length", "the QR ends inside a direct address");
      const ip = bytes.slice(at + 1, at + 1 + size);
      const port = ((bytes[at + 1 + size] ?? 0) << 8) | (bytes[at + 2 + size] ?? 0);
      at += 1 + size + 2;
      if (!directAddressAllowed(ip))
        throw qrError("direct-address", "a direct address is a private or Tailscale address");
      if (port === 0) throw qrError("direct-port", "a direct address has a port 1 to 65535");
      const text = directText(ip, port);
      if (direct.includes(text))
        throw qrError("direct-duplicate", "a direct address is named twice");
      direct.push(text);
    }
  }
  if (at !== bytes.length) throw qrError("trailing", "bytes follow the last relay or address");
  if (options.nowSeconds > expiresAt + PAIR_QR_SKEW_SECONDS)
    throw qrError("expired", "the pairing QR expired");
  return { nodeId, serverNoisePub, secret, expiresAt, relays, direct };
}

/** I = base64url(SHA-256(`${proto}/1 invite` || S)[0..12]). */
export function joinInviteId(secret: Uint8Array, proto = "pen"): string {
  return toBase64Url(sha256(asciiEncode(proto + "/1 invite"), secret).subarray(0, 12));
}

/** psk = HKDF-SHA256(S, salt empty, info `${proto}/1 join psk` || nodeId || serverNoisePub, 32). */
export function joinPsk(
  secret: Uint8Array,
  nodeId: string,
  serverNoisePub: Uint8Array,
  proto = "pen",
): Uint8Array {
  const info = concatBytes(asciiEncode(proto + "/1 join psk" + nodeId), serverNoisePub);
  return hkdfSha256(secret, new Uint8Array(0), info, 32);
}

/** I = base64url(SHA-256(`${proto}/1 service invite` || S)[0..12]). */
export function serviceInviteId(secret: Uint8Array, proto = "pen"): string {
  return toBase64Url(sha256(asciiEncode(proto + "/1 service invite"), secret).subarray(0, 12));
}

/** psk = HKDF-SHA256(S, salt empty, info `${proto}/1 service psk` || nodeId || serverNoisePub || N, 32). */
export function servicePsk(
  secret: Uint8Array,
  nodeId: string,
  serverNoisePub: Uint8Array,
  name: string,
  proto = "pen",
): Uint8Array {
  const info = concatBytes(
    asciiEncode(proto + "/1 service psk" + nodeId),
    serverNoisePub,
    asciiEncode(name),
  );
  return hkdfSha256(secret, new Uint8Array(0), info, 32);
}

/** sas = SHA-256("goat-pair/1 sas" || h). */
export function pairingSas(handshakeHash: Uint8Array): Uint8Array {
  return sha256(asciiEncode("goat-pair/1 sas"), handshakeHash);
}

/** Six digits: big-endian u64 of sas[0..8] mod 10^6, computed with safe integers. */
export function pairingCode(sas: Uint8Array): string {
  if (sas.length < 8) throw new PenError("sas-invalid", "sas is shorter than 8 bytes");
  const view = new DataView(sas.buffer, sas.byteOffset, 8);
  const high = view.getUint32(0);
  const low = view.getUint32(4);
  const value = ((high % 1_000_000) * (2 ** 32 % 1_000_000) + low) % 1_000_000;
  return value.toString().padStart(6, "0");
}

/** Message 1 payload for a pairing handshake (kind 0x03), in Go's Payload member order. */
export function servicePairPayload(name: string, inviteId: string) {
  return { v: 1, stream: "service-pair", invite: inviteId, name };
}

/** Message 1 payload for a client session (kind 0x01). */
export function servicePayload(name: string) {
  return { v: 1, stream: "service", name };
}
