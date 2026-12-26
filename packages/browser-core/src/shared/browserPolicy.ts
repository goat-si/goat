// Track 6A-2: the person's agent browser policy, as the host sends it (crates/goat2-contracts ScreenBrowserPolicy).
// The relay installs it from every screen_tab_request and from each screen_browser_policy push; the agent egress guard
// (egressGuard.ts) reads it on every request an agent page makes, so a change applies to open pages at once. Matching
// follows crates/goat2-contracts/src/blocked_browser_hosts.rs: a listed name blocks itself and its subdomains, an IP
// literal only itself, ports never matter, blob: URLs by their origin. An entry ":<port>" comes from the host alone, while
// its Vault fence is on. It blocks that port on every host name, and only GOAT listens there.

/** Where captures hide passwords and secrets (crates/goat2-contracts browser_capture_redaction.rs). */
export type CaptureRedactionMode = "all" | "skip-localhost" | "off";
const CAPTURE_REDACTION_MODES: readonly unknown[] = ["all", "skip-localhost", "off"] satisfies CaptureRedactionMode[];

export interface AgentBrowserPolicy {
  readonly generation: number;
  readonly agentAccess: boolean;
  readonly blockedBrowserHosts: readonly string[];
  /** "all" until a host that knows the setting says otherwise. */
  readonly captureRedaction: CaptureRedactionMode;
}

// The person's 256 and GOAT's own ports.
const MAX_HOSTS = 256 + 16;
const POLICY_KEYS = new Set(["generation", "agentAccess", "blockedBrowserHosts", "captureRedaction"]);

let installed: AgentBrowserPolicy = { generation: 0, agentAccess: true, blockedBrowserHosts: [], captureRedaction: "all" };
let floor = -1;

function isPortEntry(entry: string): boolean {
  return /^:[1-9]\d{0,4}$/u.test(entry) && Number(entry.slice(1)) <= 65535;
}

function canonicalHost(entry: string): string | null {
  if (entry.length === 0 || entry.length > 255) return null;
  if (isPortEntry(entry)) return entry;
  try {
    const host = new URL(`http://${entry}/`).hostname.replace(/\.+$/u, "");
    return host === entry ? host : null;
  } catch {
    return null;
  }
}

/** The policy in a frame, or null when anything about it is off (the caller refuses; the installed one stays). */
export function parseAgentBrowserPolicy(value: unknown): AgentBrowserPolicy | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  if (Object.keys(record).some((key) => !POLICY_KEYS.has(key))) return null;
  const { generation, agentAccess, blockedBrowserHosts, captureRedaction = "all" } = record;
  if (!Number.isSafeInteger(generation) || (generation as number) < 0) return null;
  if (typeof agentAccess !== "boolean" || !Array.isArray(blockedBrowserHosts)) return null;
  if (blockedBrowserHosts.length > MAX_HOSTS || !CAPTURE_REDACTION_MODES.includes(captureRedaction)) return null;
  const hosts: string[] = [];
  for (const entry of blockedBrowserHosts) {
    if (typeof entry !== "string" || canonicalHost(entry) === null) return null;
    hosts.push(entry);
  }
  return { generation: generation as number, agentAccess, blockedBrowserHosts: hosts, captureRedaction: captureRedaction as CaptureRedactionMode };
}

/** Installs a policy unless a newer generation is already installed; returns whether it is now the installed one. */
export function installAgentBrowserPolicy(policy: AgentBrowserPolicy): boolean {
  if (policy.generation < floor) return false;
  floor = policy.generation;
  const changed = policy.captureRedaction !== installed.captureRedaction;
  installed = policy;
  if (changed) for (const listener of [...captureRedactionListeners]) listener();
  return true;
}

const captureRedactionListeners = new Set<() => void>();

/** Runs in the same turn as an install that changes captureRedaction. Returns the way to stop. */
export function onCaptureRedactionChanged(listener: () => void): () => void {
  captureRedactionListeners.add(listener);
  return () => void captureRedactionListeners.delete(listener);
}

/** A new host attachment: its generations start again. The installed policy stays until the host sends one. */
export function resetAgentBrowserPolicyFloor(): void {
  floor = -1;
}

export function agentBrowserPolicy(): AgentBrowserPolicy {
  return installed;
}

function isIpEntry(entry: string): boolean {
  return entry.startsWith("[") || /^\d+(?:\.\d+){3}$/u.test(entry);
}

export function isBlockedBrowserHost(hostname: string, hosts: readonly string[]): boolean {
  const host = hostname.toLowerCase().replace(/\.+$/u, "");
  if (!host) return false;
  return hosts.some((entry) => host === entry || (!isIpEntry(entry) && host.endsWith(`.${entry}`)));
}

const DEFAULT_PORTS: Readonly<Record<string, string>> = { "http:": "80", "ws:": "80", "https:": "443", "wss:": "443" };

function isBlockedPort(url: URL, hosts: readonly string[]): boolean {
  const port = url.port === "" ? DEFAULT_PORTS[url.protocol] : url.port;
  return port !== undefined && hosts.includes(`:${port}`);
}

/** Whether a URL is blocked by the hosts; an unparseable URL counts as blocked while any host is listed. */
export function isBlockedBrowserUrl(rawUrl: string, hosts: readonly string[]): boolean {
  if (hosts.length === 0) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol === "blob:") return isBlockedBrowserUrl(parsed.pathname, hosts);
    if (parsed.hostname === "") return false;
    return isBlockedPort(parsed, hosts) || isBlockedBrowserHost(parsed.hostname, hosts);
  } catch {
    return true;
  }
}

/**
 * Whether an origin or URL is an http(s) page on this computer: exactly localhost, 127.0.0.1 or [::1], or a name under
 * .localhost. Same rule as is_loopback_origin in browser_capture_redaction.rs: the parsed host decides.
 */
export function isLoopbackOrigin(origin: string): boolean {
  let url: URL;
  try {
    url = new URL(origin);
  } catch {
    return false;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return false;
  const host = url.hostname;
  return host === "localhost" || host === "127.0.0.1" || host === "[::1]" || (host.endsWith(".localhost") && host.length > ".localhost".length);
}

/** Why the installed policy refuses an agent request to this URL, or null. */
export function agentPolicyRefusal(rawUrl: string, policy: AgentBrowserPolicy = agentBrowserPolicy()): string | null {
  if (!policy.agentAccess) return "Agent browser access is turned off on this computer.";
  if (isBlockedBrowserUrl(rawUrl, policy.blockedBrowserHosts.filter((entry) => !isPortEntry(entry)))) {
    return "A person blocked this browser host for agents on this computer.";
  }
  if (isBlockedBrowserUrl(rawUrl, policy.blockedBrowserHosts)) {
    return "This port belongs to GOAT, and agents cannot open it while the Vault fence is on.";
  }
  return null;
}

