import { refusal, type AutomationRefusal } from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import type { AutomationCollabGuards } from "./AutomationCollabGuards.ts";
import type { stateEvent } from "./AutomationAgentTabLookups.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";

export const COBROWSING_DECAY_ACTION_MS = 10_000;
export const COBROWSING_DECAY_TYPING_MS = 20_000;
export const COBROWSING_DECAY_SCROLL_COPY_MS = 3_000;
export const COBROWSING_DECAY_HOLD_MS = 60_000;

const MODIFIER_KEYS = new Set([
  "shift", "shiftleft", "shiftright", "control", "controlleft", "controlright", "ctrl",
  "alt", "altleft", "altright", "altgraph", "meta", "metaleft", "metaright",
  "os", "super", "hyper", "capslock", "numlock", "scrolllock", "fn", "fnlock",
]);

export function isModifierOnlyKey(key: string): boolean {
  if (key.length === 0) return true;
  if (key.trim().length === 0) return false;
  return MODIFIER_KEYS.has(key.trim().toLowerCase());
}

export function isCopyChord(key: string, modifiers: { readonly ctrlKey?: boolean; readonly metaKey?: boolean; readonly altKey?: boolean; readonly shiftKey?: boolean }): boolean {
  if (modifiers.altKey || modifiers.shiftKey) return false;
  if (!modifiers.ctrlKey && !modifiers.metaKey) return false;
  return key.toLowerCase() === "c";
}

export function isInternalObserve(options?: { readonly internal?: boolean }): boolean {
  return options?.internal === true;
}

export function releaseAndReclaimTab<T extends Pick<AgentTab, "controller">>(
  tabs: AutomationTabSource,
  agentTabs: ReadonlyMap<string, T>,
  reclaim: (runtimeTabId: string, tab: T, state: DesktopPreviewTabState) => void,
  tabId: string,
  tab: T,
  wasRemote: boolean,
): void {
  let state = tabs.state(tabId);
  if (!wasRemote && (tab.controller === "human" || state?.controller === "human")) {
    tabs.yieldTab?.(tabId);
    state = tabs.state(tabId);
  }
  if ((wasRemote || tab.controller === "human") && state && agentTabs.get(tabId) === tab) {
    reclaim(tabId, tab, state);
  }
}

export function personControlsTab(tabs: AutomationTabSource, id: string, state: DesktopPreviewTabState | null, tab?: Pick<AgentTab, "remoteHumanTakeover">): boolean {
  return state?.controller === "human" || tab?.remoteHumanTakeover === true || tabs.isExplicitHumanTakeover?.(id) === true;
}

export function controlRefusal(tabs: AutomationTabSource, id: string, state: DesktopPreviewTabState | null, tab: AgentTab, allowHumanOwner = false, allowInternalRead = false): AutomationRefusal | null {
  if (allowInternalRead) return null;
  if (personControlsTab(tabs, id, state) || (tab.remoteHumanTakeover && !allowHumanOwner)) {
    return refusal("user_in_control", "The person has control of this tab.");
  }
  if (tab.controller === "agent" || (allowHumanOwner && tab.remoteHumanTakeover)) return null;
  // A live viewer without the remote lease must still yield to the desktop.
  return allowHumanOwner
    ? refusal("user_in_control", "The desktop has control of this tab.")
    : refusal("not_in_control", "Claim the released tab before using it.");
}

export function createHandBack(deps: {
  readonly agentTabs: ReadonlyMap<string, AgentTab>;
  readonly tabs: AutomationTabSource;
  readonly collabGuards: AutomationCollabGuards;
  readonly emit: (...args: Parameters<typeof stateEvent>) => void;
}) {
  const reclaim = (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState, options?: { readonly scrollOnly?: boolean }) => {
    if (tab.controller !== "human" || personControlsTab(deps.tabs, runtimeTabId, state, tab)) return;
    tab.incidentalHumanGesture = false;
    tab.controller = "agent";
    if (options?.scrollOnly === true) {
      deps.collabGuards.markScrollOnlyReturn?.(runtimeTabId);
    } else {
      tab.surfaceGeneration += 1;
      deps.collabGuards.markNeedsFreshObserve(runtimeTabId);
    }
    deps.emit(runtimeTabId, tab, state, "returned");
  };
  return {
    reclaim,
    finishIncidentalReturn(runtimeTabId: string, tab: AgentTab): void {
      if (deps.tabs.isHumanEpisodeScrollOnly?.(runtimeTabId) === true) {
        deps.collabGuards.markScrollOnlyReturn?.(runtimeTabId);
      } else {
        tab.surfaceGeneration += 1;
        deps.collabGuards.markNeedsFreshObserve(runtimeTabId);
      }
    },
    /**
     * handedBack: the person gave the tab back, so it is the agent's again after a fresh look. Without it the app ended the
     * takeover (a closed request, a stopped run, a page that went away) while the person may still use the page, and the agent has
     * to claim the tab.
     */
    takeoverChanged(runtimeTabId: string, active: boolean, handedBack = false): void {
      if (active || !handedBack) return;
      const tab = deps.agentTabs.get(runtimeTabId);
      const state = deps.tabs.state(runtimeTabId);
      if (tab && !tab.closed && state) reclaim(runtimeTabId, tab, state);
    },
    /** Immediately yields human control across every tab of `threadKey` (e.g., on user chat send). */
    yieldThread(threadKey: string): void {
      for (const [runtimeTabId, tab] of deps.agentTabs) {
        if (tab.threadKey !== threadKey || tab.closed) continue;
        const state = deps.tabs.state(runtimeTabId);
        if (state && tab.controller === "human") {
          reclaim(runtimeTabId, tab, state);
        }
      }
    },
  };
}
