// Closing a Browser tab whose page lives in a host's browser: a thread on another machine (its live view), or, in a
// window without the desktop preview bridge (hosted web), a thread of the connected host (V1BrowserTab shows both
// through RemoteBrowserLiveView). Taking the tab out of the right panel alone left the real tab open there: the agent
// still listed it, and phones kept its "One tab open" button and floating card. A person's close (the panel's x, Cmd+W,
// close others / to the right / all) now also sends live_view_close_tab, so the host closes the real tab and every
// client hears its closed owner record. A refused close puts the tab back and says why; a tab already gone is ok.
// Local threads in the desktop app close their own <webview> tab (desktopTabLifetime.ts), whose relay tells the host.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";

import { readGoat2PreviewBridge } from "../components/preview/previewBridge";
import { toastManager } from "../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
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

/** Puts a Browser tab back in its panel without changing what the panel shows (a close the host refused). */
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
        [panelKey]: { ...current, surfaces: [...current.surfaces, surface], activeSurfaceId: current.activeSurfaceId ?? surfaceId },
      },
    };
  });
}

/**
 * After a person closed these right-panel tabs of `panelRef`: asks the host to close each host-served Browser tab
 * among them. A failed close (refused, unreachable, older host) brings the tab back and shows the reason.
 */
export function closeHostBrowserTabs(
  client: HostBrowserTabCloser | null,
  panelRef: ScopedThreadRef,
  closed: readonly RightPanelSurface[],
  hasBridge: boolean = readGoat2PreviewBridge() !== null,
): void {
  if (!client || typeof client.liveViewCloseTab !== "function") return;
  const tabIds = closed.flatMap((surface) => (surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : []));
  if (tabIds.length === 0) return;
  const thread = hostServedBrowserThread(client, panelRef, hasBridge);
  if (!thread) return;
  for (const tabId of tabIds) {
    const failed = (result: unknown) => {
      restoreBrowserSurface(panelRef, tabId);
      toastManager.add({
        type: "error",
        title: webT("browser.remote.closeFailed"),
        description: remoteBrowserErrorMessage(result, webT("browser.remote.closeFailed")),
      });
    };
    void Promise.resolve(
      client.liveViewCloseTab({ threadId: thread.threadId, ...(thread.machine ? { machine: thread.machine } : {}), tabId }),
    ).then((result) => {
      if (!result.ok) failed(result);
    }, failed);
  }
}

/**
 * A host told this window a browser tab closed (its `browser_tab_owner` closed record): another window, a phone or the
 * agent closed it. A host-served Browser tab of it leaves the panel here too (not remembered for reopening).
 */
export function closeHostServedSurfaceOfClosedTab(client: ClientCards, ownerThreadId: string, tabId: string): void {
  const cards = (client.getSnapshot().state.cards ?? {}) as Readonly<Record<string, CardLike>>;
  const card = findThreadCard(cards, ownerThreadId);
  if (!card) return;
  const panelRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadKey(card.id, card.machine ?? null)));
  if (!hostServedBrowserThread(client, panelRef)) return;
  const store = useRightPanelStore.getState();
  const surfaceId = `browser:${tabId}`;
  if (!selectThreadRightPanelState(store.byThreadKey, panelRef).surfaces.some((surface) => surface.id === surfaceId)) return;
  closeWithoutReopenRecord(() => store.closeSurface(panelRef, surfaceId));
}
