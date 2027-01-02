// Dual-side fail-closed URL, scheme, self-origin, SSRF/metadata, DNS-rebinding, UNC, and incognito guard.
// User-connected browsers permit local/VPN sites while enforcing 3-layer self-origin protection.

import {
  canonicalizeIpLiteral,
  checkRawHttpAuthority,
  classifyHostname,
  classifyIpAddress,
  classifyIpv4Uint32,
  extractRawHttpHost,
  isBuiltInGoatControlHostPort,
  isMetadataHostname,
  isNonReachableSpecialIp,
  isStrictDottedQuad,
  isUserReachableLocalOrVpnHost,
  isWindowsUncPath,
  normalizeHostToken,
  parseIpv4Octets,
  parseIpv4ToUint32,
  parseIpv6ToHextets,
  type IpAddressClass,
} from "./ipHostPolicy.ts";
import { SelfOriginRegistry } from "./selfOriginRegistry.ts";

export {
  canonicalizeIpLiteral,
  classifyHostname,
  classifyIpAddress,
  classifyIpv4Uint32,
  isBuiltInGoatControlHostPort,
  isMetadataHostname,
  isUserReachableLocalOrVpnHost,
  normalizeHostToken,
  parseIpv4Octets,
  parseIpv4ToUint32,
  parseIpv6ToHextets,
  type IpAddressClass,
};

const RESTRICTED_SCHEMES = new Set([
  "chrome:",
  "chrome-extension:",
  "chrome-search:",
  "chrome-untrusted:",
  "chrome-error:",
  "chrome-devtools:",
  "chrome-native:",
  "chrome-distiller:",
  "devtools:",
  "edge:",
  "brave:",
  "opera:",
  "vivaldi:",
  "moz-extension:",
  "safari-extension:",
  "safari-web-extension:",
  "ms-browser-extension:",
  "javascript:",
  "data:",
  "blob:",
  "view-source:",
  "filesystem:",
  "goat2:",
  "goat2-dev:",
  "goat2-nightly:",
]);

const EXTENSION_STORE_RULES: ReadonlyArray<readonly [string, string]> = [
  ["chromewebstore.google.com", ""],
  ["chrome.google.com", "/webstore"],
  ["microsoftedge.microsoft.com", "/addons"],
  ["addons.mozilla.org", ""],
  ["addons.opera.com", ""],
];

export const MAX_QUARANTINED_HOSTS = 1_024;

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

