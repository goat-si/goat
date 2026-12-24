// Network egress guard for Electron desktop agent tabs & agent popups.
// Enforces direct, redirect, subresource, subframe, WebSocket, and DNS-resolved egress checks while
// preserving normal non-agent user tabs and explicit same-origin localhost dev previews.
import * as NodeDnsPromises from "node:dns/promises";
import * as NodeNet from "node:net";
import { isLocalPreviewUrl } from "../LocalPreviewProtocol.ts";
import { normalizePreviewUrl } from "../previewUrl.ts";
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";
import { agentPolicyRefusal } from "./browserPolicy.ts";
import {
  embeddedIpv4FromGroups,
  IPV4_MAPPED_V6,
  isBlockedHostname,
  isExplicitLoopbackLiteral,
  isLanHostname,
  isLoopbackHostname,
  isPrivateLanAddress,
  LOOPBACK_IPV4,
  normalizeHost,
  parseIpv6Groups,
  stripBracketsAndZone,
} from "./egressAddress.ts";

export { isPrivateLanAddress } from "./egressAddress.ts";

const MAX_URL_CHARS = 8192;
const MAX_TRACKED_REDIRECTS = 1024;
/** Sites an agent showed in one session that are remembered; past this every site counts as one of them. */
const MAX_AGENT_ORIGINS = 512;
/** Chromium ends a service worker's event after at most 5 minutes, so one an agent's page left busy is gone by then. */
const WORKER_LINGER_MS = 5 * 60_000;
const CONTROL_CHAR_RE = /[\x00-\x1f\x7f]/;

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
  /**
   * Canonical private-network origin (`canonicalPrivateNetworkOrigin`) whose own RFC 1918 / ULA
   * addresses a target of exactly that origin may use. Only set for workers of a person's open LAN
   * page while no agent tab is active; null or absent keeps every private address blocked.
   */
  readonly allowedPrivateNetworkOrigin?: string | null;
  readonly allowLoopback?: boolean;
  /** When defined (including null), restricts loopback targets to this exact canonical loopback origin. */
  readonly allowedLoopbackOrigin?: string | null;
  /** Permit ws: and wss: schemes (used for subrequest / WebRequest inspection). */
  readonly allowWebSocket?: boolean;
  /** Permit safe non-network browser-internal schemes (data:, blob:, about:) for subresources. */
  readonly allowSafeSubresourceSchemes?: boolean;
  readonly dnsCheck?: boolean;
  readonly lookup?: EgressHostLookupFn;
  /** Defaults to true (fail closed when DNS lookup errors or yields no records). */
  readonly failClosedOnDnsError?: boolean;
}

export type AgentEgressVerdict =
  | { readonly allowed: true }
  | { readonly allowed: false; readonly reason: string };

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
    if (IPV4_MAPPED_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[6] ?? 0, groups[7] ?? 0));
    }
    if (IPV4_COMPAT_OR_UNSPECIFIED_V6.check(bare, "ipv6")) {
      return "blocked";
    }
    if (NAT64_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[6] ?? 0, groups[7] ?? 0)) === "public"
        ? "public"
        : "blocked";
    }
    if (SIX_TO_FOUR_V6.check(bare, "ipv6")) {
      return classifyIpAddress(embeddedIpv4FromGroups(groups[1] ?? 0, groups[2] ?? 0)) === "public"
        ? "public"
        : "blocked";
    }
    if (BLOCKED_NON_LOOPBACK_IPV6.check(bare, "ipv6")) return "blocked";
    return "public";
  }
  return "blocked";
}

/**
 * Returns the canonical loopback origin (`http://localhost:5173`, `http://127.0.0.1:3000`, `http://[::1]:5173`, ...)
 * for explicit loopback `http:`/`https:`/`ws:`/`wss:` URLs, mapping `ws:` -> `http:` and `wss:` -> `https:` so
 * same-origin WebSocket upgrades (e.g. Vite HMR) match their page's authorized loopback origin.
 * Returns `null` for non-loopback, non-network, or malformed URLs.
 */
export function canonicalLoopbackOrigin(rawUrl: string): string | null {
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || rawUrl.length > MAX_URL_CHARS || CONTROL_CHAR_RE.test(rawUrl)) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }
  let scheme: "http:" | "https:";
  if (parsed.protocol === "http:" || parsed.protocol === "ws:") scheme = "http:";
  else if (parsed.protocol === "https:" || parsed.protocol === "wss:") scheme = "https:";
  else return null;

  const host = normalizeHost(parsed.hostname);
  if (!isLoopbackHostname(host) && !isExplicitLoopbackLiteral(host)) return null;

  const isV6 = NodeNet.isIP(host) === 6;
  const formattedHost = isV6 ? "[::1]" : host;
  const defaultPort = scheme === "https:" ? "443" : "80";
  const portSuffix = parsed.port && parsed.port !== defaultPort ? `:${parsed.port}` : "";
  return `${scheme}//${formattedHost}${portSuffix}`;
}

