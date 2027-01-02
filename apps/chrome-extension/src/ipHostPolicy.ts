// Pure IPv4/IPv6/SSRF/authority/hostname classification and Layer 1 self-origin policy.
// Blocks cloud metadata, GOAT control UI self-origins, and non-routable/obfuscated forms
// while permitting user-reachable localhost/RFC1918/CGNAT/ULA/VPN sites.

import { networkRanges } from "@goat2/secret-redaction";

export type IpAddressClass = "public" | "private_or_loopback" | "metadata_or_link_local";

const METADATA_HOSTS = new Set([
  "metadata",
  "metadata.google.internal",
  "metadata.goog",
  "metadata.azure.internal",
  "instance-data",
  "instance-data.ec2.internal",
]);

const METADATA_HOST_SUFFIXES: readonly string[] = [
  ".metadata.google.internal",
  ".metadata.goog",
  ".metadata.azure.internal",
  ".instance-data.ec2.internal",
];

const PRIVATE_DNS_SUFFIXES: readonly string[] = [
  ".localhost",
  ".local",
  ".ts.net",
  ".home.arpa",
  ".internal",
  ".corp",
  ".lan",
  ".intranet",
  ".vpn",
  ".private",
  ".localdomain",
];

const PRIVATE_EXACT_HOSTNAMES = new Set(["localhost", "local", "ts.net"]);

/** Authoritative GOAT control UI hosted origins (docs.goat.si intentionally excluded). */
export const GOAT_CONTROL_EXACT_HOSTS: ReadonlySet<string> = new Set([
  "app.trygoat.ai",
  "auth.trygoat.ai",
  "relay.trygoat.ai",
  "app.goat.si",
  "pair.goat.si",
  "goat2.app",
]);

export const GOAT_CONTROL_HOST_SUFFIXES: readonly string[] = [
  ".app.trygoat.ai",
  ".app.goat.si",
  ".goat2.app",
];

/** Dedicated GOAT host HTTP/WS control ports (dev/nightly/stable), Vite UI dev port, and WS bridge port. */
export const GOAT_CONTROL_PORTS: ReadonlySet<string> = new Set([
  "3873",
  "3874",
  "3875",
  "5733",
  "17831",
]);

export const GOAT_CONTROL_SCHEMES: ReadonlySet<string> = new Set([
  "goat2:",
  "goat2-dev:",
  "goat2-nightly:",
]);

export function normalizeHostToken(rawHost: string): string {
  const lower = rawHost.trim().toLowerCase().replace(/\.+$/u, "");
  if (lower.startsWith("[") && lower.endsWith("]")) {
    return lower.slice(1, -1);
  }
  return lower;
}

