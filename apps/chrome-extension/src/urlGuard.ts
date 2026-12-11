// Dual-side fail-closed URL, scheme, origin, SSRF, CWS, UNC, blocked-host, and incognito guard.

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
  "javascript:",
  "data:",
  "blob:",
  "view-source:",
  "filesystem:",
]);

const METADATA_HOSTS = new Set([
  "169.254.169.254",
  "metadata.google.internal",
  "metadata.goog",
  "metadata.azure.internal",
]);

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
}

function reject(
  code: "restricted_url" | "blocked_host",
  message: string,
): UrlGuardDecision {
  return { allowed: false, code, message, nothingSent: true };
}

function normalizeHost(rawHost: string): string {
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
    // file://hostname/share (non-localhost UNC form)
    const match = /^file:\/\/([^/]+)\//iu.exec(trimmed);
    const host = match?.[1]?.toLowerCase() ?? "";
    if (host !== "" && host !== "localhost") {
      return true;
    }
  }
  return false;
}

function parseIpv4Octets(host: string): readonly [number, number, number, number] | null {
  const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/u.exec(host);
  if (!m) return null;
  const a = Number(m[1]);
  const b = Number(m[2]);
  const c = Number(m[3]);
  const d = Number(m[4]);
  if (a > 255 || b > 255 || c > 255 || d > 255) return null;
  return [a, b, c, d];
}

function isIpv4LinkLocal(host: string): boolean {
  const octets = parseIpv4Octets(host);
  if (!octets) return false;
  return octets[0] === 169 && octets[1] === 254;
}

function isBlockedIpv6Address(host: string): boolean {
  if (!host.includes(":")) return false;
  const lower = host.toLowerCase();

  // Link-local fe80::/10 (fe80..febf)
  if (/^fe[89ab][0-9a-f]:/u.test(lower)) {
    return true;
  }

  // IPv4-mapped IPv6 ::ffff:a.b.c.d or normalized hex ::ffff:7f00:1 / ::ffff:a9fe:a9fe
  if (lower.startsWith("::ffff:")) {
    const rest = lower.slice("::ffff:".length);
    // Dotted IPv4 form
    const dotted = parseIpv4Octets(rest);
    if (dotted) {
      const [oct1, oct2, oct3, oct4] = dotted;
      if (
        oct1 === 127 ||
        (oct1 === 169 && oct2 === 254) ||
        (oct1 === 0 && oct2 === 0 && oct3 === 0 && oct4 === 0)
      ) {
        return true;
      }
    }
    // Hex form (e.g., 7f00:0001 or a9fe:a9fe)
    const parts = rest.split(":");
    if (parts.length === 2) {
      const hi = Number.parseInt(parts[0] ?? "", 16);
      const lo = Number.parseInt(parts[1] ?? "", 16);
      if (!Number.isNaN(hi) && !Number.isNaN(lo)) {
        const oct1 = (hi >>> 8) & 0xff;
        const oct2 = hi & 0xff;
        if (oct1 === 127 || (oct1 === 169 && oct2 === 254) || (hi === 0 && lo === 0)) {
          return true;
        }
      }
    }
  }

  // 0:0:0:0:0:ffff:... expanded IPv4-mapped form
  const mappedExpanded = /^(?:0{1,4}:){5}ffff:(.+)$/u.exec(lower);
  if (mappedExpanded?.[1]) {
    return isBlockedIpv6Address(`::ffff:${mappedExpanded[1]}`);
  }

  return false;
}

function isExtensionStoreUrl(url: URL): boolean {
  const host = normalizeHost(url.hostname);
  const pathname = url.pathname.toLowerCase();
  if (host === "chromewebstore.google.com") {
    return true;
  }
  if (host === "chrome.google.com" && (pathname === "/webstore" || pathname.startsWith("/webstore/"))) {
    return true;
  }
  if (
    host === "microsoftedge.microsoft.com" &&
    (pathname === "/addons" || pathname.startsWith("/addons/"))
  ) {
    return true;
  }
  return false;
}

function defaultPortForScheme(scheme: string): string {
  if (scheme === "http:") return "80";
  if (scheme === "https:") return "443";
  return "";
}

