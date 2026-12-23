// Closing a Browser tab whose page lives in a host's browser: a thread on another machine (its live view), or, in a
// window without the desktop preview bridge (hosted web), a thread of the connected host (V1BrowserTab shows both
// through RemoteBrowserLiveView). Taking the tab out of the right panel alone left the real tab open there: the agent
// still listed it, and phones kept its "One tab open" button and floating card. A person's close (the panel's x, Cmd+W,
// close others / to the right / all) now also sends live_view_close_tab, so the host closes the real tab and every
// client of that host hears its closed owner record. Closes go one at a time (the host bounds a connection's tab changes
// in flight). A refused close puts the tab back and says why, unless the host already reported the tab closed; a tab
// already gone is ok. Local threads in the desktop app close their own <webview> tab (desktopTabLifetime.ts), whose
// relay tells the host.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";

import { readGoat2PreviewBridge } from "../components/preview/previewBridge";
import { toastManager } from "../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { extractRuntimeTabId } from "../host/agentCursor.ts";
import type { HostClient } from "../host/client.ts";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import { webT } from "../i18n/index";
import { closeWithoutReopenRecord } from "../rightPanel/reopenClosedTab";
import { type RightPanelSurface, selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { remoteBrowserErrorMessage } from "./remoteBrowserInput";

type CardLike = { readonly id: string; readonly machine?: MachineRef | null };
type ClientCards = Pick<HostClient, "getSnapshot">;
export type HostBrowserTabCloser = Pick<HostClient, "getSnapshot" | "liveViewCloseTab">;

/** The thread whose Browser tabs a panel shows from a host's live view, as the host knows it; null when this window
 * draws them itself (a local thread with the desktop bridge) or the panel is not a GOAT 2 thread's. */
export interface HostServedBrowserThread {
  readonly threadId: string;
  readonly machine: MachineRef | null;
}

export function hostServedBrowserThread(
  client: ClientCards,
  panelRef: ScopedThreadRef,
  hasBridge: boolean = readGoat2PreviewBridge() !== null,
): HostServedBrowserThread | null {
  if (panelRef.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
  const cards = (client.getSnapshot().state.cards ?? {}) as Readonly<Record<string, CardLike>>;
  const card = findThreadCard(cards, panelRef.threadId);
  if (!card) return null;
  if (card.machine?.nodeId) return { threadId: card.id, machine: { nodeId: card.machine.nodeId, name: card.machine.name ?? "" } };
  return hasBridge ? null : { threadId: card.id, machine: null };
}

/** Every close of this window, in order: separate quick closes (x, x, x) queue behind each other too. */
let closeQueue: Promise<void> = Promise.resolve();

/** Tabs a close is under way for (panel key + tab id) -> whether their host already reported them closed. */
const pendingCloses = new Map<string, { confirmed: boolean }>();
const pendingKey = (panelRef: ScopedThreadRef, tabId: string) => scopedThreadKey(panelRef) + "\0" + tabId;

/** Puts a Browser tab back in its panel (a close the host refused) without changing what the panel shows. A panel the
 * close left empty (it closed with its last tab) opens again on the tab, so the person sees it is still open. */
function restoreBrowserSurface(panelRef: ScopedThreadRef, tabId: string): void {
  const panelKey = scopedThreadKey(panelRef);
  const surfaceId = `browser:${tabId}` as const;
  useRightPanelStore.setState((state) => {
    const current = selectThreadRightPanelState(state.byThreadKey, panelRef);
    if (current.surfaces.some((surface) => surface.id === surfaceId)) return state;
    const surface = { id: surfaceId, kind: "preview", resourceId: tabId } as RightPanelSurface;
    return {
      byThreadKey: {
        ...state.byThreadKey,
        [panelKey]: {
          ...current,
          isOpen: current.surfaces.length === 0 ? true : current.isOpen,
          surfaces: [...current.surfaces, surface],
          activeSurfaceId: current.activeSurfaceId ?? surfaceId,
        },
      },
    };
  });
}

async function closeOne(
  client: HostBrowserTabCloser,
  panelRef: ScopedThreadRef,
  thread: HostServedBrowserThread,
  tabId: string,
  pending: { confirmed: boolean },
) {
  const key = pendingKey(panelRef, tabId);
  // Its host reported it closed while it waited in the queue: nothing to send.
  if (pending.confirmed) {
    if (pendingCloses.get(key) === pending) pendingCloses.delete(key);
    return;
  }
  let failure: unknown = null;
  try {
    const result = await client.liveViewCloseTab({ threadId: thread.threadId, ...(thread.machine ? { machine: thread.machine } : {}), tabId });
    if (!result.ok) failure = result;
  } catch (error) {
    failure = error ?? new Error(webT("browser.remote.closeFailed"));
  } finally {
    if (pendingCloses.get(key) === pending) pendingCloses.delete(key);
  }
  // A late error for a tab its host already reported closed brings back nothing.
  if (failure === null || pending.confirmed) return;
  restoreBrowserSurface(panelRef, tabId);
  toastManager.add({
    type: "error",
    title: webT("browser.remote.closeFailed"),
    description: remoteBrowserErrorMessage(failure, webT("browser.remote.closeFailed")),
  });
}

/**
 * After a person closed these right-panel tabs of `panelRef`: asks the host to close each host-served Browser tab
 * among them, one after another and after this window's earlier closes. A failed close (refused, unreachable, older host) brings the tab back with the reason.
 */
export function closeHostBrowserTabs(
  client: HostBrowserTabCloser | null,
  panelRef: ScopedThreadRef,
  closed: readonly RightPanelSurface[],
  hasBridge: boolean = readGoat2PreviewBridge() !== null,
): Promise<void> {
  if (!client || typeof client.liveViewCloseTab !== "function") return Promise.resolve();
  const tabIds = closed.flatMap((surface) => (surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : []));
  if (tabIds.length === 0) return Promise.resolve();
  const thread = hostServedBrowserThread(client, panelRef, hasBridge);
  if (!thread) return Promise.resolve();
  // Registered before they queue, so a closed record that arrives while they wait is not missed.
  const queued = tabIds.map((tabId) => {
    const pending = { confirmed: false };
    pendingCloses.set(pendingKey(panelRef, tabId), pending);
    return { tabId, pending };
  });
  const run = closeQueue.then(async () => {
    for (const { tabId, pending } of queued) await closeOne(client, panelRef, thread, tabId, pending);
  });
  closeQueue = run;
  return run;
}

/**
 * A complete tab list of one of this host's threads (hostTabList.ts) did not name some tabs: every host-served Browser
 * tab of the thread that this window already showed when the list began (shownBefore) and the list leaves out is gone.
 * It leaves the panel (not remembered for reopening), and a close of it this window still waits on will not bring it
 * back. Returns the tabs that are gone. A thread this window draws itself, or one of another machine (its peers send no
 * tab list), keeps every tab.
 */
export function dropUnlistedHostTabs(
  client: ClientCards,
  threadId: string,
  isListed: (tabId: string) => boolean,
  shownBefore: Parameters<typeof selectThreadRightPanelState>[0],
  hasBridge: boolean = readGoat2PreviewBridge() !== null,
): readonly string[] {
  const panelRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const served = hostServedBrowserThread(client, panelRef, hasBridge);
  if (!served || served.machine !== null) return [];
  const before = new Set(selectThreadRightPanelState(shownBefore, panelRef).surfaces.map((surface) => surface.id));
  const prefix = scopedThreadKey(panelRef) + "\0";
  for (const [key, pending] of pendingCloses) {
    const tabId = key.startsWith(prefix) ? key.slice(prefix.length) : null;
    if (tabId !== null && before.has(`browser:${tabId}`) && !isListed(tabId)) pending.confirmed = true;
  }
  const store = useRightPanelStore.getState();
  const gone = selectThreadRightPanelState(store.byThreadKey, panelRef).surfaces.flatMap((surface) =>
    surface.kind === "preview" && surface.resourceId && before.has(surface.id) && !isListed(surface.resourceId)
      ? [{ surfaceId: surface.id, tabId: surface.resourceId }]
      : [],
  );
  for (const { surfaceId } of gone) closeWithoutReopenRecord(() => store.closeSurface(panelRef, surfaceId));
  return gone.map(({ tabId }) => tabId);
}

/**
 * A host told this window a browser tab closed (its `browser_tab_owner` closed record, which names a desktop tab by its
 * runtime id): another window, a phone or the agent closed it. A host-served Browser tab of it leaves the panel here
 * too (not remembered for reopening), and a close of it this window still waits on will not bring it back.
 */
export function closeHostServedSurfaceOfClosedTab(client: ClientCards, ownerThreadId: string, ownerTabId: string): void {
  const cards = (client.getSnapshot().state.cards ?? {}) as Readonly<Record<string, CardLike>>;
  const card = findThreadCard(cards, ownerThreadId);
  if (!card) return;
  const panelRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadKey(card.id, card.machine ?? null)));
  if (!hostServedBrowserThread(client, panelRef)) return;
  const tabIds = [...new Set([ownerTabId, extractRuntimeTabId(ownerTabId) ?? ownerTabId])];
  for (const tabId of tabIds) {
    const pending = pendingCloses.get(pendingKey(panelRef, tabId));
    if (pending) pending.confirmed = true;
  }
  const store = useRightPanelStore.getState();
  const surfaces = selectThreadRightPanelState(store.byThreadKey, panelRef).surfaces;
  for (const tabId of tabIds) {
    const surfaceId = `browser:${tabId}`;
    if (surfaces.some((surface) => surface.id === surfaceId)) closeWithoutReopenRecord(() => store.closeSurface(panelRef, surfaceId));
  }
}
