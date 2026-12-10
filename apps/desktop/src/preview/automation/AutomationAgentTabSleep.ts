// Idle agent tabs may sleep (PERF P4-E follow-up, docs/design/devlog/2026-12-10-perf-p0-04-iosurface-agent-tab-hibernation.md).
// The renderer's warm set hibernates a hidden, idle Browser tab (its guest is destroyed; URL, scroll, zoom and a redacted
// poster are kept) and wakes it when it is shown again. An agent tab used to stay awake until closed (up to
// MAX_AGENT_TABS live page processes). Now an agent tab sleeps like any other once the agent has left it, and the agent's
// next step wakes it: the agent keeps its tab record (same ref and generation) across the sleep, and the wake reloads the
// page like a navigation (a new surface generation, so earlier element references are not reused).
//
// What keeps an agent tab awake (keepAwake): a step or open in flight, a live CDP lease or held input, a step within the
// idle time, the person holding it (local or remote takeover), emulation or request routes set on its page, a secret-fill
// fence, or a guest in an ephemeral (incognito) partition, whose cookies and storage end with its last guest.
//
// Until the woken page has settled (loaded or failed) the tab stays asleep for the agent: every step on it is refused as
// retryable, so nothing acts on a blank or half-loaded document. A woken guest in another partition than the one the tab
// slept in (the default profile changed meanwhile) is closed instead: the agent never acts with another profile's session.
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { deadlineClock } from "./AutomationPort.ts";

/** An agent tab may sleep this long after the agent's last step (the renderer's idle time for any tab, browserWarmSet.ts). */
export const AGENT_TAB_IDLE_MS = 90_000;
/** How long a step waits for its sleeping tab's page before it goes on (it answers unavailable when the page is not back). */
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
  /** Drops what belonged to the destroyed guest (log collector, emulation, live control, collaboration guards). */
  readonly dropGuest: (runtimeTabId: string, tab: AgentTab) => void;
  /** Closes the tab for good (its woken guest runs in another partition than the one it slept in). */
  readonly closeTab: (runtimeTabId: string, tab: AgentTab) => void;
}

const settled = (state: DesktopPreviewTabState | null): boolean =>
  state !== null && state.webContentsId !== null && (state.navStatus.kind === "Success" || state.navStatus.kind === "LoadFailed");

export function createAgentTabSleep(deps: AgentTabSleepDeps) {
  /** One wake per tab, shared by every step waiting on it; stale: a waiter timed out, so the next step asks again. */
  const waking = new Map<string, { readonly done: Promise<void>; readonly resolve: () => void; stale: boolean }>();
  const send = (tab: AgentTab, deadlineAt: number | undefined): boolean =>
    deps.wake?.({ threadKey: tab.threadKey, tabId: tab.tabId, ...(deadlineAt === undefined ? {} : { deadlineAt }) }) !== false;
  const persistent = (runtimeTabId: string): boolean => {
    const partition = deps.guestPartition?.(runtimeTabId);
    return typeof partition === "string" && partition.startsWith("persist:");
  };
  return {
    /** Whether this agent tab must not sleep now (false for a tab that is not an open agent tab). */
    keepAwake(runtimeTabId: string): boolean {
      const tab = deps.agentTabs.get(runtimeTabId);
      if (tab === undefined || tab.closed) return false;
      const lastStep = Math.max(tab.lastTouchAt ?? 0, tab.lastEffectAt ?? 0);
      return (tab.stepsInFlight ?? 0) > 0 || tab.webContentsId === null || deps.busy(runtimeTabId) ||
        deps.now() - lastStep < AGENT_TAB_IDLE_MS || tab.controller !== "agent" || tab.remoteHumanTakeover === true ||
        tab.emulation != null || tab.routes != null || deps.fenced(runtimeTabId) || !persistent(runtimeTabId);
    },
    /** The tab's guest is about to close for idleness: keep the record, asleep, with its last state for list_tabs. */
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
    /** Wakes a sleeping agent tab and waits (bounded by the deadline) for its page; a no-op for an awake tab. */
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
    /** The tab closed for good (or the port went away): end any wait on it. */
    forget(runtimeTabId: string): void {
      waking.get(runtimeTabId)?.resolve();
    },
    /** App quit: every waiting step goes on (and is answered disconnected by its port). */
    dispose(): void {
      for (const entry of [...waking.values()]) entry.resolve();
    },
  };
}
