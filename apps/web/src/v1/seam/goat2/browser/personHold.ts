// Browser cards are visible only with current ownership from the local host. Desktop input masks
// immediately, while the host's ordered record catches up to that input.
import { create } from "zustand";
import type { BrowserOwnerEvent } from "../../../../host/client.ts";

type Owner = { threadId: string; owner: string; sequence: number };
type LocalHold = { threadId: string; baseline: number; typing: boolean; personSeen: boolean };
type HoldState = {
  owners: Readonly<Record<string, Owner>>;
  local: Readonly<Record<string, LocalHold>>;
  ready: ReadonlySet<string>;
};
const EMPTY: HoldState = { owners: {}, local: {}, ready: new Set() };
export const usePersonHeldBrowserTabs = create<HoldState>()(() => EMPTY);

export function noteBrowserOwner(event: BrowserOwnerEvent): void {
  usePersonHeldBrowserTabs.setState((state) => {
    if (event.type === "browser_tab_owners_reset") {
      const threadId = event.threadId;
      const owners = Object.fromEntries(Object.entries(state.owners).filter(([, value]) => threadId !== null && value.threadId !== threadId));
      const local = event.sequenceReset === true || threadId === null
        ? Object.fromEntries(Object.entries(state.local).map(([id, hold]) => [id, threadId === null || hold.threadId === threadId ? { ...hold, baseline: 0, personSeen: true } : hold]))
        : state.local;
      const ready = new Set(state.ready);
      if (threadId === null) ready.clear(); else ready.delete(threadId);
      return { owners, local, ready };
    }
    if (event.type === "browser_tab_owners_caught_up") return { ...state, ready: new Set([...state.ready, event.threadId]) };
    const old = state.owners[event.tabId];
    if (old && event.sequence <= old.sequence) return state;
    const owners = { ...state.owners };
    const local = { ...state.local };
    if (event.closed) {
      delete owners[event.tabId];
      delete local[event.tabId];
    } else {
      owners[event.tabId] = { threadId: event.threadId, owner: event.owner, sequence: event.sequence };
      const held = local[event.tabId];
      if (held && event.owner === "person") local[event.tabId] = { ...held, baseline: Math.max(held.baseline, event.sequence), personSeen: true };
      else if (held && held.personSeen && event.owner === "agent" && !held.typing && event.sequence > held.baseline) delete local[event.tabId];
    }
    return { ...state, owners, local };
  });
}

export function notePersonInput(threadId: string, runtimeTabId: string, controller: string): void {
  usePersonHeldBrowserTabs.setState((state) => {
    const held = state.local[runtimeTabId];
    if (controller === "human") {
      const baseline = Math.max(held?.baseline ?? -1, state.owners[runtimeTabId]?.sequence ?? -1);
      return { ...state, local: { ...state.local, [runtimeTabId]: { threadId, baseline, typing: true, personSeen: state.owners[runtimeTabId]?.owner === "person" } } };
    }
    if (!held) return state;
    const local = { ...state.local };
    const owner = state.owners[runtimeTabId];
    if (held.personSeen && owner?.owner === "agent" && owner.sequence > held.baseline) delete local[runtimeTabId];
    else local[runtimeTabId] = { ...held, typing: false };
    return { ...state, local };
  });
}

export function releasePersonHolds(runtimeTabIds: ReadonlyArray<string>): void {
  usePersonHeldBrowserTabs.setState((state) => ({ ...state, local: Object.fromEntries(Object.entries(state.local).filter(([id]) => !runtimeTabIds.includes(id))) }));
}

export type HoldReason = "person" | "unknown";
function tabHold(state: HoldState, tabId: string): HoldReason | null {
  if (state.local[tabId] || state.owners[tabId]?.owner === "person") return "person";
  const owner = state.owners[tabId];
  return owner && state.ready.has(owner.threadId) && owner.owner === "agent" ? null : "unknown";
}
function threadHold(state: HoldState, threadId: string): HoldReason | null {
  if (Object.values(state.local).some((hold) => hold.threadId === threadId)) return "person";
  const owners = Object.values(state.owners).filter((owner) => owner.threadId === threadId);
  if (owners.some((owner) => owner.owner === "person")) return "person";
  // The host does not yet know whether it has heard every live tab after a desktop reattach.
  // A screenshot-only card cannot establish a complete inventory, so it remains masked.
  return "unknown";
}
export function useTabHold(runtimeTabId: string | null): HoldReason | null {
  return usePersonHeldBrowserTabs((state) => runtimeTabId === null ? null : tabHold(state, runtimeTabId));
}
export function useExpandedTabHold(runtimeTabId: string | null): HoldReason | null {
  return usePersonHeldBrowserTabs((state) => {
    if (runtimeTabId === null) return null;
    const owner = state.owners[runtimeTabId];
    if (state.local[runtimeTabId]?.typing && owner && state.ready.has(owner.threadId) && (owner.owner === "agent" || owner.owner === "person")) return null;
    if (!owner || !state.ready.has(owner.threadId) || (owner.owner !== "agent" && owner.owner !== "person")) return "unknown";
    return tabHold(state, runtimeTabId);
  });
}
export function useThreadHold(threadId: string | undefined): HoldReason | null {
  return usePersonHeldBrowserTabs((state) => threadId === undefined ? null : threadHold(state, threadId));
}
export function reloadPersonHoldsForTests(): void { usePersonHeldBrowserTabs.setState(EMPTY); }