export function isWindowsUncPath(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (/^\\\\/u.test(trimmed)) return true;
  if (/^\/\/\?\/unc\//iu.test(trimmed)) return true;
  if (/^file:\/\/\/\/+/iu.test(trimmed)) return true;
  if (/^file:\/\/[^/]+\//iu.test(trimmed)) {
    const match = /^file:\/\/([^/]+)\//iu.exec(trimmed);
    const host = match?.[1]?.toLowerCase() ?? "";
    if (host !== "" && host !== "localhost") {
      return true;
    }
  }
  return false;
}

function isNumericLabel(label: string): boolean {
  if (label.length === 0) return false;
  if (/^0[xX][0-9a-fA-F]+$/u.test(label)) return true;
  return /^\d+$/u.test(label);
}

export function isStrictDottedQuad(host: string): boolean {
  const parts = host.split(".");
  if (parts.length !== 4) return false;
  for (const part of parts) {
    if (part.length === 0 || part.length > 3) return false;
    if (!/^\d+$/u.test(part)) return false;
    if (part.length > 1 && part.startsWith("0")) return false;
    const n = Number(part);
    if (!Number.isInteger(n) || n < 0 || n > 255) return false;
  }
  return true;
}

function extractRawHttpAuthority(
  rawUrl: string,
): { authority: string; error: null } | { authority: null; error: string } | null {
  if (!/^https?:/iu.test(rawUrl)) return null;
  const schemeMatch = /^https?:\/\/(.*)$/ius.exec(rawUrl);
  if (!schemeMatch) {
    return {
      authority: null,
      error: "HTTP(S) URLs must use the standard '://' authority delimiter.",
    };
  }
  const rest = schemeMatch[1] ?? "";
  let end = rest.length;
  for (let i = 0; i < rest.length; i++) {
    const ch = rest[i];
    if (ch === "/" || ch === "?" || ch === "#") {
      end = i;
      break;
    }
  }
  return { authority: rest.slice(0, end), error: null };
}

export function extractRawHttpHost(rawUrl: string): string | null {
  const extracted = extractRawHttpAuthority(rawUrl);
  if (!extracted || extracted.authority === null) return null;
  const authority = extracted.authority;
  if (authority.startsWith("[")) {
    const closeIdx = authority.indexOf("]");
    return closeIdx === -1 ? null : authority.slice(0, closeIdx + 1);
  }
  const colonIdx = authority.indexOf(":");
  return colonIdx !== -1 ? authority.slice(0, colonIdx) : authority;
}

/**
 * Raw authority pre-validation run BEFORE `new URL()` so WHATWG normalization cannot hide
 * obfuscated IPv4 (octal/hex/single-int/short), userinfo `@`, percent-encoded hosts,
 * IPv6 zone IDs (`%`), backslashes, non-standard `http:` delimiters, or empty/fullwidth dot labels.
 */
export function checkRawHttpAuthority(rawUrl: string): string | null {
  const extracted = extractRawHttpAuthority(rawUrl);
  if (!extracted) return null;
  if (extracted.error !== null) return extracted.error;
  const authority = extracted.authority;
  if (authority.length === 0) return "The URL has no host.";
  if (authority.includes("@")) return "Userinfo (@) is not permitted in URLs.";
  if (authority.includes("\\") || /[\s\u0000-\u001f\u007f]/u.test(authority)) {
    return "URL authority contains disallowed whitespace, backslash, or control characters.";
  }

  let host: string;
  let portPart = "";
  if (authority.startsWith("[")) {
    const closeIdx = authority.indexOf("]");
    if (closeIdx === -1) return "Unclosed IPv6 literal in URL.";
    host = authority.slice(0, closeIdx + 1);
    portPart = authority.slice(closeIdx + 1);
  } else {
    const colonIdx = authority.indexOf(":");
    if (colonIdx !== -1) {
      host = authority.slice(0, colonIdx);
      portPart = authority.slice(colonIdx);
    } else {
      host = authority;
    }
  }

  if (portPart.length > 0) {
    if (!/^:\d{1,5}$/u.test(portPart)) {
      return "URL port must be a decimal integer 0..65535.";
    }
    const portNum = Number(portPart.slice(1));
    if (portNum > 65535) return "URL port out of range.";
  }

  if (host.includes("%")) {
    return host.startsWith("[")
      ? "IPv6 zone IDs (%) are not permitted in URLs."
      : "Percent-encoded hostnames are not permitted in URLs.";
  }
  if (host.length === 0) return "The URL has no host.";
  if (host.startsWith("[")) {
    return null;
  }
  if (/[\u3002\uff0e\uff61]/u.test(host)) {
    return "URL hostname contains disallowed ideographic or fullwidth dot separators.";
  }
  if (host.startsWith(".") || host.endsWith(".") || host.includes("..")) {
    return "URL hostname has a leading, trailing, or empty dot label.";
  }
  const labels = host.split(".");
  const lastLabel = labels[labels.length - 1] ?? "";
  if (isNumericLabel(lastLabel) && !isStrictDottedQuad(host)) {
    return "Obfuscated IPv4 hostnames (octal, hex, single integer, or short form) are blocked.";
  }
  return null;
}

export function parseIpv4Octets(host: string): readonly [number, number, number, number] | null {
  if (!isStrictDottedQuad(host)) return null;
  const parts = host.split(".");
  return [Number(parts[0]), Number(parts[1]), Number(parts[2]), Number(parts[3])];
}

export function parseIpv4ToUint32(host: string): number | null {
  const octets = parseIpv4Octets(host);
  if (!octets) return null;
  return (((octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3]) >>> 0);
}

interface AddressRange {
  readonly words: readonly number[];
  readonly bits: number;
}

const wordsOfIpv4 = (ip: number): readonly number[] => [ip >>> 16, ip & 0xffff];

/** network-ranges.json as 16-bit words. An entry that cannot be read stops the extension from loading. */
function rangesOf(entries: readonly string[]): readonly AddressRange[] {
  return entries.map((entry) => {
    const [network = "", prefix] = entry.split("/");
    const ipv4 = parseIpv4ToUint32(network);
    const words = ipv4 === null ? parseIpv6ToHextets(network) : wordsOfIpv4(ipv4);
    if (words === null) throw new Error("Unreadable network range: " + entry);
    return { words, bits: Number(prefix) };
  });
}

function isInRange(address: readonly number[], { words, bits }: AddressRange): boolean {
  return words.every((word, index) => {
    const left = Math.min(16, Math.max(0, bits - index * 16));
    const mask = (0xffff << (16 - left)) & 0xffff;
    return ((address[index] ?? 0) & mask) === (word & mask);
  });
}

function classifierOf({ metadata, loopback, nonPublic }: (typeof networkRanges)["ipv4" | "ipv6"]): (address: readonly number[]) => IpAddressClass {
  const permanent = rangesOf(metadata);
  const internal = rangesOf([...loopback, ...nonPublic]);
  return (address) => {
    if (permanent.some((range) => isInRange(address, range))) return "metadata_or_link_local";
    return internal.some((range) => isInRange(address, range)) ? "private_or_loopback" : "public";
  };
}

const classifyIpv4Words = classifierOf(networkRanges.ipv4);
const classifyIpv6Words = classifierOf(networkRanges.ipv6);

export function classifyIpv4Uint32(ip: number): IpAddressClass {
  return classifyIpv4Words(wordsOfIpv4(ip));
}

function parseIpv6PartHextets(part: string, allowEmbeddedIpv4: boolean): number[] | null {
  if (part.length === 0) return [];
  const pieces = part.split(":");
  const out: number[] = [];
  for (let i = 0; i < pieces.length; i++) {
    const token = pieces[i] ?? "";
    if (token.includes(".")) {
      if (!allowEmbeddedIpv4 || i !== pieces.length - 1) return null;
      const ipv4 = parseIpv4ToUint32(token);
      if (ipv4 === null) return null;
      out.push((ipv4 >>> 16) & 0xffff, ipv4 & 0xffff);
    } else {
      if (token.length === 0 || token.length > 4 || !/^[0-9a-fA-F]+$/u.test(token)) {
        return null;
      }
      out.push(Number.parseInt(token, 16));
    }
  }
  return out;
}

/**
 * Full canonical 8-hextet (128-bit) IPv6 parser accepting bracketed (`[::1]`) or bare (`::1`),
 * compressed (`::`), expanded (`0:0:0:0:0:0:0:1`), and dotted-IPv4-embedded forms.
 */
export function parseIpv6ToHextets(raw: string): readonly number[] | null {
  const cleaned = normalizeHostToken(raw);
  if (!cleaned.includes(":") || cleaned.includes("%")) return null;
  const doubleColonParts = cleaned.split("::");
  if (doubleColonParts.length > 2) return null;

  if (doubleColonParts.length === 1) {
    const hextets = parseIpv6PartHextets(cleaned, true);
    return hextets !== null && hextets.length === 8 ? hextets : null;
  }

  const left = parseIpv6PartHextets(doubleColonParts[0] ?? "", false);
  const right = parseIpv6PartHextets(doubleColonParts[1] ?? "", true);
  if (left === null || right === null) return null;
  const missing = 8 - (left.length + right.length);
  if (missing < 1) return null;
  const out = [...left];
  for (let i = 0; i < missing; i++) {
    out.push(0);
  }
  out.push(...right);
  return out.length === 8 ? out : null;
}

function classifyEmbeddedIpv4Strict(ipv4Uint32: number): IpAddressClass {
  const inner = classifyIpv4Uint32(ipv4Uint32);
  return inner === "metadata_or_link_local" ? "metadata_or_link_local" : "private_or_loopback";
}

function classifyIpv6Hextets(h: readonly number[]): IpAddressClass {
  const startsWith = (...prefix: readonly number[]): boolean => prefix.every((word, index) => h[index] === word);
  const ipv4At = (index: number, flip = 0): number => ((((h[index] ?? 0) ^ flip) << 16) | ((h[index + 1] ?? 0) ^ flip)) >>> 0;

  // Mapped, translated, IPv4-compatible (:: and ::1 included) and NAT64 addresses are refused whatever they carry.
  if (
    startsWith(0, 0, 0, 0, 0, 0xffff) ||
    startsWith(0, 0, 0, 0, 0xffff, 0) ||
    startsWith(0, 0, 0, 0, 0, 0) ||
    startsWith(0x64, 0xff9b, 0, 0, 0, 0)
  ) {
    return classifyEmbeddedIpv4Strict(ipv4At(6));
  }
  // Local-use NAT64, 6to4 and Teredo: the address inside may be a metadata one, which nothing can allow.
  const carried: number[] = [];
  if (startsWith(0x64, 0xff9b, 1)) {
    carried.push((((h[3] ?? 0) << 16) | (((h[4] ?? 0) & 0xff) << 8) | ((h[5] ?? 0) >>> 8)) >>> 0, ipv4At(6));
  } else if (startsWith(0x2002)) carried.push(ipv4At(1));
  else if (startsWith(0x2001, 0)) carried.push(ipv4At(6, 0xffff));
  const classes = [classifyIpv6Words(h), ...carried.map(classifyIpv4Uint32)];
  if (classes.includes("metadata_or_link_local")) return "metadata_or_link_local";
  return classes.includes("private_or_loopback") ? "private_or_loopback" : "public";
}

export function canonicalizeIpLiteral(raw: string): string | null {
  const token = normalizeHostToken(raw);
  const v4 = parseIpv4Octets(token);
  if (v4) {
    return `${v4[0]}.${v4[1]}.${v4[2]}.${v4[3]}`;
  }
  const v6 = parseIpv6ToHextets(token);
  if (v6) {
    return v6.map((n) => n.toString(16)).join(":");
  }
  return null;
}

export function classifyIpAddress(rawIp: string): IpAddressClass | null {
  const token = normalizeHostToken(rawIp);
  if (token.length === 0) return null;
  const v4 = parseIpv4ToUint32(token);
  if (v4 !== null) {
    return classifyIpv4Uint32(v4);
  }
  const v6 = parseIpv6ToHextets(token);
  if (v6 !== null) {
    return classifyIpv6Hextets(v6);
  }
  return null;
}

export function isMetadataHostname(rawHostname: string): boolean {
  const host = normalizeHostToken(rawHostname);
  if (host.length === 0) return false;
  if (METADATA_HOSTS.has(host)) return true;
  return METADATA_HOST_SUFFIXES.some((suffix) => host.endsWith(suffix));
}

export function classifyHostname(rawHostname: string): IpAddressClass {
  const host = normalizeHostToken(rawHostname);
  if (host.length === 0) return "private_or_loopback";
  if (isMetadataHostname(host)) {
    return "metadata_or_link_local";
  }
  const ipClass = classifyIpAddress(host);
  if (ipClass !== null) {
    return ipClass;
  }
  // Unparseable IPv6-like token fails closed
  if (host.includes(":")) {
    return "private_or_loopback";
  }
  if (PRIVATE_EXACT_HOSTNAMES.has(host)) {
    return "private_or_loopback";
  }
  for (const suffix of PRIVATE_DNS_SUFFIXES) {
    if (host.endsWith(suffix)) {
      return "private_or_loopback";
    }
  }
  // Single-label hostnames (e.g. intranet, router, redis, kubernetes) fail closed as internal
  if (!host.includes(".")) {
    return "private_or_loopback";
  }
  return "public";
}

const USER_REACHABLE_IPV4_RANGES: readonly AddressRange[] = rangesOf([
  "127.0.0.0/8",
  "10.0.0.0/8",
  "172.16.0.0/12",
  "192.168.0.0/16",
  "100.64.0.0/10",
]);

function isIpv6LoopbackHextets(h: readonly number[]): boolean {
  return (
    h[0] === 0 &&
    h[1] === 0 &&
    h[2] === 0 &&
    h[3] === 0 &&
    h[4] === 0 &&
    h[5] === 0 &&
    h[6] === 0 &&
    h[7] === 1
  );
}

/** True for user-reachable local/VPN/RFC1918/CGNAT/ULA/internal hosts; excludes metadata, 0.0.0.0, multicast, mapped IPv6, and public FQDNs. */
export function isUserReachableLocalOrVpnHost(rawHostname: string): boolean {
  const host = normalizeHostToken(rawHostname);
  if (host.length === 0 || isMetadataHostname(host)) return false;

  const v4 = parseIpv4ToUint32(host);
  if (v4 !== null) {
    if (classifyIpv4Uint32(v4) === "metadata_or_link_local") return false;
    return USER_REACHABLE_IPV4_RANGES.some((range) => isInRange(wordsOfIpv4(v4), range));
  }

  const v6 = parseIpv6ToHextets(host);
  if (v6 !== null) {
    if (classifyIpv6Hextets(v6) === "metadata_or_link_local") return false;
    if (isIpv6LoopbackHextets(v6)) return true;
    // IPv6 ULA fc00::/7 (fd00:ec2::254/128 already excluded as metadata_or_link_local above).
    return ((v6[0] ?? 0) & 0xfe00) === 0xfc00;
  }

  if (host.includes(":")) return false;
  if (PRIVATE_EXACT_HOSTNAMES.has(host)) return true;
  for (const suffix of PRIVATE_DNS_SUFFIXES) {
    if (host.endsWith(suffix)) return true;
  }
  return !host.includes(".");
}

/** True for non-routable special IPs (metadata, link-local, 0.0.0.0/8, ::, multicast, reserved, mapped/NAT64/6to4/Teredo IPv6) that may never be allowlisted. */
export function isNonReachableSpecialIp(rawHost: string): boolean {
  const host = normalizeHostToken(rawHost);
  if (host.length === 0) return true;
  if (isMetadataHostname(host)) return true;
  const ipClass = classifyIpAddress(host);
  if (ipClass === null) return false;
  if (ipClass === "metadata_or_link_local") return true;
  if (ipClass === "private_or_loopback") return !isUserReachableLocalOrVpnHost(host);
  return false;
}

/**
 * Layer 1 built-in GOAT control UI self-origin check (hostname + effective port).
 * Matches official GOAT control hosts on any port, and dedicated GOAT host/UI/bridge
 * ports on any host name (defeating DNS rebinding or `/etc/hosts` aliases).
 */
export function isBuiltInGoatControlHostPort(
  rawHostname: string,
  effectivePort: string = "",
): boolean {
  const host = normalizeHostToken(rawHostname);
  if (host.length === 0) return false;
  if (GOAT_CONTROL_EXACT_HOSTS.has(host)) return true;
  for (const suffix of GOAT_CONTROL_HOST_SUFFIXES) {
    if (host.endsWith(suffix)) return true;
  }
  if (effectivePort.length > 0 && GOAT_CONTROL_PORTS.has(effectivePort)) {
    return true;
  }
  return false;
}
