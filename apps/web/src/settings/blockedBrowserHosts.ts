// Track 6A-2: editing Settings > Computer use > Blocked browser hosts. The rule matches v1 normalizeBlockedBrowserHost
// (packages/v1/contracts/src/blockedBrowserHosts.ts) and the host's crates/goat2-contracts/src/blocked_browser_hosts.rs: a
// bare host with an optional port, no scheme, path, user info, query or fragment, kept as its WHATWG hostname without a
// trailing dot. The host checks every entry again and refuses a list it cannot keep whole.

export function normalizeBlockedBrowserHost(value: string): string | null {
  const input = value.trim();
  if (!input || /[\s/@?#\\]/u.test(input)) return null;
  const shape = input.startsWith("[") ? /^\[[\da-f:.]+\](?::\d+)?$/iu : /^[^:]+(?::\d+)?$/u;
  if (!shape.test(input)) return null;
  try {
    return new URL(`http://${input}/`).hostname.replace(/\.$/u, "") || null;
  } catch {
    return null;
  }
}

/** The list with the host added (unchanged when it is already listed), or null when the input is not a host. */
export function addBlockedBrowserHost(hosts: readonly string[], input: string): readonly string[] | null {
  const host = normalizeBlockedBrowserHost(input);
  if (host === null) return null;
  return hosts.includes(host) ? hosts : [...hosts, host];
}

export const removeBlockedBrowserHost = (hosts: readonly string[], host: string): string[] =>
  hosts.filter((entry) => entry !== host);
