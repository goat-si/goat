// What the rest of the desktop browser asks the agent tab registry about one tab.
import type { AgentTab } from "./AutomationAgentTab.ts";
import { canonicalLoopbackOrigin } from "./egressGuard.ts";

export function createAgentTabLookups(agentTabs: ReadonlyMap<string, AgentTab>) {
  return {
    isAgentTab: (runtimeTabId: string): boolean => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed; },
    agentThreadKey: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.threadKey : null; },
    /** A tab the person opened and the agent claimed: it keeps the person's own habits. */
    isClaimedPersonTab: (runtimeTabId: string): boolean => agentTabs.get(runtimeTabId)?.claim !== undefined,
    /** For an agent's page helper, asked when it starts: whether the agent that held the tab then still does. Never, without a record. */
    holder: (runtimeTabId: string): (() => boolean) => { const t = agentTabs.get(runtimeTabId); return () => t !== undefined && agentTabs.get(runtimeTabId) === t; },
    authorizedLoopbackOrigin: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.authorizedLoopbackOrigin : null; },
    isExplicitAgentLoopbackNav: (runtimeTabId: string, targetUrl: string): boolean => { const t = agentTabs.get(runtimeTabId); return Boolean(t && !t.closed && t.inFlightAgentNavOrigin !== null && canonicalLoopbackOrigin(targetUrl) === t.inFlightAgentNavOrigin); },
  };
}
