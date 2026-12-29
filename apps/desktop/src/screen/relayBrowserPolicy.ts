// The egress guard blocks new requests. Close disallowed agent tabs to end existing connections.
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { agentPolicyRefusal, type AgentBrowserPolicy } from "../preview/automation/browserPolicy.ts";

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
        if (port.releasePersonTab?.(selected.tabRef) === true) continue;
        const receipt = await port.closeAgentTab(`browser-policy-${policy.generation}-${tab.tabId}`, selected.tabRef);
        if (receipt.kind === "dispatched") closed += 1;
      }
    } catch {
      log?.("screen relay: closing agent tabs after a browser policy change failed for one thread");
    }
  }
  return closed;
}

