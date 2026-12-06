// Network egress guard for Electron desktop agent tabs (FA-P0-1 parity with @goat2/browser-helper).
// Blocks direct, redirect, and DNS-resolved access to cloud metadata endpoints (IMDS) and
// non-loopback private/link-local/CGNAT/ULA networks while permitting explicit localhost dev targets.
import * as NodeDnsPromises from "node:dns/promises";
import * as NodeNet from "node:net";
import { isLocalPreviewUrl } from "../LocalPreviewProtocol.ts";
import { normalizePreviewUrl } from "../previewUrl.ts";
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";

const MAX_URL_CHARS = 8192;

const METADATA_HOSTNAMES: ReadonlySet<string> = new Set([
  "metadata.google.internal",
  "metadata.goog",
  "metadata",
  "instance-data",
  "instance-data.ec2.internal",
]);

const BLOCKED_NON_LOOPBACK_IPV4 = new NodeNet.BlockList();
for (const [network, prefix] of [
  ["0.0.0.0", 8],
  ["10.0.0.0", 8],
  ["100.64.0.0", 10], // CGNAT + cloud metadata (100.100.100.200)
  ["169.254.0.0", 16], // Link-local + IMDS (169.254.169.254, 169.254.170.2)
  ["172.16.0.0", 12],
  ["192.0.0.0", 24], // RFC 6890 (includes legacy IMDS 192.0.0.192)
  ["192.168.0.0", 16],
  ["198.18.0.0", 15],
  ["224.0.0.0", 3], // Multicast + reserved + broadcast
] as const) {
  BLOCKED_NON_LOOPBACK_IPV4.addSubnet(network, prefix, "ipv4");
}

const LOOPBACK_IPV4 = new NodeNet.BlockList();
LOOPBACK_IPV4.addSubnet("127.0.0.0", 8, "ipv4");

const BLOCKED_NON_LOOPBACK_IPV6 = new NodeNet.BlockList();
for (const [network, prefix] of [
  ["::ffff:0:0:0", 96],
  ["64:ff9b:1::", 48],
  ["2001::", 32],
  ["fc00::", 7], // ULA (includes IPv6 IMDS fd00:ec2::254)
  ["fe80::", 10], // Link-local
  ["fec0::", 10],
  ["ff00::", 8],
] as const) {
  BLOCKED_NON_LOOPBACK_IPV6.addSubnet(network, prefix, "ipv6");
}

const IPV4_MAPPED_V6 = new NodeNet.BlockList();
IPV4_MAPPED_V6.addSubnet("::ffff:0:0", 96, "ipv6");

const IPV4_COMPAT_OR_UNSPECIFIED_V6 = new NodeNet.BlockList();
IPV4_COMPAT_OR_UNSPECIFIED_V6.addSubnet("::", 96, "ipv6");

const NAT64_V6 = new NodeNet.BlockList();
NAT64_V6.addSubnet("64:ff9b::", 96, "ipv6");

const SIX_TO_FOUR_V6 = new NodeNet.BlockList();
SIX_TO_FOUR_V6.addSubnet("2002::", 16, "ipv6");

export interface EgressResolvedAddress {
  readonly address: string;
  readonly family: number;
}

export type EgressHostLookupFn = (host: string) => Promise<ReadonlyArray<EgressResolvedAddress>>;

export type EgressAddressClass = "public" | "loopback" | "blocked";

export interface AgentEgressOptions {
  readonly allowLoopback?: boolean;
  readonly dnsCheck?: boolean;
  readonly lookup?: EgressHostLookupFn;
  readonly failClosedOnDnsError?: boolean;
}

export type AgentEgressVerdict =
  | { readonly allowed: true }
  | { readonly allowed: false; readonly reason: string };

function stripBracketsAndZone(raw: string): string {
  let host = raw.trim();
  if (host.startsWith("[") && host.endsWith("]")) host = host.slice(1, -1);
  const zoneIdx = host.indexOf("%");
  if (zoneIdx !== -1) host = host.slice(0, zoneIdx);
  return host;
}

function normalizeHost(raw: string): string {
  return stripBracketsAndZone(raw).toLowerCase().replace(/\.+$/, "");
}

