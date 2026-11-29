// The automation port implementation, slice I1 (lane P3-B; factory agreed with P3-S 2026-11-30): agent tabs, navigation,
// history, receipts and state events. One createAutomationPorts per desktop process owns the epoch, the receipt ledger
// and the agent tab registry; P3-S's authenticated channel calls portFor(threadKey) with the canonical scoped thread
// key "<environmentId>:<threadId>" it resolved itself, and gets a fresh AutomationPort per call. dispose() ends only
// that port's subscriptions; the ledger and the tabs survive, so a new port for the same thread reattaches them and an
// old channel's dispose never touches a newer port.
//
// An agent tab is a Browser tab of the thread's right panel: openAgentTab asks the renderer (AgentTabRenderer) to add
// it in the background and host its guest; the open settles when the tab's guest is attached. Closing the Browser
// surface (the person, or closeAgentTab) closes the tab: a state event with reset "closed".
// Not in I1 (refused method_not_allowed until their slices): cdp (I2), observe / logs (I3), capture / fillSecret /
// requestHandoff (I4).
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { normalizePreviewUrl } from "../previewUrl.ts";
import {
  AUTOMATION_PORT_VERSION,
  createBoundedQueue,
  createReceiptLedger,
  newAutomationEpoch,
  refusal,
  toAutomationNavState,
  type AgentTabRef,
  type AutomationController,
  type AutomationEvent,
  type AutomationPort,
  type AutomationReceipt,
  type AutomationRefusal,
  type SurfaceResetReason,
} from "./AutomationPort.ts";

/** Main -> renderer: open or close a thread's agent Browser tab (preview:agent-tab). */
export interface AgentTabRenderer {
  open(request: { readonly threadKey: string; readonly tabId: string; readonly url: string }): void;
  close(request: { readonly threadKey: string; readonly tabId: string }): void;
}

/** The Manager surface I1 needs (runtime tab ids). */
export interface AutomationTabSource {
  state(runtimeTabId: string): DesktopPreviewTabState | null;
  subscribe(listener: (runtimeTabId: string, state: DesktopPreviewTabState) => void): () => void;
  navigate(runtimeTabId: string, url: string): Promise<void>;
  goBack(runtimeTabId: string): Promise<void>;
  goForward(runtimeTabId: string): Promise<void>;
}

/** The scoped thread key's parts, or null (the same split as the web's parseScopedThreadKey). */
export function parseThreadKey(threadKey: string): { readonly environmentId: string; readonly threadId: string } | null {
  const at = threadKey.indexOf(":");
  if (at <= 0 || at >= threadKey.length - 1) return null;
  return { environmentId: threadKey.slice(0, at), threadId: threadKey.slice(at + 1) };
}

/** The desktop tab id the web gives a thread's Browser tab (v1 previewRuntimeTabId with no server epoch). */
export function runtimeTabIdFor(threadKey: string, tabId: string): string | null {
  const parsed = parseThreadKey(threadKey);
  return parsed ? JSON.stringify([parsed.environmentId, parsed.threadId, null, tabId]) : null;
}

/** Agent tabs per thread and per desktop process (review P2 on ba281b4: each one starts a page process at once). */
export const MAX_AGENT_TABS_PER_THREAD = 6;
export const MAX_AGENT_TABS = 24;

interface AgentTab {
  readonly threadKey: string;
  readonly tabId: string;
  /** The renderer created the desktop tab (any state seen). */
  seen: boolean;
  generation: number;
  surfaceGeneration: number;
  controller: AutomationController;
  webContentsId: number | null;
  url: string | null;
  closed: boolean;
}

export type AutomationPorts = ReturnType<typeof createAutomationPorts>;

