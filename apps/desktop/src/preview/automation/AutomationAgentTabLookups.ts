// What the rest of the desktop browser asks the agent tab registry about one tab.
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { toAutomationNavState, type AgentTabRef, type AutomationEvent, type SurfaceResetReason } from "./AutomationPort.ts";
import { canonicalLoopbackOrigin } from "./egressGuard.ts";

/** How a request names an agent tab. */
export const refOf = (runtimeTabId: string, tab: Pick<AgentTab, "threadKey" | "generation">): AgentTabRef => ({ threadId: tab.threadKey, tabId: runtimeTabId, generation: tab.generation });
/** What an agent tab's state event says. */
export const stateEvent = (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState | null, reset?: SurfaceResetReason, ownerReport = true) => {
  const nav = state ? toAutomationNavState(state.navStatus, state) : { phase: "idle" as const, canGoBack: false, canGoForward: false };
  return {
    kind: "state",
    ref: refOf(runtimeTabId, tab),
    surfaceGeneration: tab.surfaceGeneration,
    controller: tab.controller,
    ...(ownerReport ? {} : { ownerReport: false }),
    nav,
    ...(reset ? { reset } : {}),
  } satisfies AutomationEvent;
};

export function createAgentTabLookups(agentTabs: ReadonlyMap<string, AgentTab>) {
  return {
    isAgentTab: (runtimeTabId: string): boolean => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed; },
    /** The agent, or a paired person through its live view, drives the tab and the person here does not own it. Popups are their own windows. */
    agentHoldsTab: (runtimeTabId: string): boolean => {
      const t = agentTabs.get(runtimeTabId);
      if (t === undefined || t.closed || t.isPopup === true) return false;
      return t.controller !== "human" || t.incidentalHumanGesture === true || t.remoteHumanTakeover === true;
    },
    agentThreadKey: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.threadKey : null; },
    /** A tab the person opened and the agent claimed: it keeps the person's own habits. */
    isClaimedPersonTab: (runtimeTabId: string): boolean => agentTabs.get(runtimeTabId)?.claim !== undefined,
    /** For an agent's page helper, asked when it starts: whether the agent that held the tab then still does. Never, without a record. */
    holder: (runtimeTabId: string): (() => boolean) => { const t = agentTabs.get(runtimeTabId); return () => t !== undefined && agentTabs.get(runtimeTabId) === t; },
    authorizedLoopbackOrigin: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.authorizedLoopbackOrigin : null; },
    isExplicitAgentLoopbackNav: (runtimeTabId: string, targetUrl: string): boolean => { const t = agentTabs.get(runtimeTabId); return Boolean(t && !t.closed && t.inFlightAgentNavOrigin !== null && canonicalLoopbackOrigin(targetUrl) === t.inFlightAgentNavOrigin); },
  };
}
