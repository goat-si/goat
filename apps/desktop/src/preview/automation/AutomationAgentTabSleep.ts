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
}

const settled = (state: DesktopPreviewTabState | null): boolean =>
  state !== null && state.webContentsId !== null && (state.navStatus.kind === "Success" || state.navStatus.kind === "LoadFailed");

export function createAgentTabSleep(deps: AgentTabSleepDeps) {
  const waking = new Map<string, { readonly done: Promise<void>; readonly resolve: () => void }>();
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
      tab.asleep = { state: { ...state, webContentsId: null } };
      deps.dropGuest(runtimeTabId, tab);
      tab.webContentsId = null;
    },
    /** After each state event: a new guest of a sleeping tab ends the sleep; a settled page ends the wake wait. */
    afterState(runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState): void {
      if (tab.asleep && state.webContentsId !== null) tab.asleep = undefined;
      if (!tab.asleep && settled(state)) waking.get(runtimeTabId)?.resolve();
    },
    /** Wakes a sleeping agent tab and waits (bounded by the deadline) for its page; a no-op for an awake tab. */
    async wake(runtimeTabId: string, deadlineAt?: number): Promise<void> {
      const tab = deps.agentTabs.get(runtimeTabId);
      if (tab === undefined || tab.closed || !tab.asleep) return;
      const left = Math.min(AGENT_TAB_WAKE_WAIT_MS, deadlineAt === undefined ? AGENT_TAB_WAKE_WAIT_MS : Math.floor(deadlineAt - deadlineClock()) - WAKE_DEADLINE_MARGIN_MS);
      if (left <= 0) return;
      let entry = waking.get(runtimeTabId);
      if (entry === undefined) {
        let resolve!: () => void;
        const done = new Promise<void>((r) => (resolve = r));
        const current = { done, resolve };
        entry = current;
        waking.set(runtimeTabId, current);
        void done.then(() => { if (waking.get(runtimeTabId) === current) waking.delete(runtimeTabId); });
        if (deps.wake?.({ threadKey: tab.threadKey, tabId: tab.tabId, ...(deadlineAt === undefined ? {} : { deadlineAt }) }) === false) {
          current.resolve();
          return;
        }
      }
      let timer: ReturnType<typeof setTimeout> | undefined;
      await Promise.race([entry.done, new Promise<void>((r) => (timer = setTimeout(r, left)))]);
      clearTimeout(timer);
    },
    /** The tab closed for good (or the port went away): end any wait on it. */
    forget(runtimeTabId: string): void {
      waking.get(runtimeTabId)?.resolve();
    },
  };
}