export function createAutomationPorts(deps: {
  readonly tabs: AutomationTabSource;
  readonly renderer: AgentTabRenderer;
  readonly epoch?: string;
  readonly newTabId?: () => string;
  readonly now?: () => number;
  /** How long openAgentTab waits for the guest before answering unknown (the open still settles when it attaches). */
  readonly openWaitMs?: number;
}) {
  const openWaitMs = deps.openWaitMs ?? 30_000;
  const epoch = deps.epoch ?? newAutomationEpoch();
  const now = deps.now ?? Date.now;
  const newTabId = deps.newTabId ?? (() => crypto.randomUUID());
  const ledger = createReceiptLedger(epoch);
  /** runtime tab id -> agent tab. */
  const agentTabs = new Map<string, AgentTab>();
  const listeners = new Set<(event: AutomationEvent, threadKey: string) => void>();
  /** Opens waiting for their guest: runtime tab id -> settle. */
  const pendingOpens = new Map<string, (tab: AgentTab) => void>();
  let destroyed = false;

  const refOf = (runtimeTabId: string, tab: AgentTab): AgentTabRef => ({ threadId: tab.threadKey, tabId: runtimeTabId, generation: tab.generation });
  const emit = (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState | null, reset?: SurfaceResetReason) => {
    const nav = state ? toAutomationNavState(state.navStatus, state) : { phase: "idle" as const, canGoBack: false, canGoForward: false };
    const event: AutomationEvent = {
      kind: "state",
      ref: refOf(runtimeTabId, tab),
      surfaceGeneration: tab.surfaceGeneration,
      controller: tab.controller,
      nav,
      ...(reset ? { reset } : {}),
    };
    for (const listener of [...listeners]) listener(event, tab.threadKey);
  };

  const offTabs = deps.tabs.subscribe((runtimeTabId, state) => {
    const tab = agentTabs.get(runtimeTabId);
    if (tab === undefined || tab.closed) return;
    tab.seen = true;
    // A closed tab is gone from the store; its last event is the closed one.
    if (deps.tabs.state(runtimeTabId) === null) {
      tab.closed = true;
      ledger.forThread(tab.threadKey).forgetTab(runtimeTabId);
      emit(runtimeTabId, tab, state, "closed");
      agentTabs.delete(runtimeTabId);
      const settle = pendingOpens.get(runtimeTabId);
      if (settle) {
        pendingOpens.delete(runtimeTabId);
        settle(tab);
      }
      return;
    }
    let reset: SurfaceResetReason | undefined;
    if (state.webContentsId !== null && state.webContentsId !== tab.webContentsId) {
      if (tab.webContentsId !== null) {
        tab.generation += 1;
        reset = "guest_replaced";
      } else reset = "opened";
      tab.webContentsId = state.webContentsId;
      tab.surfaceGeneration += 1;
    }
    const url = state.navStatus.kind === "Idle" ? null : state.navStatus.url;
    if (reset === undefined && url !== null && url !== tab.url && state.navStatus.kind === "Loading") {
      tab.surfaceGeneration += 1;
      reset = "navigated";
    }
    tab.url = url;
    emit(runtimeTabId, tab, state, reset);
    if (tab.webContentsId !== null) {
      const settle = pendingOpens.get(runtimeTabId);
      if (settle) {
        pendingOpens.delete(runtimeTabId);
        settle(tab);
      }
    }
  });

  const portFor = (threadKey: string): AutomationPort => {
    let disposed = false;
    const ends = new Set<() => void>();
    const threadLedger = () => ledger.forThread(threadKey);
    const live = (ref: AgentTabRef): { tab: AgentTab; state: DesktopPreviewTabState } | AutomationRefusal => {
      if (disposed || destroyed) return refusal("disconnected", "This automation port was disposed.");
      if (ref.threadId !== threadKey) return refusal("not_owner", `Tab ${ref.tabId} is not this thread's.`);
      const tab = agentTabs.get(ref.tabId);
      const state = deps.tabs.state(ref.tabId);
      if (tab === undefined || tab.threadKey !== threadKey) return refusal(tab ? "not_owner" : "tab_closed", `Tab ${ref.tabId} is not an open agent tab of this thread.`);
      if (tab.closed || state === null) return refusal("tab_closed", `Tab ${ref.tabId} is closed.`);
      if (tab.generation !== ref.generation) return refusal("stale_generation", `Tab ${ref.tabId} is at generation ${tab.generation}, not ${ref.generation}.`);
      if (tab.controller === "human") return refusal("user_in_control", "The person has control of this tab.");
      if (tab.controller !== "agent") return refusal("not_in_control", `Tab ${ref.tabId} is not under agent control.`);
      return { tab, state };
    };
    /** Reserve, run, settle: a throw after dispatch began answers unknown (it may have reached the page). */
    const effect = async (requestId: string, fingerprint: string, ref: AgentTabRef, run: () => Promise<void>): Promise<AutomationReceipt> => {
      const reservation = threadLedger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return reservation.receipt;
      try {
        await run();
        return threadLedger().settle(requestId, { kind: "dispatched", requestId, ref, at: now() });
      } catch {
        return threadLedger().settle(requestId, { kind: "unknown", requestId, ref, at: now(), reason: "lost_channel" });
      }
    };
    /** The URL as the tab will load it, or a refusal (nothing sent). */
    const checkUrl = (url: string): AutomationRefusal | null => {
      try {
        normalizePreviewUrl(url);
        return null;
      } catch {
        return refusal("params_not_allowed", "The URL is not one the browser opens.");
      }
    };
    const notYet = (what: string) => refusal("method_not_allowed", `${what} is not available on this desktop build yet.`);

    const port: AutomationPort = {
      version: AUTOMATION_PORT_VERSION,
      threadId: threadKey,
      epoch,
      async openAgentTab({ requestId, url }) {
        if (disposed || destroyed) return refusal("disconnected", "This automation port was disposed.");
        const badUrl = checkUrl(url);
        if (badUrl) return badUrl;
        const reservation = threadLedger().reserveOpen(requestId, url);
        if (reservation.kind === "refused") return reservation.receipt;
        if (reservation.kind === "unknown") return reservation.receipt;
        if (reservation.kind === "tab") return reservation.ref;
        // The cap applies to new opens only, after the id lookup, so a retry of an earlier open still answers its tab
        // (review P1 on c5db94a); the refusal is settled, so a retry of this id answers it too.
        const open = [...agentTabs.values()].filter((each) => !each.closed);
        if (open.filter((each) => each.threadKey === threadKey).length >= MAX_AGENT_TABS_PER_THREAD || open.length >= MAX_AGENT_TABS) {
          const refused = refusal("tab_limit", "Too many agent tabs are open; close one first.");
          threadLedger().settleOpen(requestId, refused);
          return refused;
        }
        const tabId = newTabId();
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId);
        if (runtimeTabId === null) {
          const refused = refusal("not_owner", "The thread key is not a scoped thread key.");
          threadLedger().settleOpen(requestId, refused);
          return refused;
        }
        const tab: AgentTab = { threadKey, tabId, seen: false, generation: 1, surfaceGeneration: 0, controller: "agent", webContentsId: null, url: null, closed: false };
        agentTabs.set(runtimeTabId, tab);
        const opened = new Promise<AgentTab>((resolve) => pendingOpens.set(runtimeTabId, resolve)).then((settled) => {
          const ref = refOf(runtimeTabId, settled);
          threadLedger().settleOpen(requestId, ref, !settled.closed);
          return settled;
        });
        deps.renderer.open({ threadKey, tabId, url });
        let timer: ReturnType<typeof setTimeout> | undefined;
        const waited = await Promise.race([
          opened,
          new Promise<null>((resolve) => (timer = setTimeout(() => resolve(null), openWaitMs))),
        ]);
        clearTimeout(timer);
        if (waited === null) {
          // The renderer never created the tab (no window, an older web build, still loading): forget it and settle the
          // open as not alive, so nothing leaks and a retry opens nothing (review P2 on ba281b4).
          if (!tab.seen) {
            tab.closed = true;
            agentTabs.delete(runtimeTabId);
            pendingOpens.delete(runtimeTabId);
            threadLedger().settleOpen(requestId, refOf(runtimeTabId, tab), false);
            return { kind: "unknown", requestId, reason: "not_in_ledger" };
          }
          // Created but not attached yet: unknown; the open still settles when it attaches (no second tab on a retry).
          return { kind: "unknown", requestId, reason: "lost_channel" };
        }
        const ref = refOf(runtimeTabId, waited);
        return waited.closed ? { kind: "unknown", requestId, ref, at: now(), reason: "not_in_ledger" } : ref;
      },
      async closeAgentTab(requestId, ref) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        return effect(requestId, `close|${ref.tabId}`, ref, async () => deps.renderer.close({ threadKey, tabId: checked.tab.tabId }));
      },
      async navigate(requestId, ref, url) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const badUrl = checkUrl(url);
        if (badUrl) return badUrl;
        return effect(requestId, `navigate|${ref.tabId}|${url}`, ref, () => deps.tabs.navigate(ref.tabId, url));
      },
      async history(requestId, ref, direction) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const can = direction === "back" ? checked.state.canGoBack : checked.state.canGoForward;
        if (!can) return refusal("no_history_entry", `Tab ${ref.tabId} has no ${direction} entry.`);
        return effect(requestId, `history|${ref.tabId}|${direction}`, ref, () =>
          direction === "back" ? deps.tabs.goBack(ref.tabId) : deps.tabs.goForward(ref.tabId),
        );
      },
      async cdp() {
        return notYet("The CDP lease");
      },
      async observe() {
        return notYet("observe()");
      },
      async logs() {
        return notYet("logs()");
      },
      async capture() {
        return { receipt: notYet("capture()") };
      },
      async fillSecret() {
        return notYet("fillSecret()");
      },
      async requestHandoff() {
        return notYet("requestHandoff()");
      },
      receipt(requestId) {
        return threadLedger().get(requestId);
      },
      subscribe(listener, options) {
        if (disposed || destroyed) return () => undefined;
        let ended = false;
        // A listener that throws ends its own subscription; nothing escapes into the main process (review P2 on ba281b4).
        const deliver = (event: AutomationEvent) => {
          if (ended) return;
          try {
            listener(event);
          } catch {
            end();
          }
        };
        const queue = createBoundedQueue(options?.maxQueued ?? Number.NaN, deliver, () => end());
        let scheduled = false;
        const onEvent = (event: AutomationEvent, eventThread: string) => {
          if (eventThread !== threadKey) return;
          queue.push(event);
          if (!scheduled) {
            scheduled = true;
            queueMicrotask(() => {
              scheduled = false;
              queue.drain();
            });
          }
        };
        const end = () => {
          if (ended) return;
          ended = true;
          listeners.delete(onEvent);
          ends.delete(end);
        };
        listeners.add(onEvent);
        ends.add(end);
        return end;
      },
      dispose() {
        if (disposed) return;
        disposed = true;
        for (const end of [...ends]) end();
      },
    };
    return port;
  };

  return {
    epoch,
    portFor,
    /** App quit: stop following tab state; every port answers disconnected and waiting opens settle. */
    destroy(): void {
      destroyed = true;
      offTabs();
      listeners.clear();
      for (const [runtimeTabId, settle] of [...pendingOpens]) {
        pendingOpens.delete(runtimeTabId);
        const tab = agentTabs.get(runtimeTabId);
        if (tab) {
          tab.closed = true;
          settle(tab);
        }
      }
    },
  };
}