/**
 * Returns the canonical origin (`http://192.168.1.50:8080`, `https://nas.local`, `http://[fd12::7]`, ...)
 * of an `http:`/`https:`/`ws:`/`wss:` URL on the local network: an RFC 1918 / ULA IP literal, or a
 * hostname that only resolves locally (`*.local`, `*.lan`, `*.home.arpa`, `*.localdomain`, one label).
 * `ws:` maps to `http:` and `wss:` to `https:`. Returns `null` for loopback, link-local, metadata,
 * public, non-network, or malformed URLs.
 */
export function canonicalPrivateNetworkOrigin(rawUrl: string): string | null {
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || rawUrl.length > MAX_URL_CHARS || CONTROL_CHAR_RE.test(rawUrl)) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }
  let scheme: "http:" | "https:";
  if (parsed.protocol === "http:" || parsed.protocol === "ws:") scheme = "http:";
  else if (parsed.protocol === "https:" || parsed.protocol === "wss:") scheme = "https:";
  else return null;
  const host = normalizeHost(parsed.hostname);
  if (isLoopbackHostname(host) || isBlockedHostname(host)) return null;
  const version = NodeNet.isIP(host);
  if (version === 0 ? !isLanHostname(host) : !isPrivateLanAddress(host)) return null;
  const formattedHost = version === 6 ? `[${host}]` : host;
  const defaultPort = scheme === "https:" ? "443" : "80";
  const portSuffix = parsed.port && parsed.port !== defaultPort ? `:${parsed.port}` : "";
  return `${scheme}//${formattedHost}${portSuffix}`;
}

function sameAllowedPrivateNetworkOrigin(rawUrl: string, allowed: string | null | undefined): boolean {
  return typeof allowed === "string" && canonicalPrivateNetworkOrigin(rawUrl) === allowed;
}

function isSafeNonNetworkSubresourceScheme(protocol: string): boolean {
  return protocol === "data:" || protocol === "blob:" || protocol === "about:";
}