function matchesBlockedRule(
  hostname: string,
  effectivePort: string,
  rule: string,
): boolean {
  const normalized = rule.trim().toLowerCase().replace(/\.+$/u, "");
  if (normalized.length === 0) return false;

  // Bracketed IPv6 rule with optional port: "[::1]:8080" or "[::1]"
  if (normalized.startsWith("[")) {
    const closeIdx = normalized.indexOf("]");
    if (closeIdx === -1) return false;
    const ruleHost = normalized.slice(1, closeIdx);
    const rest = normalized.slice(closeIdx + 1);
    if (rest.startsWith(":")) {
      const rulePort = rest.slice(1);
      return hostname === ruleHost && effectivePort === rulePort;
    }
    return hostname === ruleHost;
  }

  // Hostname with explicit port (e.g., "example.com:8443" or "example.com:443")
  const colonIdx = normalized.indexOf(":");
  if (colonIdx !== -1 && normalized.indexOf(":", colonIdx + 1) === -1) {
    const ruleHost = normalized.slice(0, colonIdx).replace(/\.+$/u, "");
    const rulePort = normalized.slice(colonIdx + 1);
    if (effectivePort !== rulePort) return false;
    if (ruleHost.startsWith("*.")) {
      const base = ruleHost.slice(2);
      return hostname === base || hostname.endsWith(`.${base}`);
    }
    if (ruleHost.startsWith(".")) {
      const base = ruleHost.slice(1);
      return hostname === base || hostname.endsWith(`.${base}`);
    }
    return hostname === ruleHost || hostname.endsWith(`.${ruleHost}`);
  }

  if (normalized.startsWith("*.")) {
    const base = normalized.slice(2);
    return hostname === base || hostname.endsWith(`.${base}`);
  }
  if (normalized.startsWith(".")) {
    const base = normalized.slice(1);
    return hostname === base || hostname.endsWith(`.${base}`);
  }
  return hostname === normalized || hostname.endsWith(`.${normalized}`);
}

export class UrlGuard {
  private blockedHosts: string[] = [];

  setBlockedHosts(hosts: readonly string[]): void {
    const unique = new Set<string>();
    for (const host of hosts) {
      const cleaned = host.trim().toLowerCase();
      if (cleaned.length > 0) {
        unique.add(cleaned);
      }
    }
    this.blockedHosts = [...unique];
  }

  getBlockedHosts(): readonly string[] {
    return this.blockedHosts;
  }

  checkUrl(rawUrl: string | undefined, options: UrlCheckOptions = {}): UrlGuardDecision {
    if (options.incognito === true) {
      return reject("restricted_url", "Incognito tabs are permanently blocked by GOAT Browser Bridge.");
    }
    if (!rawUrl || rawUrl.trim().length === 0) {
      return reject("restricted_url", "Empty or missing URL is not permitted.");
    }
    const trimmed = rawUrl.trim();
    if (isWindowsUncPath(trimmed)) {
      return reject("restricted_url", "Windows UNC network paths are blocked.");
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
      if (options.allowAboutBlank === true && parsed.href.toLowerCase() === "about:blank") {
        return { allowed: true, normalizedOrigin: "about:blank" };
      }
      return reject("restricted_url", `URL "${parsed.href}" is not allowed.`);
    }

    if (scheme === "file:") {
      // Reject any remote-host UNC form (including backslash or host-only file://evil.com\share)
      // even when allowFileScheme is enabled.
      const fileHost = normalizeHost(parsed.hostname);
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

    if (isExtensionStoreUrl(parsed)) {
      return reject("restricted_url", "Browser extension store pages are restricted.");
    }

    const hostname = normalizeHost(parsed.hostname);
    if (
      METADATA_HOSTS.has(hostname) ||
      isIpv4LinkLocal(hostname) ||
      isBlockedIpv6Address(hostname)
    ) {
      return reject("blocked_host", `Blocked SSRF/metadata host "${hostname}".`);
    }

    const effectivePort = parsed.port !== "" ? parsed.port : defaultPortForScheme(scheme);
    for (const rule of this.blockedHosts) {
      if (matchesBlockedRule(hostname, effectivePort, rule)) {
        return reject("blocked_host", `Host "${hostname}" is blocked by policy.`);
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
