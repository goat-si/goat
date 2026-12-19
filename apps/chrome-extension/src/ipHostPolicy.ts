// Pure IPv4/IPv6/SSRF/authority/hostname classification for UrlGuard and NetworkNavigationGuard.
// Fail-closed defense for RFC1918, loopback, link-local, metadata, IPv6-mapped IPv4 (::ffff:),
// NAT64 (64:ff9b::/96), ULA (fc00::/7), .local, .ts.net, single-label hostnames, and obfuscated forms.

export type IpAddressClass = "public" | "private_or_loopback" | "metadata_or_link_local";

const METADATA_HOSTS = new Set([
  "169.254.169.254",
  "100.100.100.200",
  "metadata.google.internal",
  "metadata.goog",
  "metadata.azure.internal",
  "instance-data",
  "instance-data.ec2.internal",
]);

const PRIVATE_DNS_SUFFIXES: readonly string[] = [
  ".localhost",
  ".local",
  ".ts.net",
  ".home.arpa",
  ".internal",
];

const PRIVATE_EXACT_HOSTNAMES = new Set(["localhost", "local", "ts.net"]);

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

export function classifyIpv4Uint32(ip: number): IpAddressClass {
  const a = (ip >>> 24) & 0xff;
  const b = (ip >>> 16) & 0xff;
  const c = (ip >>> 8) & 0xff;
  const d = ip & 0xff;

  // Permanently blocked cloud metadata & link-local (NEVER allowlistable):
  // - 169.254.0.0/16 (AWS/GCP/Azure IMDS + link-local)
  // - 100.100.100.200 (Alibaba Cloud IMDS)
  if ((a === 169 && b === 254) || (a === 100 && b === 100 && c === 100 && d === 200)) {
    return "metadata_or_link_local";
  }

  // Loopback 127.0.0.0/8, unspecified 0.0.0.0/8, RFC 1918 (10/8, 172.16/12, 192.168/16),
  // CGNAT 100.64.0.0/10, multicast 224.0.0.0/4, reserved/broadcast 240.0.0.0/4.
  if (
    a === 127 ||
    a === 0 ||
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 100 && b >= 64 && b <= 127) ||
    a >= 224
  ) {
    return "private_or_loopback";
  }

  return "public";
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
  const h0 = h[0] ?? 0;
  const h1 = h[1] ?? 0;
  const h2 = h[2] ?? 0;
  const h3 = h[3] ?? 0;
  const h4 = h[4] ?? 0;
  const h5 = h[5] ?? 0;
  const h6 = h[6] ?? 0;
  const h7 = h[7] ?? 0;

  // Link-local fe80::/10 (permanently blocked)
  if ((h0 & 0xffc0) === 0xfe80) {
    return "metadata_or_link_local";
  }
  // AWS IPv6 IMDS fd00:ec2::254 (permanently blocked)
  if (
    h0 === 0xfd00 &&
    h1 === 0x0ec2 &&
    h2 === 0 &&
    h3 === 0 &&
    h4 === 0 &&
    h5 === 0 &&
    h6 === 0 &&
    h7 === 0x0254
  ) {
    return "metadata_or_link_local";
  }

  const isAllZeroPrefix5 = h0 === 0 && h1 === 0 && h2 === 0 && h3 === 0 && h4 === 0;
  // IPv4-mapped ::ffff:0:0/96 — fail-closed regardless of embedded IPv4
  if (isAllZeroPrefix5 && h5 === 0xffff) {
    return classifyEmbeddedIpv4Strict(((h6 << 16) | h7) >>> 0);
  }
  // IPv4-translated ::ffff:0:a.b.c.d — fail-closed
  if (h0 === 0 && h1 === 0 && h2 === 0 && h3 === 0 && h4 === 0xffff && h5 === 0) {
    return classifyEmbeddedIpv4Strict(((h6 << 16) | h7) >>> 0);
  }
  // Unspecified ::, loopback ::1, and deprecated IPv4-compatible ::a.b.c.d
  if (isAllZeroPrefix5 && h5 === 0) {
    if (h6 === 0 && (h7 === 0 || h7 === 1)) {
      return "private_or_loopback";
    }
    return classifyEmbeddedIpv4Strict(((h6 << 16) | h7) >>> 0);
  }
  // NAT64 well-known prefix 64:ff9b::/96 — fail-closed regardless of embedded IPv4
  if (h0 === 0x0064 && h1 === 0xff9b && h2 === 0 && h3 === 0 && h4 === 0 && h5 === 0) {
    return classifyEmbeddedIpv4Strict(((h6 << 16) | h7) >>> 0);
  }
  // NAT64 local-use prefix 64:ff9b:1::/48
  if (h0 === 0x0064 && h1 === 0xff9b && h2 === 0x0001) {
    const rfc6052V4 = (((h3 & 0xffff) << 16) | ((h4 & 0x00ff) << 8) | ((h5 >>> 8) & 0xff)) >>> 0;
    const tailV4 = ((h6 << 16) | h7) >>> 0;
    if (
      classifyIpv4Uint32(rfc6052V4) === "metadata_or_link_local" ||
      classifyIpv4Uint32(tailV4) === "metadata_or_link_local"
    ) {
      return "metadata_or_link_local";
    }
    return "private_or_loopback";
  }
  // 6to4 2002::/16
  if (h0 === 0x2002) {
    const embedded = classifyIpv4Uint32(((h1 << 16) | h2) >>> 0);
    if (embedded !== "public") return embedded;
  }
  // Teredo 2001:0000::/32
  if (h0 === 0x2001 && h1 === 0x0000) {
    const embedded = classifyIpv4Uint32((((h6 ^ 0xffff) << 16) | (h7 ^ 0xffff)) >>> 0);
    if (embedded !== "public") return embedded;
  }

  // Unique Local Addresses fc00::/7, deprecated site-local fec0::/10, and Multicast ff00::/8
  if (
    (h0 & 0xfe00) === 0xfc00 ||
    (h0 & 0xffc0) === 0xfec0 ||
    (h0 & 0xff00) === 0xff00
  ) {
    return "private_or_loopback";
  }

  return "public";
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

export function classifyHostname(rawHostname: string): IpAddressClass {
  const host = normalizeHostToken(rawHostname);
  if (host.length === 0) return "private_or_loopback";
  if (METADATA_HOSTS.has(host)) {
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
