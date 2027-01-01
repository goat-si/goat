// The end of a takeover the person had asked for.
import type { AgentTab } from "./AutomationAgentTab.ts";
import type { AutomationCollabGuards } from "./AutomationCollabGuards.ts";
import type { stateEvent } from "./AutomationAgentTabLookups.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";

export function createHandBack(deps: {
  readonly agentTabs: ReadonlyMap<string, AgentTab>;
  readonly state: (runtimeTabId: string) => DesktopPreviewTabState | null;
  readonly collabGuards: AutomationCollabGuards;
  readonly emit: (...args: Parameters<typeof stateEvent>) => void;
}) {
  return {
    /**
     * handedBack: the person gave the tab back, so it is the agent's again after a fresh look. Without it the app ended the
     * takeover (a closed request, a stopped run, a page that went away) while the person may still use the page, and the agent has
     * to claim the tab.
     */
    takeoverChanged(runtimeTabId: string, active: boolean, handedBack = false): void {
      if (active || !handedBack) return;
      const tab = deps.agentTabs.get(runtimeTabId);
      const state = deps.state(runtimeTabId);
      if (!tab || tab.closed || state === null || state.controller === "human") return;
      if (tab.controller !== "human" || tab.remoteHumanTakeover === true) return;
      tab.incidentalHumanGesture = false;
      tab.controller = "agent";
      tab.surfaceGeneration += 1;
      deps.collabGuards.markNeedsFreshObserve(runtimeTabId);
      deps.emit(runtimeTabId, tab, state, "returned");
    },
  };
}