function privateHostGuidance(host: string): string {
  const loopback = host === "localhost" || host.endsWith(".localhost") || host === "::1" || parseIpv4Octets(host)?.[0] === 127;
  const kind = loopback ? "loopback" : "private";
  const next = loopback ? 'For local development use engine: "builtin".' : "The owner can explicitly allowlist a trusted private host.";
  return `The signed-in browser extension blocks ${kind} hosts such as "${host}" by default to protect local services. ${next}`;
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

function portOfEntry(entry: string): string | null {
  const port = /^:([1-9]\d{0,4})$/u.exec(entry)?.[1];
  return port !== undefined && Number(port) <= 65535 ? port : null;
}

function parseHostRule(rawRule: string): ParsedHostRule | null {
  const trimmed = rawRule.trim().toLowerCase();
  if (trimmed.length === 0 || trimmed === "*" || trimmed === "*.") return null;
  if (/[\s/?#\\@]/u.test(trimmed)) return null;
  // One of GOAT's own ports, on every host name.
  const port = portOfEntry(trimmed);
  if (port !== null) return { raw: trimmed, host: "", port, isIpLiteral: false, wildcard: false };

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
  if (rule.host === "") return true;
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
  private readonly selfOrigins = new SelfOriginRegistry();
  private readonly quarantinedHosts = new Map<string, string>();

  setSelfOrigins(originsOrHosts: readonly string[]): void { this.selfOrigins.setOrigins(originsOrHosts); }
  addSelfOrigin(originOrHost: string): boolean { return this.selfOrigins.addOrigin(originOrHost); }
  getSelfOrigins(): readonly string[] { return this.selfOrigins.getOrigins(); }
  isSelfOriginHost(hostname: string, effectivePort: string = ""): boolean { return this.selfOrigins.isSelfOriginHost(hostname, effectivePort); }
  isSelfOriginUrl(rawUrl: string | undefined): boolean { return this.selfOrigins.isSelfOriginUrl(rawUrl); }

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
      if (!rule || rule.host === "") continue;
      if (classifyHostname(rule.host) === "metadata_or_link_local") {
        continue;
      }
      if (isNonReachableSpecialIp(rule.host)) {
        continue;
      }
      if (this.isSelfOriginHost(rule.host, rule.port ?? "")) {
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

    if (this.isSelfOriginHost(targetHost, effectivePort)) {
      return false;
    }

    if (isNonReachableSpecialIp(targetHost)) {
      return false;
    }

    if (this.quarantinedHosts.has(normalized) || this.quarantinedHosts.has(targetHost)) {
      return false;
    }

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
    return isUserReachableLocalOrVpnHost(targetHost);
  }

  checkUrl(rawUrl: string | undefined, options: UrlCheckOptions = {}): UrlGuardDecision {
    if (options.incognito === true) {
      return reject("restricted_url", "Incognito tabs are permanently blocked by GOAT Browser Bridge.");
    }
    if (!rawUrl || rawUrl.trim().length === 0) {
      return reject("restricted_url", "Empty or missing URL is not permitted.");
    }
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

    const hostDecision = this.checkHttpHostnamePolicy(trimmed, parsed, scheme);
    if (hostDecision !== null) return hostDecision;
    return { allowed: true, normalizedOrigin: parsed.origin };
  }

  private checkHttpHostnamePolicy(trimmed: string, parsed: URL, scheme: string): UrlGuardDecision | null {
    const rawHostname = normalizeHostToken(parsed.hostname);
    const canonicalIp = canonicalizeIpLiteral(rawHostname);
    const targetHost = canonicalIp ?? rawHostname;
    const isTargetIp = canonicalIp !== null;
    const effectivePort = parsed.port !== "" ? parsed.port : defaultPortForScheme(scheme);

    if (isTargetIp) {
      const rawAuthHost = extractRawHttpHost(trimmed);
      if (rawAuthHost === null) return reject("blocked_host", "Malformed HTTP(S) IP authority rejected.");
      if (parseIpv4Octets(rawHostname) !== null) {
        if (!isStrictDottedQuad(rawAuthHost)) {
          return reject("blocked_host", "Obfuscated or non-ASCII IPv4 hostnames are blocked.");
        }
      } else if (!rawAuthHost.startsWith("[") || !rawAuthHost.endsWith("]")) {
        return reject("blocked_host", "IPv6 hostnames must be bracketed literals.");
      }
    }

    const hostClass = classifyHostname(rawHostname);
    if (hostClass === "metadata_or_link_local") {
      return reject("blocked_host", `Blocked SSRF/metadata host "${rawHostname}".`);
    }
    if (this.isSelfOriginHost(targetHost, effectivePort)) {
      return reject(
        "blocked_host",
        `GOAT control UI origin "${rawHostname}" is protected by self-origin guard and cannot be opened, read, or controlled by agents.`,
      );
    }
    if (isNonReachableSpecialIp(targetHost)) {
      return reject("blocked_host", `Blocked non-routable or special-use IP "${rawHostname}".`);
    }
    if (this.quarantinedHosts.has(rawHostname) || this.quarantinedHosts.has(targetHost)) {
      return reject(
        "blocked_host",
        `Host "${rawHostname}" is quarantined after resolving to an internal/private IP (DNS rebinding defense).`,
      );
    }
    for (const rule of this.parsedBlockedRules) {
      if (matchesParsedRule(targetHost, isTargetIp, effectivePort, rule, true)) {
        return reject("blocked_host", `Host "${rawHostname}" is blocked by policy.`);
      }
    }
    if (hostClass === "private_or_loopback" && !this.isRequestHostAllowlistedForPrivate(rawHostname, effectivePort)) {
      return reject("blocked_host", privateHostGuidance(rawHostname));
    }
    return null;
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
