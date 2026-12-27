// Editing Settings > Computer use > Blocked browser hosts. The host checks every entry again and refuses a list it cannot
// keep whole (crates/goat2-contracts/src/blocked_browser_hosts.rs).
import { normalizeBlockedBrowserHost } from "@goat2/contracts";

/** The list with the host added (unchanged when it is already listed), or null when the input is not a host. */
export function addBlockedBrowserHost(hosts: readonly string[], input: string): readonly string[] | null {
  const host = normalizeBlockedBrowserHost(input);
  if (host === null) return null;
  return hosts.includes(host) ? hosts : [...hosts, host];
}

export const removeBlockedBrowserHost = (hosts: readonly string[], host: string): string[] =>
  hosts.filter((entry) => entry !== host);
