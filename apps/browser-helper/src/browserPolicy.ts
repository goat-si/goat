// Track 6A-2: the person's agent browser policy, as the host sends it (crates/goat2-contracts ScreenBrowserPolicy) on
// every tab_request and with set_policy whenever it changes. egressPolicy.ts reads it on every navigation, subrequest,
// route interception and SOCKS5 connection, so a change applies to open pages at once. Matching follows
// crates/goat2-contracts/src/blocked_browser_hosts.rs (the desktop's twin is
// apps/desktop/src/preview/automation/browserPolicy.ts): a listed name blocks itself and its subdomains, an IP literal
// only itself, ports never matter, blob: URLs by their origin. One helper process serves one host start, so the
// generation floor never resets.

export interface AgentBrowserPolicy {
  readonly generation: number;
  readonly agentAccess: boolean;
  readonly blockedBrowserHosts: readonly string[];
}

const MAX_HOSTS = 256;
const POLICY_KEYS = new Set(["generation", "agentAccess", "blockedBrowserHosts"]);

let installed: AgentBrowserPolicy = { generation: 0, agentAccess: true, blockedBrowserHosts: [] };
let floor = -1;

function canonicalHost(entry: string): string | null {
  if (entry.length === 0 || entry.length > 255) return null;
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
  const { generation, agentAccess, blockedBrowserHosts } = record;
  if (!Number.isSafeInteger(generation) || (generation as number) < 0) return null;
  if (typeof agentAccess !== "boolean" || !Array.isArray(blockedBrowserHosts)) return null;
  if (blockedBrowserHosts.length > MAX_HOSTS) return null;
  const hosts: string[] = [];
  for (const entry of blockedBrowserHosts) {
    if (typeof entry !== "string" || canonicalHost(entry) === null) return null;
    hosts.push(entry);
  }
  return { generation: generation as number, agentAccess, blockedBrowserHosts: hosts };
}

/** Installs a policy unless a newer generation is already installed; returns whether it is now the installed one. */
export function installAgentBrowserPolicy(policy: AgentBrowserPolicy): boolean {
  if (policy.generation < floor) return false;
  floor = policy.generation;
  installed = policy;
  return true;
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

/** Whether a URL is blocked by the hosts; an unparseable URL counts as blocked while any host is listed. */
export function isBlockedBrowserUrl(rawUrl: string, hosts: readonly string[]): boolean {
  if (hosts.length === 0) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol === "blob:") return isBlockedBrowserUrl(parsed.pathname, hosts);
    return parsed.hostname !== "" && isBlockedBrowserHost(parsed.hostname, hosts);
  } catch {
    return true;
  }
}

/** Why the installed policy refuses an agent request to this URL, or null. */
export function agentPolicyRefusal(rawUrl: string, policy: AgentBrowserPolicy = installed): string | null {
  if (!policy.agentAccess) return "Agent browser access is turned off on this computer.";
  if (isBlockedBrowserUrl(rawUrl, policy.blockedBrowserHosts)) {
    return "A person blocked this browser host for agents on this computer.";
  }
  return null;
}