function parseIpv6Groups(address: string): number[] | null {
  const bare = stripBracketsAndZone(address);
  const dotted = /(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(bare);
  let text = bare;
  if (dotted && dotted[1] && dotted[2] && dotted[3] && dotted[4]) {
    const a = Number(dotted[1]);
    const b = Number(dotted[2]);
    const c = Number(dotted[3]);
    const d = Number(dotted[4]);
    if (a > 255 || b > 255 || c > 255 || d > 255) return null;
    text = `${bare.slice(0, dotted.index)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const parts = text.split("::");
  if (parts.length > 2) return null;
  const left = parts[0] ? parts[0].split(":") : [];
  const right = parts[1] ? parts[1].split(":") : [];
  const total = left.length + right.length;
  if (parts.length === 1 && total !== 8) return null;
  if (parts.length === 2 && total > 7) return null;
  const zeros = parts.length === 2 ? new Array<number>(8 - total).fill(0) : [];
  const groups: number[] = [];
  for (const part of left) {
    if (!/^[0-9a-f]{1,4}$/i.test(part)) return null;
    groups.push(Number.parseInt(part, 16));
  }
  groups.push(...zeros);
  for (const part of right) {
    if (!/^[0-9a-f]{1,4}$/i.test(part)) return null;
    groups.push(Number.parseInt(part, 16));
  }
  return groups.length === 8 ? groups : null;
}

function embeddedIpv4FromGroups(high: number, low: number): string {
  return `${(high >> 8) & 0xff}.${high & 0xff}.${(low >> 8) & 0xff}.${low & 0xff}`;
}

export function classifyIpAddress(raw: string): EgressAddressClass {
  const bare = stripBracketsAndZone(raw);
  const version = NodeNet.isIP(bare);
  if (version === 4) {
    if (LOOPBACK_IPV4.check(bare, "ipv4")) return "loopback";
    if (BLOCKED_NON_LOOPBACK_IPV4.check(bare, "ipv4")) return "blocked";
    return "public";
  }
  if (version === 6) {
    const groups = parseIpv6Groups(bare);
    if (!groups) return "blocked";
    const isLoopback =
      groups[0] === 0 && groups[1] === 0 && groups[2] === 0 && groups[3] === 0 &&
      groups[4] === 0 && groups[5] === 0 && groups[6] === 0 && groups[7] === 1;
    if (isLoopback) return "loopback";
    const isUnspecified = groups.every((g) => g === 0);
    if (isUnspecified) return "blocked";
    if (IPV4_MAPPED_V6.check(bare, "ipv6") || NAT64_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[6] ?? 0, groups[7] ?? 0));
    }
    if (IPV4_COMPAT_OR_UNSPECIFIED_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[6] ?? 0, groups[7] ?? 0));
    }
    if (SIX_TO_FOUR_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[1] ?? 0, groups[2] ?? 0));
    }
    if (BLOCKED_NON_LOOPBACK_IPV6.check(bare, "ipv6")) return "blocked";
    return "public";
  }
  return "blocked";
}

function isLoopbackHostname(host: string): boolean {
  return host === "localhost" || host.endsWith(".localhost");
}

function isBlockedHostname(host: string): boolean {
  if (!host) return true;
  if (METADATA_HOSTNAMES.has(host)) return true;
  if (host.endsWith(".internal") && (host.includes("metadata") || host.includes("instance-data"))) {
    return true;
  }
  return false;
}

/** Synchronous hostname + IP literal egress policy check for agent navigations & redirects. */
export function checkAgentEgressUrl(
  rawUrl: string,
  options?: Pick<AgentEgressOptions, "allowLoopback">,
): AgentEgressVerdict {
  const allowLoopback = options?.allowLoopback ?? true;
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || rawUrl.length > MAX_URL_CHARS) {
    return { allowed: false, reason: "URL is empty or exceeds maximum length." };
  }
  if (isLocalPreviewUrl(rawUrl)) return { allowed: true };
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { allowed: false, reason: "URL could not be parsed." };
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return { allowed: false, reason: `Protocol ${parsed.protocol} is not allowed for agent navigation.` };
  }
  const host = normalizeHost(parsed.hostname);
  if (isBlockedHostname(host)) {
    return { allowed: false, reason: `Host ${host} is a blocked metadata/internal endpoint.` };
  }
  if (isLoopbackHostname(host)) {
    return allowLoopback
      ? { allowed: true }
      : { allowed: false, reason: "Loopback host navigation is disabled by egress policy." };
  }
  const ipVersion = NodeNet.isIP(host);
  if (ipVersion !== 0) {
    const cls = classifyIpAddress(host);
    if (cls === "loopback") {
      return allowLoopback
        ? { allowed: true }
        : { allowed: false, reason: "Loopback IP navigation is disabled by egress policy." };
    }
    if (cls === "blocked") {
      return { allowed: false, reason: `IP address ${host} is in a blocked private or metadata range.` };
    }
    return { allowed: true };
  }
  return { allowed: true };
}

const defaultHostLookup: EgressHostLookupFn = async (host) => {
  const results = await NodeDnsPromises.lookup(host, { all: true, verbatim: true });
  return results.map((entry) => ({ address: entry.address, family: entry.family }));
};

/**
 * Async DNS-aware egress check: runs the synchronous check first and, for non-IP hostnames,
 * inspects all resolved A/AAAA records so DNS rebinding / internal DNS names resolving to
 * cloud metadata or RFC1918/ULA/link-local addresses are refused before navigation.
 */
export async function checkAgentEgressUrlWithDns(
  rawUrl: string,
  options?: AgentEgressOptions,
): Promise<AgentEgressVerdict> {
  const syncVerdict = checkAgentEgressUrl(rawUrl, options);
  if (!syncVerdict.allowed) return syncVerdict;
  if (isLocalPreviewUrl(rawUrl)) return { allowed: true };
  const parsed = new URL(rawUrl);
  const host = normalizeHost(parsed.hostname);
  if (isLoopbackHostname(host) || NodeNet.isIP(host) !== 0) return { allowed: true };

  const lookup = options?.lookup ?? defaultHostLookup;
  let records: ReadonlyArray<EgressResolvedAddress>;
  try {
    records = await lookup(host);
  } catch {
    return options?.failClosedOnDnsError === true
      ? { allowed: false, reason: `DNS resolution failed for ${host}.` }
      : { allowed: true };
  }
  for (const record of records) {
    const cls = classifyIpAddress(record.address);
    if (cls === "blocked") {
      return {
        allowed: false,
        reason: `Host ${host} resolved to a blocked private or metadata IP (${record.address}).`,
      };
    }
    // Non-loopback external hostnames MUST NEVER resolve to loopback (prevents DNS rebinding into local services).
    if (cls === "loopback") {
      return {
        allowed: false,
        reason: `External host ${host} resolved to a loopback IP (${record.address}); DNS rebinding to loopback is blocked.`,
      };
    }
  }
  return { allowed: true };
}

/**
 * Installs synchronous will-redirect / will-navigate egress enforcement on a guest WebContents
 * while the tab is agent-owned, blocking server redirects to IMDS or private IP literals (FA-P0-1).
 */
export function attachAgentRedirectEgressGuard(
  wc: Pick<Electron.WebContents, "on">,
  isAgent: () => boolean,
  onBlocked?: (url: string, reason: string) => void,
  options?: Pick<AgentEgressOptions, "allowLoopback">,
): void {
  const handle = (event: { preventDefault(): void }, targetUrl: string): void => {
    if (!isAgent()) return;
    const verdict = checkAgentEgressUrl(targetUrl, options);
    if (!verdict.allowed) {
      event.preventDefault();
      onBlocked?.(targetUrl, verdict.reason);
    }
  };
  wc.on("will-redirect", (event, url) => handle(event, url));
  wc.on("will-navigate", (event, url) => handle(event, url));
}

export function checkAgentUrlSync(
  url: string,
  options?: AgentEgressOptions,
): { readonly normalized: string } | AutomationRefusal {
  let normalized: string;
  try {
    normalized = normalizePreviewUrl(url);
  } catch {
    return refusal("params_not_allowed", "The URL is not one the browser opens.");
  }
  const verdict = checkAgentEgressUrl(normalized, options);
  return verdict.allowed ? { normalized } : refusal("params_not_allowed", verdict.reason);
}

export async function checkAgentUrlDns(
  normalizedUrl: string,
  options?: AgentEgressOptions,
): Promise<AutomationRefusal | null> {
  const verdict = await checkAgentEgressUrlWithDns(normalizedUrl, options);
  return verdict.allowed ? null : refusal("params_not_allowed", verdict.reason);
}