/** Synchronous hostname + IP literal + same-origin loopback egress policy check. */
export function checkAgentEgressUrl(
  rawUrl: string,
  options?: Pick<
    AgentEgressOptions,
    | "allowLoopback"
    | "allowedLoopbackOrigin"
    | "allowWebSocket"
    | "allowSafeSubresourceSchemes"
    | "allowedPrivateNetworkOrigin"
  >,
): AgentEgressVerdict {
  const allowLoopback = options?.allowLoopback ?? true;
  if (typeof rawUrl !== "string" || rawUrl.length === 0 || rawUrl.length > MAX_URL_CHARS || CONTROL_CHAR_RE.test(rawUrl)) {
    return { allowed: false, reason: "URL is empty, contains control characters, or exceeds maximum length." };
  }
  // Track 6A-2: the person's live agent browser policy (agent access, blocked hosts) comes before every other rule.
  const policyRefusal = agentPolicyRefusal(rawUrl);
  if (policyRefusal !== null) return { allowed: false, reason: policyRefusal };
  if (isLocalPreviewUrl(rawUrl)) return { allowed: true };
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { allowed: false, reason: "URL could not be parsed." };
  }
  if (options?.allowSafeSubresourceSchemes === true && isSafeNonNetworkSubresourceScheme(parsed.protocol)) {
    return { allowed: true };
  }
  const isHttp = parsed.protocol === "http:" || parsed.protocol === "https:";
  const isWs = parsed.protocol === "ws:" || parsed.protocol === "wss:";
  if (!isHttp && !(options?.allowWebSocket === true && isWs)) {
    return { allowed: false, reason: `Protocol ${parsed.protocol} is not allowed for agent egress.` };
  }
  const host = normalizeHost(parsed.hostname);
  if (isBlockedHostname(host)) {
    return { allowed: false, reason: `Host ${host} is a blocked metadata/internal endpoint.` };
  }

  const checkLoopbackTarget = (label: string): AgentEgressVerdict => {
    if (!allowLoopback) {
      return { allowed: false, reason: `${label} egress is disabled by policy.` };
    }
    if (options?.allowedLoopbackOrigin !== undefined) {
      const targetOrigin = canonicalLoopbackOrigin(rawUrl);
      if (options.allowedLoopbackOrigin === null || targetOrigin === null || targetOrigin !== options.allowedLoopbackOrigin) {
        return {
          allowed: false,
          reason: `Cross-origin loopback egress to ${rawUrl} is blocked (authorized: ${options.allowedLoopbackOrigin ?? "none"}).`,
        };
      }
    }
    return { allowed: true };
  };

  if (isLoopbackHostname(host)) {
    return checkLoopbackTarget("Loopback host");
  }
  const ipVersion = NodeNet.isIP(host);
  if (ipVersion !== 0) {
    const cls = classifyIpAddress(host);
    if (cls === "loopback") {
      return checkLoopbackTarget("Loopback IP");
    }
    if (cls === "blocked") {
      if (isPrivateLanAddress(host) && sameAllowedPrivateNetworkOrigin(rawUrl, options?.allowedPrivateNetworkOrigin)) {
        return { allowed: true };
      }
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
 * cloud metadata, RFC1918/ULA/link-local, or loopback addresses are refused before connection.
 * Fails closed on DNS errors or empty record sets by default (W9 P0-1).
 */
export async function checkAgentEgressUrlWithDns(
  rawUrl: string,
  options?: AgentEgressOptions,
): Promise<AgentEgressVerdict> {
  const syncVerdict = checkAgentEgressUrl(rawUrl, options);
  if (!syncVerdict.allowed) return syncVerdict;
  if (isLocalPreviewUrl(rawUrl)) return { allowed: true };
  const parsed = new URL(rawUrl);
  if (options?.allowSafeSubresourceSchemes === true && isSafeNonNetworkSubresourceScheme(parsed.protocol)) {
    return { allowed: true };
  }
  const host = normalizeHost(parsed.hostname);
  if (isLoopbackHostname(host) || NodeNet.isIP(host) !== 0) return { allowed: true };

  const failClosed = options?.failClosedOnDnsError !== false;
  const lookup = options?.lookup ?? defaultHostLookup;
  let records: ReadonlyArray<EgressResolvedAddress>;
  try {
    records = await lookup(host);
  } catch {
    return failClosed
      ? { allowed: false, reason: `DNS resolution failed for ${host}.` }
      : { allowed: true };
  }
  if (records.length === 0) {
    return failClosed
      ? { allowed: false, reason: `DNS resolution returned no addresses for ${host}.` }
      : { allowed: true };
  }
  const lanOrigin = sameAllowedPrivateNetworkOrigin(rawUrl, options?.allowedPrivateNetworkOrigin);
  for (const record of records) {
    const cls = classifyIpAddress(record.address);
    if (cls === "blocked" && lanOrigin && isPrivateLanAddress(record.address)) continue;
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

/** Validates an agent tab or agent popup window.open URL synchronously before creating any window or tab. */
export function checkAgentPopupOpenUrl(
  rawUrl: string,
  options?: {
    readonly sourceUrl?: string;
    readonly allowedLoopbackOrigin?: string | null;
  },
): AgentEgressVerdict {
  if (rawUrl === "" || rawUrl === "about:blank") return { allowed: true };
  const allowedOrigin = options?.allowedLoopbackOrigin ?? null;
  const sourceLoopback = options?.sourceUrl ? canonicalLoopbackOrigin(options.sourceUrl) : null;
  const effectiveLoopback = allowedOrigin !== null && sourceLoopback === allowedOrigin ? allowedOrigin : null;
  return checkAgentEgressUrl(rawUrl, {
    allowLoopback: effectiveLoopback !== null,
    allowedLoopbackOrigin: effectiveLoopback,
  });
}

export interface AgentWebRequestDetails {
  readonly id?: number;
  readonly url: string;
  readonly resourceType?: string;
  readonly initiatorOrigin?: string | undefined;
  readonly referrer?: string | undefined;
  readonly frame?: { readonly url?: string } | null | undefined;
  readonly webContentsId?: number | undefined;
  readonly webContents?: { readonly id?: number } | undefined;
}

export interface AgentWebRequestPolicy {
  readonly allowLoopback?: boolean;
  readonly allowedLoopbackOrigin: string | null;
  readonly currentUrl: string;
  readonly prevHopUrl?: string | undefined;
  readonly isExplicitMainFrameNav?: boolean;
  readonly lookup?: EgressHostLookupFn | undefined;
  readonly failClosedOnDnsError?: boolean;
  /** Worker requests only: the person's open LAN page origin (see `AgentEgressOptions`). */
  readonly allowedPrivateNetworkOrigin?: string | null;
}

function resolveSubrequestInitiatorOrigin(
  details: AgentWebRequestDetails,
  currentUrl: string,
  canonical: (rawUrl: string) => string | null,
): string | null {
  if (details.initiatorOrigin !== undefined) {
    if (details.initiatorOrigin === "" || details.initiatorOrigin === "null") return null;
    return canonical(details.initiatorOrigin);
  }
  if (details.frame !== undefined) {
    const frameUrl = details.frame?.url ?? "";
    if (!frameUrl || frameUrl === "about:blank" || frameUrl === "about:srcdoc") return null;
    return canonical(frameUrl);
  }
  if (details.referrer) {
    return canonical(details.referrer);
  }
  return canonical(currentUrl);
}

function resolveSubrequestInitiatorLoopback(
  details: AgentWebRequestDetails,
  currentUrl: string,
): string | null {
  return resolveSubrequestInitiatorOrigin(details, currentUrl, canonicalLoopbackOrigin);
}

/** Evaluates any Chromium WebRequest (mainFrame, subFrame, XHR/fetch, image, script, WebSocket, redirects) for an agent WebContents. */
export async function evaluateAgentWebRequest(
  details: AgentWebRequestDetails,
  policy: AgentWebRequestPolicy,
): Promise<AgentEgressVerdict> {
  const isMainFrame = details.resourceType === "mainFrame";
  const isRedirect = policy.prevHopUrl !== undefined;
  const allowedOrigin = policy.allowLoopback === false ? null : policy.allowedLoopbackOrigin;

  let effectiveLoopback: string | null = null;
  if (allowedOrigin !== null) {
    if (isRedirect) {
      effectiveLoopback =
        canonicalLoopbackOrigin(policy.prevHopUrl ?? "") === allowedOrigin ? allowedOrigin : null;
    } else if (isMainFrame) {
      const current = policy.currentUrl;
      const isInitialBlank = current === "" || current === "about:blank";
      effectiveLoopback =
        policy.isExplicitMainFrameNav === true ||
        isInitialBlank ||
        canonicalLoopbackOrigin(current) === allowedOrigin
          ? allowedOrigin
          : null;
    } else {
      const initiatorLoopback = resolveSubrequestInitiatorLoopback(details, policy.currentUrl);
      effectiveLoopback = initiatorLoopback === allowedOrigin ? allowedOrigin : null;
    }
  }

  // A private-network origin only ever covers a worker subrequest its own page started, never a
  // main frame, and a redirect only when the previous hop was already that origin.
  const allowedLan = policy.allowedPrivateNetworkOrigin ?? null;
  let effectiveLan: string | null = null;
  if (allowedLan !== null && !isMainFrame) {
    const source = isRedirect
      ? canonicalPrivateNetworkOrigin(policy.prevHopUrl ?? "")
      : resolveSubrequestInitiatorOrigin(details, policy.currentUrl, canonicalPrivateNetworkOrigin);
    effectiveLan = source === allowedLan ? allowedLan : null;
  }

  return checkAgentEgressUrlWithDns(details.url, {
    allowLoopback: effectiveLoopback !== null,
    allowedLoopbackOrigin: effectiveLoopback,
    allowedPrivateNetworkOrigin: effectiveLan,
    allowWebSocket: !isMainFrame,
    allowSafeSubresourceSchemes: !isMainFrame,
    ...(policy.lookup ? { lookup: policy.lookup } : {}),
    failClosedOnDnsError: policy.failClosedOnDnsError ?? true,
  });
}

export interface GuardableWebRequest {
  onBeforeRequest(
    listener:
      | ((
          details: Electron.OnBeforeRequestListenerDetails,
          callback: (response: Electron.CallbackResponse) => void,
        ) => void)
      | null,
  ): void;
  onBeforeRedirect?(listener: ((details: Electron.OnBeforeRedirectListenerDetails) => void) | null): void;
  onCompleted?(listener: ((details: Electron.OnCompletedListenerDetails) => void) | null): void;
  onErrorOccurred?(listener: ((details: Electron.OnErrorOccurredListenerDetails) => void) | null): void;
}

export interface GuardableSession {
  readonly webRequest?: GuardableWebRequest | undefined;
  resolveHost?(
    host: string,
    options?: { readonly cacheUsage?: "allowed" | "staleAllowed" | "disallowed" },
  ): Promise<{ readonly endpoints: ReadonlyArray<{ readonly address: string; readonly family?: string }> }>;
}

export interface GuardableWebContents {
  readonly id?: number;
  readonly session?: GuardableSession | undefined;
  isDestroyed?(): boolean;
  getURL?(): string;
  on(event: "will-redirect" | "will-navigate", listener: (event: { preventDefault(): void }, url: string) => void): unknown;
  on(event: "destroyed", listener: () => void): unknown;
  once?(event: "destroyed", listener: () => void): unknown;
  off?(event: string, listener: (...args: never[]) => void): unknown;
}

export interface AttachAgentEgressGuardOptions {
  readonly isAgent: () => boolean;
  /** Authorized canonical loopback origin (e.g. "http://localhost:5173") or null when loopback is not authorized. */
  readonly getAllowedLoopbackOrigin?: () => string | null;
  /** Returns true while an explicit agent open/navigate to targetUrl is in flight. */
  readonly isExplicitAgentNav?: (targetUrl: string) => boolean;
  /** Origin/URL used for blank popups whose getURL() is still about:blank. */
  readonly fallbackOriginUrl?: string | undefined;
  readonly allowLoopback?: boolean;
  readonly lookup?: EgressHostLookupFn | undefined;
  readonly failClosedOnDnsError?: boolean;
  readonly onBlocked?: (url: string, reason: string) => void;
}

interface SessionGuardEntry {
  readonly wc: GuardableWebContents;
  readonly options: AttachAgentEgressGuardOptions;
  /** Whether an agent had these contents when they were last looked at. */
  heldByAgent: boolean;
}

interface SessionEgressDispatcher {
  readonly entries: Map<number, SessionGuardEntry>;
  readonly redirectFrom: Map<number, string>;
  /** When the latest agent tab closed or went back to a person; null while none has. */
  agentLeftAt: number | null;
  /** Sites agents showed on this session (documents and frames): the ones whose workers may be an agent's. */
  readonly agentOrigins: Set<string>;
  lastAgentOptions: AttachAgentEgressGuardOptions | undefined;
  pageGate?: SessionPageGate;
}

/** Electron's names for requests that load a document: "object" is one inside <object> or <embed>. */
const DOCUMENT_REQUESTS: ReadonlySet<string> = new Set(["mainFrame", "subFrame", "object"]);

/** Decides whether a document (main frame or any frame in it) that passed the agent checks may load. */
export type SessionPageGate = (details: {
  readonly id: number;
  readonly url: string;
  readonly mainFrame: boolean;
  readonly webContentsId?: number;
}) => true | Promise<boolean>;

const sessionDispatchers = new WeakMap<object, SessionEgressDispatcher>();

function safeGetUrl(wc: GuardableWebContents, fallback?: string): string {
  try {
    if (wc.isDestroyed?.() === true) return fallback ?? "";
    const url = wc.getURL?.() ?? "";
    if ((!url || url === "about:blank") && fallback) return fallback;
    return url;
  } catch {
    return fallback ?? "";
  }
}

function recordRedirectHop(map: Map<number, string>, requestId: number, prevUrl: string): void {
  if (map.has(requestId)) map.delete(requestId);
  while (map.size >= MAX_TRACKED_REDIRECTS) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
  map.set(requestId, prevUrl);
}

function normalizedWebContentsId(details: {
  readonly webContentsId?: number | undefined;
  readonly webContents?: { readonly id?: number } | undefined;
}): number | undefined {
  const raw = details.webContentsId ?? details.webContents?.id;
  return typeof raw === "number" && raw >= 0 ? raw : undefined;
}

function webOrigin(rawUrl: string | undefined): string | null {
  const parsed = rawUrl ? URL.parse(rawUrl) : null;
  return parsed?.protocol === "http:" || parsed?.protocol === "https:" ? parsed.origin : null;
}

/** Notes that an agent has these contents now, and the site they show. */
function noteAgentHold(dispatcher: SessionEgressDispatcher, entry: SessionGuardEntry, loadingUrl?: string): void {
  entry.heldByAgent = true;
  dispatcher.lastAgentOptions = entry.options;
  for (const origin of [webOrigin(safeGetUrl(entry.wc, entry.options.fallbackOriginUrl)), webOrigin(loadingUrl)]) {
    if (origin !== null && dispatcher.agentOrigins.size <= MAX_AGENT_ORIGINS) dispatcher.agentOrigins.add(origin);
  }
}

/**
 * Whether a request without contents (a service or shared worker's) stays under the agent rules once no agent tab is
 * left. For WORKER_LINGER_MS every one does, since a worker an agent's page started may still run. After that only a
 * worker of a site an agent showed, while no open tab shows that site: the browser can wake it for a sync event. A
 * request that names no site may come from such a worker, so it stays guarded as long as there is such a site. The
 * person's own pages and their workers are free again.
 */
function guardsLeftoverWorker(dispatcher: SessionEgressDispatcher, details: AgentWebRequestDetails): boolean {
  if (dispatcher.agentLeftAt === null) return false;
  if (Date.now() - dispatcher.agentLeftAt < WORKER_LINGER_MS) return true;
  const origin = resolveSubrequestInitiatorOrigin(details, "", webOrigin);
  const shown = new Set([...dispatcher.entries.values()].map((entry) => webOrigin(safeGetUrl(entry.wc, entry.options.fallbackOriginUrl))));
  const tooManySites = dispatcher.agentOrigins.size > MAX_AGENT_ORIGINS;
  if (origin === null) return tooManySites || [...dispatcher.agentOrigins].some((site) => !shown.has(site));
  return (tooManySites || dispatcher.agentOrigins.has(origin)) && !shown.has(origin);
}

function resolveEntryAllowedLoopback(entry: SessionGuardEntry): string | null {
  if (entry.options.allowLoopback === false) return null;
  if (entry.options.getAllowedLoopbackOrigin) return entry.options.getAllowedLoopbackOrigin();
  return canonicalLoopbackOrigin(safeGetUrl(entry.wc, entry.options.fallbackOriginUrl));
}

function createSessionHostLookup(session: GuardableSession): EgressHostLookupFn | undefined {
  if (typeof session.resolveHost !== "function") return undefined;
  const resolveHost = session.resolveHost.bind(session);
  return async (hostname: string): Promise<ReadonlyArray<{ readonly address: string; readonly family: number }>> => {
    const resolved = await resolveHost(hostname, { cacheUsage: "allowed" });
    return (resolved?.endpoints ?? [])
      .filter((ep) => typeof ep?.address === "string" && ep.address.length > 0)
      .map((ep) => ({
        address: ep.address,
        family: ep.family === "ipv6" ? 6 : ep.family === "ipv4" ? 4 : NodeNet.isIP(ep.address) || 4,
      }));
  };
}

function ensureSessionDispatcher(session: GuardableSession, webRequest: GuardableWebRequest): SessionEgressDispatcher {
  let dispatcher = sessionDispatchers.get(session);
  if (dispatcher) return dispatcher;

  const entries = new Map<number, SessionGuardEntry>();
  const redirectFrom = new Map<number, string>();
  const sessionLookup = createSessionHostLookup(session);
  dispatcher = { entries, redirectFrom, agentLeftAt: null, agentOrigins: new Set(), lastAgentOptions: undefined };
  sessionDispatchers.set(session, dispatcher);

  const activeAgentEntries = (): SessionGuardEntry[] => {
    const out: SessionGuardEntry[] = [];
    for (const entry of entries.values()) {
      if (entry.options.isAgent()) {
        noteAgentHold(dispatcher, entry);
        out.push(entry);
      } else if (entry.heldByAgent) {
        entry.heldByAgent = false;
        dispatcher.agentLeftAt = Date.now();
      }
    }
    return out;
  };

  webRequest.onBeforeRedirect?.((details) => {
    const wcId = normalizedWebContentsId(details);
    if (wcId === undefined) {
      if (activeAgentEntries().length > 0 || dispatcher.agentLeftAt !== null) {
        recordRedirectHop(redirectFrom, details.id, details.url);
      }
      return;
    }
    const entry = entries.get(wcId);
    if (!entry || !entry.options.isAgent()) return;
    noteAgentHold(dispatcher, entry);
    recordRedirectHop(redirectFrom, details.id, details.url);
  });

  webRequest.onCompleted?.((details) => {
    redirectFrom.delete(details.id);
  });

  webRequest.onErrorOccurred?.((details) => {
    redirectFrom.delete(details.id);
  });

  const checkRequest = (
    details: Electron.OnBeforeRequestListenerDetails,
    callback: (response: Electron.CallbackResponse) => void,
  ): void => {
    const wcId = normalizedWebContentsId(details);
    let settled = false;
    const answer = (response: Electron.CallbackResponse): void => {
      try {
        callback(response);
      } catch {
        // Ignore callback failure if session is tearing down.
      }
    };
    const respond = (response: Electron.CallbackResponse): void => {
      if (settled) return;
      settled = true;
      const mainFrame = details.resourceType === "mainFrame";
      const gate = response.cancel !== true && DOCUMENT_REQUESTS.has(details.resourceType) ? dispatcher.pageGate : undefined;
      const admitted = gate?.({ id: details.id, url: details.url, mainFrame, ...(wcId !== undefined ? { webContentsId: wcId } : {}) }) ?? true;
      if (admitted === true) answer(response);
      // The wait can be long: an agent may have taken the tab, or the address may resolve elsewhere now. Check again.
      else admitted.then((ok) => (ok ? checkRequest(details, callback) : answer({ cancel: true })), () => answer({ cancel: true }));
    };

    if (wcId === undefined) {
      // ServiceWorker / SharedWorker / session-level background requests carry no webContentsId.
      // Whenever this session hosts an agent tab, or one may have left a worker behind, enforce agent egress fail-closed.
      const agents = activeAgentEntries();
      if (agents.length === 0 && !guardsLeftoverWorker(dispatcher, details)) {
        respond({});
        return;
      }
      const refOptions = agents[0]?.options ?? dispatcher.lastAgentOptions;
      const initiatorLoopback = resolveSubrequestInitiatorLoopback(details, "");
      let allowedLoopbackOrigin: string | null = null;
      if (initiatorLoopback !== null) {
        if (agents.some((agent) => resolveEntryAllowedLoopback(agent) === initiatorLoopback)) {
          allowedLoopbackOrigin = initiatorLoopback;
        } else if (
          agents.length === 0 &&
          [...entries.values()].some(
            (personEntry) =>
              !personEntry.options.isAgent() &&
              canonicalLoopbackOrigin(safeGetUrl(personEntry.wc, personEntry.options.fallbackOriginUrl)) ===
                initiatorLoopback,
          )
        ) {
          allowedLoopbackOrigin = initiatorLoopback;
        }
      }
      // Wave 19: with no agent tab active, a worker of a page the person has open on a LAN origin
      // reaches that same origin's private address. While any agent tab is active this stays off.
      let allowedPrivateNetworkOrigin: string | null = null;
      if (agents.length === 0) {
        const initiatorLan = resolveSubrequestInitiatorOrigin(details, "", canonicalPrivateNetworkOrigin);
        if (
          initiatorLan !== null &&
          [...entries.values()].some(
            (personEntry) =>
              !personEntry.options.isAgent() &&
              canonicalPrivateNetworkOrigin(safeGetUrl(personEntry.wc, personEntry.options.fallbackOriginUrl)) ===
                initiatorLan,
          )
        ) {
          allowedPrivateNetworkOrigin = initiatorLan;
        }
      }
      const prevHopUrl = redirectFrom.get(details.id);
      const workerDetails: AgentWebRequestDetails = {
        ...details,
        // Worker requests are never a tab's initial blank main-frame navigation.
        resourceType: details.resourceType === "mainFrame" ? "other" : (details.resourceType ?? "other"),
      };
      void evaluateAgentWebRequest(workerDetails, {
        allowLoopback: allowedLoopbackOrigin !== null,
        allowedLoopbackOrigin,
        currentUrl: "",
        prevHopUrl,
        isExplicitMainFrameNav: false,
        allowedPrivateNetworkOrigin,
        lookup: refOptions?.lookup ?? sessionLookup,
        failClosedOnDnsError: refOptions?.failClosedOnDnsError ?? true,
      })
        .then((checked) => {
          // The LAN exception holds only while no agent tab is active: an agent that became active during
          // the DNS check ends it before the request is admitted.
          const verdict: AgentEgressVerdict =
            checked.allowed && allowedPrivateNetworkOrigin !== null && activeAgentEntries().length > 0
              ? { allowed: false, reason: "An agent tab became active while this worker request was checked." }
              : checked;
          if (verdict.allowed) {
            respond({});
          } else {
            redirectFrom.delete(details.id);
            refOptions?.onBlocked?.(details.url, verdict.reason);
            respond({ cancel: true });
          }
        })
        .catch(() => {
          redirectFrom.delete(details.id);
          refOptions?.onBlocked?.(details.url, "Egress policy evaluation failed.");
          respond({ cancel: true });
        });
      return;
    }

    const entry = entries.get(wcId);
    if (!entry || !entry.options.isAgent()) {
      respond({});
      return;
    }
    const isDocument = details.resourceType === "mainFrame" || details.resourceType === "subFrame";
    noteAgentHold(dispatcher, entry, isDocument ? details.url : undefined);

    const prevHopUrl = redirectFrom.get(details.id);
    const currentUrl = safeGetUrl(entry.wc, entry.options.fallbackOriginUrl);
    const allowedLoopbackOrigin = resolveEntryAllowedLoopback(entry);

    void evaluateAgentWebRequest(details, {
      ...(entry.options.allowLoopback !== undefined ? { allowLoopback: entry.options.allowLoopback } : {}),
      allowedLoopbackOrigin,
      currentUrl,
      prevHopUrl,
      isExplicitMainFrameNav: entry.options.isExplicitAgentNav?.(details.url) === true,
      lookup: entry.options.lookup ?? sessionLookup,
      failClosedOnDnsError: entry.options.failClosedOnDnsError ?? true,
    })
      .then((verdict) => {
        if (verdict.allowed) {
          respond({});
        } else {
          redirectFrom.delete(details.id);
          entry.options.onBlocked?.(details.url, verdict.reason);
          respond({ cancel: true });
        }
      })
      .catch(() => {
        redirectFrom.delete(details.id);
        entry.options.onBlocked?.(details.url, "Egress policy evaluation failed.");
        respond({ cancel: true });
      });
  };
  webRequest.onBeforeRequest(checkRequest);

  return dispatcher;
}

/**
 * Puts a gate on every page this session loads, before any guest attaches. Electron keeps one onBeforeRequest listener per
 * session, so the gate shares the egress dispatcher's and runs after its checks.
 */
export function setSessionPageGate(session: GuardableSession, gate: SessionPageGate): void {
  if (typeof session.webRequest?.onBeforeRequest !== "function") throw new Error("this browser session has no request listener");
  ensureSessionDispatcher(session, session.webRequest).pageGate = gate;
}

/**
 * Installs full Electron egress protection on a guest or popup WebContents while agent-owned:
 * 1. Synchronous `will-redirect` / `will-navigate` guards with same-origin loopback gating.
 * 2. Session-level `webRequest.onBeforeRequest` + `onBeforeRedirect` scoped strictly by `webContentsId`,
 *    enforcing async DNS resolution (fail-closed) and same-origin loopback on all mainFrame/subFrame/
 *    XHR/fetch/image/script/WebSocket requests and redirects without affecting non-agent user tabs.
 */
export function attachAgentEgressGuard(
  wc: GuardableWebContents,
  options: AttachAgentEgressGuardOptions,
): () => void {
  const resolveAllowedLoopback = (): string | null => {
    if (options.allowLoopback === false) return null;
    if (options.getAllowedLoopbackOrigin) return options.getAllowedLoopbackOrigin();
    return canonicalLoopbackOrigin(safeGetUrl(wc, options.fallbackOriginUrl));
  };

  const handleRedirect = (event: { preventDefault(): void }, targetUrl: string): void => {
    if (!options.isAgent()) return;
    const currentUrl = safeGetUrl(wc, options.fallbackOriginUrl);
    const allowedOrigin = resolveAllowedLoopback();
    const effectiveLoopback =
      allowedOrigin !== null && canonicalLoopbackOrigin(currentUrl) === allowedOrigin ? allowedOrigin : null;
    const verdict = checkAgentEgressUrl(targetUrl, {
      allowLoopback: effectiveLoopback !== null,
      allowedLoopbackOrigin: effectiveLoopback,
    });
    if (!verdict.allowed) {
      event.preventDefault();
      options.onBlocked?.(targetUrl, verdict.reason);
    }
  };

  const handleNavigate = (event: { preventDefault(): void }, targetUrl: string): void => {
    if (!options.isAgent()) return;
    const currentUrl = safeGetUrl(wc, options.fallbackOriginUrl);
    const allowedOrigin = resolveAllowedLoopback();
    const isInitialBlank = currentUrl === "" || currentUrl === "about:blank";
    const effectiveLoopback =
      allowedOrigin !== null &&
      (options.isExplicitAgentNav?.(targetUrl) === true ||
        isInitialBlank ||
        canonicalLoopbackOrigin(currentUrl) === allowedOrigin)
        ? allowedOrigin
        : null;
    const verdict = checkAgentEgressUrl(targetUrl, {
      allowLoopback: effectiveLoopback !== null,
      allowedLoopbackOrigin: effectiveLoopback,
    });
    if (!verdict.allowed) {
      event.preventDefault();
      options.onBlocked?.(targetUrl, verdict.reason);
    }
  };

  wc.on("will-redirect", handleRedirect);
  wc.on("will-navigate", handleNavigate);

  let registeredDispatcher: SessionEgressDispatcher | undefined;
  let registeredEntry: SessionGuardEntry | undefined;
  const wcId = typeof wc.id === "number" ? wc.id : undefined;
  if (wcId !== undefined) {
    try {
      const session = wc.isDestroyed?.() === true ? undefined : wc.session;
      const webRequest = session?.webRequest;
      if (session && webRequest && typeof webRequest.onBeforeRequest === "function") {
        registeredDispatcher = ensureSessionDispatcher(session, webRequest);
        registeredEntry = { wc, options, heldByAgent: false };
        registeredDispatcher.entries.set(wcId, registeredEntry);
        if (options.isAgent()) noteAgentHold(registeredDispatcher, registeredEntry);
      }
    } catch {
      // Ignore destroyed WebContents when reading wc.session.
    }
  }

  let disposed = false;
  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    if (wcId !== undefined && registeredDispatcher && registeredDispatcher.entries.get(wcId) === registeredEntry) {
      registeredDispatcher.entries.delete(wcId);
      if (registeredEntry?.heldByAgent === true) registeredDispatcher.agentLeftAt = Date.now();
    }
    try {
      wc.off?.("will-redirect", handleRedirect as never);
      wc.off?.("will-navigate", handleNavigate as never);
      wc.off?.("destroyed", dispose as never);
    } catch {
      // Ignore listener detach errors on already-destroyed WebContents.
    }
  };

  if (typeof wc.once === "function") {
    try {
      wc.once("destroyed", dispose);
    } catch {
      // Ignore already-destroyed WebContents.
    }
  }
  return dispose;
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

export function checkAgentUrlDns(
  normalizedUrl: string,
  options?: AgentEgressOptions,
): Promise<AutomationRefusal | null> {
  return checkAgentEgressUrlWithDns(normalizedUrl, options).then((verdict) =>
    verdict.allowed ? null : refusal("params_not_allowed", verdict.reason),
  );
}

/** Manages per-WebContents egress guards for TabLife with idempotent install and clean disposal. */
export function createWebContentsEgressRegistry(config: {
  readonly isAgentWebContents: (webContentsId: number) => boolean;
  readonly getAllowedLoopbackOrigin: (webContentsId: number, wc: GuardableWebContents) => string | null;
  readonly isExplicitAgentNav: (webContentsId: number, targetUrl: string) => boolean;
  readonly egress?: Pick<AgentEgressOptions, "lookup" | "failClosedOnDnsError"> | undefined;
  readonly onBlocked: (webContentsId: number, url: string, reason: string) => void;
}) {
  const guards = new Map<number, () => void>();
  const dispose = (webContentsId: number): void => {
    guards.get(webContentsId)?.();
    guards.delete(webContentsId);
  };
  const install = (wc: GuardableWebContents): void => {
    const id = wc.id;
    if (typeof id !== "number") return;
    dispose(id);
    guards.set(
      id,
      attachAgentEgressGuard(wc, {
        isAgent: () => config.isAgentWebContents(id),
        getAllowedLoopbackOrigin: () => config.getAllowedLoopbackOrigin(id, wc),
        isExplicitAgentNav: (url) => config.isExplicitAgentNav(id, url),
        ...(config.egress?.lookup ? { lookup: config.egress.lookup } : {}),
        failClosedOnDnsError: config.egress?.failClosedOnDnsError ?? true,
        onBlocked: (url, reason) => config.onBlocked(id, url, reason),
      }),
    );
  };
  return {
    has: (webContentsId: number): boolean => guards.has(webContentsId),
    install,
    dispose,
  };
}
