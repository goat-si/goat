// Track ordered ownership and explicit takeover separately from preview visibility.
import { create } from "zustand";
import type { BrowserOwnerEvent } from "@goat2/client";

type Owner = { threadId: string; owner: string; sequence: number };
type LocalHold = { threadId: string; baseline: number; typing: boolean; personSeen: boolean };
type HoldState = {
  owners: Readonly<Record<string, Owner>>;
  local: Readonly<Record<string, LocalHold>>;
  explicitTakeovers: Readonly<Record<string, string>>;
  ready: ReadonlySet<string>;
  ownerEpoch: string | null;
};
const EMPTY: HoldState = { owners: {}, local: {}, explicitTakeovers: {}, ready: new Set(), ownerEpoch: null };
export const usePersonHeldBrowserTabs = create<HoldState>()(() => EMPTY);

export function noteBrowserOwner(event: BrowserOwnerEvent): void {
  usePersonHeldBrowserTabs.setState((state) => {
    if (event.type === "browser_tab_owners_reset") {
      const threadId = event.threadId;
      const owners = Object.fromEntries(Object.entries(state.owners).filter(([, value]) => threadId !== null && value.threadId !== threadId));
      const ready = new Set(state.ready);
      if (threadId === null) ready.clear(); else ready.delete(threadId);
      return { ...state, owners, ready };
    }
    if (event.type === "browser_tab_owners_caught_up") {
      const epoch = typeof event.ownerEpoch === "string" && event.ownerEpoch.length > 0 ? event.ownerEpoch : null;
      const changed = epoch !== null && state.ownerEpoch !== null && epoch !== state.ownerEpoch;
      const local = { ...state.local };
      for (const [id, held] of Object.entries(local)) {
        const owner = state.owners[id];
        let next = changed ? { ...held, baseline: 0, personSeen: false } : held;
        if (changed && owner?.owner === "person") next = { ...next, baseline: owner.sequence, personSeen: true };
        if (next.threadId === event.threadId && owner?.owner === "agent" && next.personSeen && !next.typing && owner.sequence > next.baseline) delete local[id];
        else local[id] = next;
      }
      return { ...state, local, ready: new Set([...state.ready, event.threadId]), ownerEpoch: epoch ?? state.ownerEpoch };
    }
    const old = state.owners[event.tabId];
    if (old && event.sequence <= old.sequence) return state;
    const owners = { ...state.owners };
    const local = { ...state.local };
    if (event.closed) {
      delete owners[event.tabId];
      delete local[event.tabId];
      if (event.tabId in state.explicitTakeovers) {
        const explicitTakeovers = { ...state.explicitTakeovers };
        delete explicitTakeovers[event.tabId];
        return { ...state, owners, local, explicitTakeovers };
      }
    } else {
      owners[event.tabId] = { threadId: event.threadId, owner: event.owner, sequence: event.sequence };
      const held = local[event.tabId];
      if (held && event.owner === "person" && event.sequence > held.baseline) local[event.tabId] = { ...held, baseline: event.sequence, personSeen: true };
      else if (held && held.personSeen && event.owner === "agent" && !held.typing && event.sequence > held.baseline && state.ready.has(event.threadId)) delete local[event.tabId];
    }
    return { ...state, owners, local };
  });
}

export function notePersonInput(threadId: string, runtimeTabId: string, controller: string): void {
  usePersonHeldBrowserTabs.setState((state) => {
    const held = state.local[runtimeTabId];
    if (controller === "human") {
      if (held?.typing) return state;
      const baseline = Math.max(held?.baseline ?? -1, state.owners[runtimeTabId]?.sequence ?? -1);
      return { ...state, local: { ...state.local, [runtimeTabId]: { threadId, baseline, typing: true, personSeen: false } } };
    }
    if (!held) return state;
    const local = { ...state.local };
    const owner = state.owners[runtimeTabId];
    // An agent record received while input was still recent cannot release the hold later
    // merely because the idle indicator changed. Require another ordered host record.
    local[runtimeTabId] = { ...held, typing: false, baseline: Math.max(held.baseline, owner?.sequence ?? 0) };
    return { ...state, local };
  });
}

export function releasePersonHolds(runtimeTabIds: ReadonlyArray<string>): void {
  usePersonHeldBrowserTabs.setState((state) => ({
    ...state,
    local: Object.fromEntries(Object.entries(state.local).filter(([id]) => !runtimeTabIds.includes(id))),
    explicitTakeovers: Object.fromEntries(Object.entries(state.explicitTakeovers).filter(([id]) => !runtimeTabIds.includes(id))),
  }));
}

export function noteExplicitBrowserTakeover(threadId: string, runtimeTabId: string, active: boolean): void {
  if (active) {
    usePersonHeldBrowserTabs.setState((state) => {
      const held = state.local[runtimeTabId];
      const baseline = Math.max(held?.baseline ?? -1, state.owners[runtimeTabId]?.sequence ?? -1);
      return {
        ...state,
        local: held?.typing ? state.local : { ...state.local, [runtimeTabId]: { threadId, baseline, typing: true, personSeen: false } },
        explicitTakeovers: { ...state.explicitTakeovers, [runtimeTabId]: threadId },
      };
    });
    return;
  }
  releasePersonHolds([runtimeTabId]);
}

export function explicitTakeoverTabIdsForThread(threadId: string): ReadonlyArray<string> {
  const { explicitTakeovers } = usePersonHeldBrowserTabs.getState();
  return Object.entries(explicitTakeovers)
    .filter(([, ownerThreadId]) => ownerThreadId === threadId)
    .map(([tabId]) => tabId);
}

export function useExplicitTakeoverTabs(): Readonly<Record<string, string>> {
  return usePersonHeldBrowserTabs((state) => state.explicitTakeovers);
}

export function setDesktopExplicitHumanTakeover(
  runtimeTabId: string,
  active: boolean,
  onError?: (error: unknown) => void,
  handedBack?: boolean,
): Promise<void> {
  const fn = typeof window !== "undefined" ? window.goat2Desktop?.preview?.setExplicitHumanTakeover : undefined;
  if (typeof fn !== "function") return Promise.resolve();
  return Promise.resolve(handedBack ? fn(runtimeTabId, active, true) : fn(runtimeTabId, active)).catch((error) => {
    onError?.(error);
  });
}

/** The person hands the tab back. When the app ends a takeover by itself, it calls setDesktopExplicitHumanTakeover instead. */
export function clearDesktopExplicitHumanTakeover(
  runtimeTabId: string,
  onError?: (error: unknown) => void,
): Promise<void> {
  return setDesktopExplicitHumanTakeover(runtimeTabId, false, onError, true);
}

export function reloadPersonHoldsForTests(): void { usePersonHeldBrowserTabs.setState(EMPTY); }
