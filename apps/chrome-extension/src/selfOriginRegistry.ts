// Layer 1 custom self-origin registry for GOAT control UI origins (custom domains / reverse proxies).

import {
  GOAT_CONTROL_SCHEMES,
  canonicalizeIpLiteral,
  isBuiltInGoatControlHostPort,
  normalizeHostToken,
} from "./ipHostPolicy.ts";

interface SelfOriginRule {
  readonly raw: string;
  readonly host: string;
  readonly port: string | null;
  readonly isIpLiteral: boolean;
  readonly wildcard: boolean;
}

function defaultPort(scheme: string): string {
  if (scheme === "http:" || scheme === "ws:") return "80";
  if (scheme === "https:" || scheme === "wss:") return "443";
  return "";
}

function parseSelfOriginEntry(rawInput: string): SelfOriginRule | null {
  const trimmed = rawInput.trim().toLowerCase();
  if (trimmed.length === 0 || trimmed === "*" || trimmed === "*.") return null;
  if (/^https?:\/\//u.test(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      const scheme = parsed.protocol.toLowerCase();
      if (scheme !== "http:" && scheme !== "https:") return null;
      const host = normalizeHostToken(parsed.hostname);
      if (host.length === 0) return null;
      const port = parsed.port !== "" ? parsed.port : defaultPort(scheme);
      const ip = canonicalizeIpLiteral(host);
      return { raw: parsed.origin.toLowerCase(), host: ip ?? host, port: port || null, isIpLiteral: ip !== null, wildcard: false };
    } catch {
      return null;
    }
  }
  if (/[\s/?#\\@]/u.test(trimmed)) return null;
  const portOnly = /^:([1-9]\d{0,4})$/u.exec(trimmed)?.[1];
  if (portOnly !== undefined && Number(portOnly) <= 65535) {
    return { raw: trimmed, host: "", port: portOnly, isIpLiteral: false, wildcard: false };
  }
  const wildcard = trimmed.startsWith("*.") || trimmed.startsWith(".");
  const candidate = trimmed.startsWith("*.") ? trimmed.slice(2) : trimmed.startsWith(".") ? trimmed.slice(1) : trimmed;
  let hostPart = candidate;
  let portPart: string | null = null;
  if (candidate.startsWith("[")) {
    const closeIdx = candidate.indexOf("]");
    if (closeIdx === -1) return null;
    hostPart = candidate.slice(1, closeIdx);
    const rest = candidate.slice(closeIdx + 1);
    if (rest.length > 0) {
      if (!/^:\d{1,5}$/u.test(rest) || Number(rest.slice(1)) > 65535) return null;
      portPart = String(Number(rest.slice(1)));
    }
  } else if (candidate.includes(":") && candidate.indexOf(":") === candidate.lastIndexOf(":")) {
    const idx = candidate.indexOf(":");
    hostPart = candidate.slice(0, idx);
    const pRaw = candidate.slice(idx + 1);
    if (!/^\d{1,5}$/u.test(pRaw) || Number(pRaw) > 65535) return null;
    portPart = String(Number(pRaw));
  }
  const cleaned = hostPart.replace(/\.+$/u, "");
  if (cleaned.length === 0) return null;
  const ip = canonicalizeIpLiteral(cleaned);
  if (ip !== null) return { raw: trimmed, host: ip, port: portPart, isIpLiteral: true, wildcard: false };
  try {
    const host = normalizeHostToken(new URL(`http://${cleaned}/`).hostname);
    if (host.length === 0) return null;
    const postIp = canonicalizeIpLiteral(host);
    return { raw: trimmed, host: postIp ?? host, port: portPart, isIpLiteral: postIp !== null, wildcard };
  } catch {
    return null;
  }
}

function matchesRule(host: string, isIp: boolean, port: string, rule: SelfOriginRule): boolean {
  if (rule.port !== null && port !== rule.port) return false;
  if (rule.host === "") return true;
  if (rule.isIpLiteral || isIp) return rule.isIpLiteral && isIp && host === rule.host;
  return host === rule.host || (rule.wildcard && host.endsWith(`.${rule.host}`));
}

export class SelfOriginRegistry {
  private entries: string[] = [];
  private rules: SelfOriginRule[] = [];

  setOrigins(origins: readonly string[]): void {
    const seen = new Set<string>();
    const next: SelfOriginRule[] = [];
    for (const item of origins) {
      const rule = parseSelfOriginEntry(item);
      if (!rule || seen.has(rule.raw)) continue;
      seen.add(rule.raw);
      next.push(rule);
    }
    this.entries = [...seen];
    this.rules = next;
  }

  addOrigin(origin: string): boolean {
    const rule = parseSelfOriginEntry(origin);
    if (!rule || this.entries.includes(rule.raw)) return false;
    this.entries.push(rule.raw);
    this.rules.push(rule);
    return true;
  }

  getOrigins(): readonly string[] {
    return this.entries;
  }

  isSelfOriginHost(hostname: string, effectivePort: string = ""): boolean {
    const normalized = normalizeHostToken(hostname);
    if (normalized.length === 0) return false;
    const ip = canonicalizeIpLiteral(normalized);
    const target = ip ?? normalized;
    if (isBuiltInGoatControlHostPort(target, effectivePort)) return true;
    return this.rules.some((rule) => matchesRule(target, ip !== null, effectivePort, rule));
  }

  isSelfOriginUrl(rawUrl: string | undefined): boolean {
    if (!rawUrl || rawUrl.trim().length === 0) return false;
    let current = rawUrl.trim();
    for (let depth = 0; depth < 3; depth += 1) {
      let parsed: URL;
      try {
        parsed = new URL(current);
      } catch {
        return false;
      }
      const scheme = parsed.protocol.toLowerCase();
      if (GOAT_CONTROL_SCHEMES.has(scheme)) return true;
      if (scheme === "blob:") {
        current = parsed.pathname;
        continue;
      }
      if (scheme !== "http:" && scheme !== "https:" && scheme !== "ws:" && scheme !== "wss:") return false;
      const port = parsed.port !== "" ? parsed.port : defaultPort(scheme);
      return this.isSelfOriginHost(parsed.hostname, port);
    }
    return false;
  }
}
