import { openPanelTab } from "../rightPanel/openPanelTab.ts";
import { usePanelThreadId } from "../rightPanel/panelThreadContext.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useTimelineConversationLink, useTimelineThreadId } from "./threadContext.ts";

/** The agents panel may know a native subagent under a different key than the engine uses. */
export function useOpenNativeAgent(fallbackThreadId = ""): (subagentId: string, driver?: string, agentKey?: string) => void {
  const links = useTimelineConversationLink();
  const ownThreadId = useTimelineThreadId() ?? fallbackThreadId;
  const panelThreadId = usePanelThreadId(ownThreadId) ?? ownThreadId;
  return (subagentId, driver = "claudeAgent", agentKey) => {
    const matched = links?.subagents.find((entry) => entry.subagentId === subagentId && (!entry.driver || entry.driver === driver));
    const key = agentKey ?? matched?.key ?? `native:${ownThreadId}:${driver}:${subagentId}`;
    if (links?.onOpenAgentsPanel) {
      links.onOpenAgentsPanel(key);
      return;
    }
    const panelRef = rightPanelThreadRef(panelThreadId);
    // A native agent's transcript has a made-up thread id; its own agents are listed with the panel's thread.
    const sourceThreadId = panelThreadId === ownThreadId || ownThreadId.startsWith("native:") ? undefined : ownThreadId;
    openPanelTab(panelRef, (store) => store.openAgents(panelRef, key, sourceThreadId));
  };
}
