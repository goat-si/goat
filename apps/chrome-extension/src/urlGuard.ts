// Dual-side fail-closed URL, scheme, origin, SSRF, private-IP, DNS-rebinding quarantine,
// extension-store, UNC, blocked-host, and incognito guard matching GOAT 2 host policy.

const RESTRICTED_SCHEMES = new Set([
  "chrome:",
  "chrome-extension:",
  "chrome-search:",
  "chrome-untrusted:",
  "devtools:",
  "edge:",
  "brave:",
  "opera:",
  "vivaldi:",
  "moz-extension:",
  "safari-extension:",
  "safari-web-extension:",
  "javascript:",
  "data:",
  "blob:",
  "view-source:",
  "filesystem:",
]);

const METADATA_HOSTS = new Set([
  "169.254.169.254",
  "100.100.100.200",
  "metadata.google.internal",
  "metadata.goog",
  "metadata.azure.internal",
  "instance-data",
  "instance-data.ec2.internal",
]);

const EXTENSION_STORE_RULES: ReadonlyArray<readonly [string, string]> = [
  ["chromewebstore.google.com", ""],
  ["chrome.google.com", "/webstore"],
  ["microsoftedge.microsoft.com", "/addons"],
  ["addons.mozilla.org", ""],
  ["addons.opera.com", ""],
];

export const MAX_QUARANTINED_HOSTS = 1_024;

export type IpAddressClass = "public" | "private_or_loopback" | "metadata_or_link_local";

export type UrlGuardDecision =
  | {
      readonly allowed: true;
      readonly normalizedOrigin: string;
    }
  | {
      readonly allowed: false;
      readonly code: "restricted_url" | "blocked_host";
      readonly message: string;
      readonly nothingSent: true;
    };

export interface UrlCheckOptions {
  readonly incognito?: boolean;
  readonly allowFileScheme?: boolean;
  readonly allowAboutBlank?: boolean;
  readonly allowAboutSrcdoc?: boolean;
}

interface ParsedHostRule {
  readonly raw: string;
  readonly host: string;
  readonly port: string | null;
  readonly isIpLiteral: boolean;
  readonly wildcard: boolean;
}

function reject(
  code: "restricted_url" | "blocked_host",
  message: string,
): UrlGuardDecision {
  return { allowed: false, code, message, nothingSent: true };
}

export function normalizeHostToken(rawHost: string): string {
  const lower = rawHost.trim().toLowerCase().replace(/\.+$/u, "");
  if (lower.startsWith("[") && lower.endsWith("]")) {
    return lower.slice(1, -1);
  }
  return lower;
}

