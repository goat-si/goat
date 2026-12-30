// Sleep preserves the tab ref, but waking reloads the page and invalidates element refs.
// Only persistent guests can sleep because closing the last incognito guest erases its storage.
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { deadlineClock } from "./AutomationPort.ts";

export const AGENT_TAB_IDLE_MS = 90_000;
export const AGENT_TAB_WAKE_WAIT_MS = 15_000;
/** Time kept back from the cell's deadline so the step itself still runs after a wake. */
const WAKE_DEADLINE_MARGIN_MS = 500;

export interface AgentTabSleepDeps {
  readonly agentTabs: ReadonlyMap<string, AgentTab>;
  readonly now: () => number;
  readonly state: (runtimeTabId: string) => DesktopPreviewTabState | null;
  /** The registered partition the tab's guest runs in; undefined when this build cannot tell (then the tab stays awake). */
  readonly guestPartition?: (runtimeTabId: string) => string | null;
  readonly busy: (runtimeTabId: string) => boolean;
  readonly fenced: (runtimeTabId: string) => boolean;
  /** Asks the renderer to host the tab's guest again; false when the request was not sent (its deadline passed). */
  readonly wake?: (request: { readonly threadKey: string; readonly tabId: string; readonly deadlineAt?: number }) => boolean | void;
  readonly dropGuest: (runtimeTabId: string, tab: AgentTab) => void;
  readonly closeTab: (runtimeTabId: string, tab: AgentTab) => void;
}

const settled = (state: DesktopPreviewTabState | null): boolean =>
  state !== null && state.webContentsId !== null && (state.navStatus.kind === "Success" || state.navStatus.kind === "LoadFailed");

export function createAgentTabSleep(deps: AgentTabSleepDeps) {
  const waking = new Map<string, { readonly done: Promise<void>; readonly resolve: () => void; stale: boolean }>();
  const send = (tab: AgentTab, deadlineAt: number | undefined): boolean =>
    deps.wake?.({ threadKey: tab.threadKey, tabId: tab.tabId, ...(deadlineAt === undefined ? {} : { deadlineAt }) }) !== false;
  const persistent = (runtimeTabId: string): boolean => {
    const partition = deps.guestPartition?.(runtimeTabId);
    return typeof partition === "string" && partition.startsWith("persist:");
  };
  return {
    keepAwake(runtimeTabId: string): boolean {
      const tab = deps.agentTabs.get(runtimeTabId);
      if (tab === undefined || tab.closed) return false;
      const lastStep = Math.max(tab.lastTouchAt ?? 0, tab.lastEffectAt ?? 0);
      return (tab.stepsInFlight ?? 0) > 0 || tab.webContentsId === null || deps.busy(runtimeTabId) ||
        deps.now() - lastStep < AGENT_TAB_IDLE_MS || tab.controller !== "agent" || tab.remoteHumanTakeover === true ||
        tab.emulation != null || tab.routes != null || deps.fenced(runtimeTabId) || !persistent(runtimeTabId);
    },
    noteSleeping(runtimeTabId: string): void {
      const tab = deps.agentTabs.get(runtimeTabId);
      const state = deps.state(runtimeTabId);
      if (tab === undefined || tab.closed || state === null) return;
      tab.asleep = { state: { ...state, webContentsId: null }, partition: deps.guestPartition?.(runtimeTabId) ?? null };
      deps.dropGuest(runtimeTabId, tab);
      tab.webContentsId = null;
    },
    /** After each state event: the woken guest's page, once settled in the partition the tab slept in, ends the sleep. */
    afterState(runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState): void {
      if (!tab.asleep || state.webContentsId === null) return;
      if ((deps.guestPartition?.(runtimeTabId) ?? null) !== tab.asleep.partition) {
        deps.closeTab(runtimeTabId, tab);
        return;
      }
      if (!settled(state)) return;
      tab.asleep = undefined;
      waking.get(runtimeTabId)?.resolve();
    },
    async wake(runtimeTabId: string, deadlineAt?: number): Promise<void> {
      const tab = deps.agentTabs.get(runtimeTabId);
      if (tab === undefined || tab.closed || !tab.asleep) return;
      tab.lastTouchAt = deps.now(); // the agent is back on this tab
      const left = Math.min(AGENT_TAB_WAKE_WAIT_MS, deadlineAt === undefined ? AGENT_TAB_WAKE_WAIT_MS : Math.floor(deadlineAt - deadlineClock()) - WAKE_DEADLINE_MARGIN_MS);
      if (left <= 0) return;
      let entry = waking.get(runtimeTabId);
      if (entry === undefined) {
        let resolve!: () => void;
        const done = new Promise<void>((r) => (resolve = r));
        const current = { done, resolve, stale: false };
        entry = current;
        waking.set(runtimeTabId, current);
        void done.then(() => { if (waking.get(runtimeTabId) === current) waking.delete(runtimeTabId); });
        if (!send(tab, deadlineAt)) {
          current.resolve();
          return;
        }
      } else if (entry.stale) {
        // An earlier waiter gave up: the renderer may have dropped that request. Ask again; everyone keeps waiting together.
        entry.stale = false;
        if (!send(tab, deadlineAt)) return;
      }
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timedOut = await Promise.race([entry.done.then(() => false), new Promise<boolean>((r) => (timer = setTimeout(() => r(true), left)))]);
      clearTimeout(timer);
      // Not back in time: the next step asks the renderer again; other steps keep waiting within their own deadlines.
      if (timedOut && waking.get(runtimeTabId) === entry) entry.stale = true;
    },
    forget(runtimeTabId: string): void {
      waking.get(runtimeTabId)?.resolve();
    },
    dispose(): void {
      for (const entry of [...waking.values()]) entry.resolve();
    },
  };
}
