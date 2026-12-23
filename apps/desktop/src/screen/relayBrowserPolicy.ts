// Track 6A-2: what the desktop relay does when the host's agent browser policy changes. The egress guard already
// refuses every new request the policy forbids (browserPolicy.ts); this also closes agent tabs whose page the policy no
// longer allows (all of them when agent access is off), so a tab never stays on a blocked host with live connections.
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { agentPolicyRefusal, type AgentBrowserPolicy } from "../preview/automation/browserPolicy.ts";

/** Closes the disallowed agent tabs of these ports; returns how many it closed. Never throws. */
export async function closeDisallowedAgentTabs(
  ports: Iterable<AutomationPort>,
  policy: AgentBrowserPolicy,
  log?: (message: string) => void,
): Promise<number> {
  let closed = 0;
  for (const port of ports) {
    try {
      const listed = await port.listTabs();
      if (!("tabs" in listed)) continue;
      for (const tab of listed.tabs) {
        if (agentPolicyRefusal(tab.url, policy) === null) continue;
        const selected = await port.selectTab({ tabId: tab.tabId });
        if (!("tabRef" in selected)) continue;
        // The person opened this one: the agent loses it and the page stays.
        if (tab.openedBy === "person" && port.releasePersonTab) {
          port.releasePersonTab(selected.tabRef);
          continue;
        }
        const receipt = await port.closeAgentTab(`browser-policy-${policy.generation}-${tab.tabId}`, selected.tabRef);
        if (receipt.kind === "dispatched") closed += 1;
      }
    } catch {
      log?.("screen relay: closing agent tabs after a browser policy change failed for one thread");
    }
  }
  return closed;
}