function isWindowsUncPath(rawUrl: string): boolean {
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

function isStrictDottedQuad(host: string): boolean {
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

function extractRawHttpAuthority(rawUrl: string): { authority: string; error: null } | { authority: null; error: string } | null {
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

function extractRawHttpHost(rawUrl: string): string | null {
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
function checkRawHttpAuthority(rawUrl: string): string | null {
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
      // Embedded IPv4 tail is only valid as the final piece of the entire address (never before ::).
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

  // Embedded IPv4 extraction for IPv4-mapped (::ffff:a.b.c.d), IPv4-compatible (::a.b.c.d),
  // IPv4-translated (::ffff:0:a.b.c.d), NAT64 well-known (64:ff9b::/96) & local (64:ff9b:1::/48),
  // 6to4 (2002::/16, embedded in hextets 1..2), and Teredo (2001:0000::/32, inverted hextets 6..7).
  const isAllZeroPrefix5 = h0 === 0 && h1 === 0 && h2 === 0 && h3 === 0 && h4 === 0;
  if (isAllZeroPrefix5 && h5 === 0xffff) {
    return classifyIpv4Uint32(((h6 << 16) | h7) >>> 0);
  }
  if (h0 === 0 && h1 === 0 && h2 === 0 && h3 === 0 && h4 === 0xffff && h5 === 0) {
    return classifyIpv4Uint32(((h6 << 16) | h7) >>> 0);
  }
  if (isAllZeroPrefix5 && h5 === 0) {
    // Unspecified :: (0) and loopback ::1 (1)
    if (h6 === 0 && (h7 === 0 || h7 === 1)) {
      return "private_or_loopback";
    }
    // Deprecated IPv4-compatible ::a.b.c.d
    return classifyIpv4Uint32(((h6 << 16) | h7) >>> 0);
  }
  if (h0 === 0x0064 && h1 === 0xff9b && h2 === 0 && h3 === 0 && h4 === 0 && h5 === 0) {
    return classifyIpv4Uint32(((h6 << 16) | h7) >>> 0);
  }
  if (h0 === 0x0064 && h1 === 0xff9b && h2 === 0x0001) {
    // Check both RFC 6052 /48 offsets (h3, low byte of h4, high byte of h5) and /96 tail (h6..h7).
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
  if (h0 === 0x2002) {
    const embedded = classifyIpv4Uint32(((h1 << 16) | h2) >>> 0);
    if (embedded !== "public") return embedded;
  }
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
  if (host === "localhost" || host.endsWith(".localhost")) {
    return "private_or_loopback";
  }
  const ipClass = classifyIpAddress(host);
  if (ipClass !== null) {
    return ipClass;
  }
  return "public";
}

function decodePathnameFailClosed(rawPathname: string): string | null {
  try {
    return decodeURIComponent(rawPathname).toLowerCase();
  } catch {
    return null;
  }
}

function isExtensionStoreUrl(url: URL): boolean {
  const host = normalizeHostToken(url.hostname);
  const decodedPath = decodePathnameFailClosed(url.pathname);
  if (decodedPath === null) {
    // Malformed percent-encoding in pathname fails closed on extension store hosts.
    for (const [storeHost] of EXTENSION_STORE_RULES) {
      if (host === storeHost || host.endsWith(`.${storeHost}`)) {
        return true;
      }
    }
    return false;
  }
  for (const [storeHost, prefix] of EXTENSION_STORE_RULES) {
    if (host === storeHost || host.endsWith(`.${storeHost}`)) {
      if (prefix === "") return true;
      if (decodedPath === prefix || decodedPath.startsWith(`${prefix}/`)) {
        return true;
      }
    }
  }
  return false;
}

function defaultPortForScheme(scheme: string): string {
  if (scheme === "http:") return "80";
  if (scheme === "https:") return "443";
  return "";
}

function parseHostRule(rawRule: string): ParsedHostRule | null {
  const trimmed = rawRule.trim().toLowerCase();
  if (trimmed.length === 0 || trimmed === "*" || trimmed === "*.") return null;
  if (/[\s/?#\\@]/u.test(trimmed)) return null;

  let wildcard = false;
  let candidate = trimmed;
  if (candidate.startsWith("*.")) {
    wildcard = true;
    candidate = candidate.slice(2);
  } else if (candidate.startsWith(".")) {
    wildcard = true;
    candidate = candidate.slice(1);
  }

  let hostPart: string;
  let portPart: string | null = null;
  if (candidate.startsWith("[")) {
    const closeIdx = candidate.indexOf("]");
    if (closeIdx === -1) return null;
    hostPart = candidate.slice(1, closeIdx);
    const rest = candidate.slice(closeIdx + 1);
    if (rest.length > 0) {
      if (!/^:\d{1,5}$/u.test(rest)) return null;
      const p = Number(rest.slice(1));
      if (p > 65535) return null;
      portPart = String(p);
    }
  } else {
    const firstColon = candidate.indexOf(":");
    const lastColon = candidate.lastIndexOf(":");
    if (firstColon !== -1 && firstColon === lastColon) {
      hostPart = candidate.slice(0, firstColon);
      const portRaw = candidate.slice(firstColon + 1);
      if (!/^\d{1,5}$/u.test(portRaw)) return null;
      const p = Number(portRaw);
      if (p > 65535) return null;
      portPart = String(p);
    } else {
      hostPart = candidate;
    }
  }

  const cleanedHost = hostPart.replace(/\.+$/u, "");
  if (cleanedHost.length === 0) return null;

  const canonicalIp = canonicalizeIpLiteral(cleanedHost);
  if (canonicalIp !== null) {
    return {
      raw: trimmed,
      host: canonicalIp,
      port: portPart,
      isIpLiteral: true,
      wildcard: false,
    };
  }

  // Canonicalize domain names (IDNA/punycode) via WHATWG URL parser, matching blocked_browser_hosts.rs.
  try {
    const parsed = new URL(`http://${cleanedHost}/`);
    const canonicalDomain = normalizeHostToken(parsed.hostname);
    if (canonicalDomain.length === 0) return null;
    const postIp = canonicalizeIpLiteral(canonicalDomain);
    return {
      raw: trimmed,
      host: postIp ?? canonicalDomain,
      port: portPart,
      isIpLiteral: postIp !== null,
      wildcard,
    };
  } catch {
    return null;
  }
}

function matchesParsedRule(
  canonicalHost: string,
  isTargetIp: boolean,
  effectivePort: string,
  rule: ParsedHostRule,
  matchSubdomainsWhenExact: boolean,
): boolean {
  if (rule.port !== null && effectivePort !== rule.port) {
    return false;
  }
  if (rule.isIpLiteral || isTargetIp) {
    return rule.isIpLiteral && isTargetIp && canonicalHost === rule.host;
  }
  if (canonicalHost === rule.host) {
    return true;
  }
  return (rule.wildcard || matchSubdomainsWhenExact) && canonicalHost.endsWith(`.${rule.host}`);
}

export class UrlGuard {
  private blockedHosts: string[] = [];
  private parsedBlockedRules: ParsedHostRule[] = [];
  private allowlistedPrivateHosts: string[] = [];
  private parsedAllowlistRules: ParsedHostRule[] = [];
  private readonly quarantinedHosts = new Map<string, string>();

  setBlockedHosts(hosts: readonly string[]): void {
    const uniqueRaw = new Set<string>();
    const parsed: ParsedHostRule[] = [];
    for (const host of hosts) {
      const cleaned = host.trim().toLowerCase();
      if (cleaned.length === 0 || uniqueRaw.has(cleaned)) continue;
      uniqueRaw.add(cleaned);
      const rule = parseHostRule(cleaned);
      if (rule) {
        parsed.push(rule);
      }
    }
    this.blockedHosts = [...uniqueRaw];
    this.parsedBlockedRules = parsed;
  }

  getBlockedHosts(): readonly string[] {
    return this.blockedHosts;
  }

  setAllowlistedPrivateHosts(hosts: readonly string[]): void {
    const uniqueRaw = new Set<string>();
    const parsed: ParsedHostRule[] = [];
    for (const host of hosts) {
      const cleaned = host.trim().toLowerCase();
      if (cleaned.length === 0 || uniqueRaw.has(cleaned)) continue;
      const rule = parseHostRule(cleaned);
      if (!rule) continue;
      // Cloud metadata and link-local hosts can NEVER be allowlisted.
      if (classifyHostname(rule.host) === "metadata_or_link_local") {
        continue;
      }
      uniqueRaw.add(cleaned);
      parsed.push(rule);
    }
    this.allowlistedPrivateHosts = [...uniqueRaw];
    this.parsedAllowlistRules = parsed;
  }

  getAllowlistedPrivateHosts(): readonly string[] {
    return this.allowlistedPrivateHosts;
  }

  /**
   * Quarantine a hostname observed resolving to an internal/private/metadata IP (DNS rebinding).
   * Bounded to MAX_QUARANTINED_HOSTS (FIFO eviction).
   */
  quarantineReboundHost(hostname: string, resolvedIp: string): void {
    const normalized = normalizeHostToken(hostname);
    if (normalized.length === 0) return;
    if (this.quarantinedHosts.has(normalized)) {
      this.quarantinedHosts.delete(normalized);
    } else if (this.quarantinedHosts.size >= MAX_QUARANTINED_HOSTS) {
      const oldest = this.quarantinedHosts.keys().next().value;
      if (oldest !== undefined) {
        this.quarantinedHosts.delete(oldest);
      }
    }
    this.quarantinedHosts.set(normalized, resolvedIp);
  }

  isHostQuarantined(hostname: string): boolean {
    const normalized = normalizeHostToken(hostname);
    return normalized.length > 0 && this.quarantinedHosts.has(normalized);
  }

  getQuarantinedHosts(): Readonly<Record<string, string>> {
    const out: Record<string, string> = {};
    for (const [host, ip] of this.quarantinedHosts) {
      out[host] = ip;
    }
    return out;
  }

  rehydrateQuarantinedHosts(entries: Readonly<Record<string, string>>): void {
    for (const [host, ip] of Object.entries(entries)) {
      if (typeof host === "string" && typeof ip === "string") {
        this.quarantineReboundHost(host, ip);
      }
    }
  }

  isRequestHostAllowlistedForPrivate(hostname: string, effectivePort: string = ""): boolean {
    const normalized = normalizeHostToken(hostname);
    if (normalized.length === 0) return false;
    if (classifyHostname(normalized) === "metadata_or_link_local") {
      return false;
    }
    const canonicalIp = canonicalizeIpLiteral(normalized);
    const targetHost = canonicalIp ?? normalized;
    const isTargetIp = canonicalIp !== null;

    // Quarantined hosts are never allowlisted after a DNS-rebinding/metadata violation.
    if (this.quarantinedHosts.has(normalized) || this.quarantinedHosts.has(targetHost)) {
      return false;
    }

    // Explicit blockedHosts ALWAYS override allowlistedPrivateHosts.
    for (const blocked of this.parsedBlockedRules) {
      if (matchesParsedRule(targetHost, isTargetIp, effectivePort, blocked, true)) {
        return false;
      }
    }
    for (const allowed of this.parsedAllowlistRules) {
      if (matchesParsedRule(targetHost, isTargetIp, effectivePort, allowed, false)) {
        return true;
      }
    }
    return false;
  }

  checkUrl(rawUrl: string | undefined, options: UrlCheckOptions = {}): UrlGuardDecision {
    if (options.incognito === true) {
      return reject("restricted_url", "Incognito tabs are permanently blocked by GOAT Browser Bridge.");
    }
    if (!rawUrl || rawUrl.trim().length === 0) {
      return reject("restricted_url", "Empty or missing URL is not permitted.");
    }
    // Reject ASCII control characters (\t, \r, \n, NUL, DEL) before WHATWG URL parsing strips them.
    if (/[\u0000-\u001f\u007f]/u.test(rawUrl)) {
      return reject("blocked_host", "URL contains disallowed control characters.");
    }
    const trimmed = rawUrl.trim();
    if (isWindowsUncPath(trimmed)) {
      return reject("restricted_url", "Windows UNC network paths are blocked.");
    }

    const rawAuthorityProblem = checkRawHttpAuthority(trimmed);
    if (rawAuthorityProblem !== null) {
      return reject("blocked_host", rawAuthorityProblem);
    }

    let parsed: URL;
    try {
      parsed = new URL(trimmed);
    } catch {
      return reject("restricted_url", "Malformed URL rejected.");
    }

    const scheme = parsed.protocol.toLowerCase();
    if (RESTRICTED_SCHEMES.has(scheme)) {
      return reject("restricted_url", `Scheme "${scheme}" is not allowed.`);
    }

    if (scheme === "about:") {
      const lowerHref = parsed.href.toLowerCase();
      if (options.allowAboutBlank === true && lowerHref === "about:blank") {
        return { allowed: true, normalizedOrigin: "about:blank" };
      }
      if (options.allowAboutSrcdoc === true && lowerHref === "about:srcdoc") {
        return { allowed: true, normalizedOrigin: "about:srcdoc" };
      }
      return reject("restricted_url", `URL "${parsed.href}" is not allowed.`);
    }

    if (scheme === "file:") {
      const fileHost = normalizeHostToken(parsed.hostname);
      if (fileHost !== "" && fileHost !== "localhost") {
        return reject("restricted_url", "Remote or UNC file:// host URLs are blocked.");
      }
      if (options.allowFileScheme === true) {
        return { allowed: true, normalizedOrigin: "file://" };
      }
      return reject(
        "restricted_url",
        "file:// URLs require 'Allow access to file URLs' and explicit host policy permission.",
      );
    }

    if (scheme !== "http:" && scheme !== "https:") {
      return reject("restricted_url", `Unsupported URL scheme "${scheme}".`);
    }

    if (parsed.username !== "" || parsed.password !== "") {
      return reject("blocked_host", "Userinfo (@) is not permitted in URLs.");
    }
    if (parsed.hostname.endsWith(".") || parsed.hostname.includes("..")) {
      return reject("blocked_host", "URL hostname has a trailing or empty dot label.");
    }

    if (isExtensionStoreUrl(parsed)) {
      return reject("restricted_url", "Browser extension store pages are restricted.");
    }

    const rawHostname = normalizeHostToken(parsed.hostname);
    const canonicalIp = canonicalizeIpLiteral(rawHostname);
    const targetHost = canonicalIp ?? rawHostname;
    const isTargetIp = canonicalIp !== null;
    const effectivePort = parsed.port !== "" ? parsed.port : defaultPortForScheme(scheme);

    // Block IDNA/fullwidth/non-canonical IPv4/IPv6 obfuscation that normalized into an IP post-parse.
    if (isTargetIp) {
      const rawAuthHost = extractRawHttpHost(trimmed);
      if (rawAuthHost === null) {
        return reject("blocked_host", "Malformed HTTP(S) IP authority rejected.");
      }
      if (parseIpv4Octets(rawHostname) !== null) {
        if (!isStrictDottedQuad(rawAuthHost)) {
          return reject(
            "blocked_host",
            "Obfuscated or non-ASCII IPv4 hostnames are blocked.",
          );
        }
      } else if (!rawAuthHost.startsWith("[") || !rawAuthHost.endsWith("]")) {
        return reject("blocked_host", "IPv6 hostnames must be bracketed literals.");
      }
    }

    // 1. Permanently blocked cloud metadata & link-local hosts (NEVER allowlistable)
    const hostClass = classifyHostname(rawHostname);
    if (hostClass === "metadata_or_link_local") {
      return reject("blocked_host", `Blocked SSRF/metadata host "${rawHostname}".`);
    }

    // 2. DNS-rebinding quarantine check
    if (this.quarantinedHosts.has(rawHostname) || this.quarantinedHosts.has(targetHost)) {
      return reject(
        "blocked_host",
        `Host "${rawHostname}" is quarantined after resolving to an internal/private IP (DNS rebinding defense).`,
      );
    }

    // 3. Explicit user/host blocked_browser_hosts policy (ALWAYS wins over allowlist)
    for (const rule of this.parsedBlockedRules) {
      if (matchesParsedRule(targetHost, isTargetIp, effectivePort, rule, true)) {
        return reject("blocked_host", `Host "${rawHostname}" is blocked by policy.`);
      }
    }

    // 4. Fail-closed loopback / RFC1918 / CGNAT / ULA / unspecified / reserved IP defense
    // unless explicitly user-allowlisted for this hostname/port.
    if (hostClass === "private_or_loopback") {
      if (!this.isRequestHostAllowlistedForPrivate(rawHostname, effectivePort)) {
        return reject(
          "blocked_host",
          `Private/loopback host "${rawHostname}" is blocked by default unless explicitly allowlisted.`,
        );
      }
    }

    return { allowed: true, normalizedOrigin: parsed.origin };
  }

  checkTab(
    tab: { readonly url?: string; readonly pendingUrl?: string; readonly incognito: boolean },
    options: Omit<UrlCheckOptions, "incognito"> = {},
  ): UrlGuardDecision {
    const hasUrl = typeof tab.url === "string" && tab.url.trim().length > 0;
    const hasPending = typeof tab.pendingUrl === "string" && tab.pendingUrl.trim().length > 0;
    if (!hasUrl && !hasPending) {
      return this.checkUrl(undefined, { ...options, incognito: tab.incognito });
    }
    if (hasPending) {
      const pendingDecision = this.checkUrl(tab.pendingUrl, {
        ...options,
        incognito: tab.incognito,
      });
      if (!pendingDecision.allowed) {
        return pendingDecision;
      }
      if (!hasUrl) {
        return pendingDecision;
      }
    }
    return this.checkUrl(tab.url, { ...options, incognito: tab.incognito });
  }
}
