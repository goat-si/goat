// A host names the open Browser tabs of a thread each time this window subscribes to it: owner records, then an end
// marker. A tab that closed while the window was offline is only missing from that list, so the panel used to keep it.
// When the marker says the list is complete (tabsComplete: desktop and headless tabs both), a host-served tab the list
// does not name leaves the panel. An older host sends no such flag and its list leaves headless tabs out: nothing is
// removed then.
import { useRightPanelStore } from "../rightPanelStore";
import { extractRuntimeTabId } from "../host/agentCursor.ts";
import type { BrowserOwnerEvent } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { dropUnlistedHostTabs } from "./hostBrowserTabClose.ts";

type Panels = ReturnType<typeof useRightPanelStore.getState>["byThreadKey"];
interface TabList {
  /** Tabs named so far, by the id the host used and by the bare tab id. */
  readonly named: Set<string>;
  /** The panels when the list began: a tab opened since then may be newer than the list. */
  shownBefore: Panels;
}

const bareId = (tabId: string) => extractRuntimeTabId(tabId) ?? tabId;
/** The flag is newer than the generated contracts: read it as unknown, only true counts. */
const isComplete = (event: object): boolean => (event as { readonly tabsComplete?: unknown }).tabsComplete === true;

/** Follows the owner feed (HostClient.subscribeBrowserOwners) and reports each tab a complete list no longer names. */
export function watchHostTabLists(
  client: Pick<HostClient, "getSnapshot">,
  onGone: (threadId: string, tabId: string) => void,
  hasBridge?: boolean,
): (event: BrowserOwnerEvent) => void {
  const panels = (): Panels => useRightPanelStore.getState().byThreadKey;
  const lists = new Map<string, TabList>();
  let shownAtReset = panels();
  return (event) => {
    if (event.type === "browser_tab_owners_reset") {
      if (event.threadId === null) {
        lists.clear();
        shownAtReset = panels();
      } else {
        lists.set(event.threadId, { named: new Set(), shownBefore: panels() });
      }
      return;
    }
    let list = lists.get(event.threadId);
    if (!list) {
      list = { named: new Set(), shownBefore: shownAtReset };
      lists.set(event.threadId, list);
    }
    const { named } = list;
    if (event.type === "browser_tab_owner") {
      for (const id of [event.tabId, bareId(event.tabId)]) {
        if (event.closed) named.delete(id);
        else named.add(id);
      }
      return;
    }
    if (isComplete(event)) {
      const isListed = (tabId: string) => named.has(tabId) || named.has(bareId(tabId));
      for (const tabId of dropUnlistedHostTabs(client, event.threadId, isListed, list.shownBefore, hasBridge)) onGone(event.threadId, tabId);
    }
    list.shownBefore = panels();
  };
}
