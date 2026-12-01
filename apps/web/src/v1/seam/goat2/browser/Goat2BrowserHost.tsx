// GOAT 2 host for built-in browser tabs (P3-B slice 1; plan D7, Revision A2). The role of v1
// apps/web/src/browser/ElectronBrowserHost.tsx @916b5ccc1b2: mounted once at the app root (App.tsx), it renders one
// lifted HostedBrowserWebview per Browser tab and owns app-lifetime bridge listeners (v1 startElectronBrowserHost:
// onOpenLink -> openLinkInPreview). What is v1's and what differs:
// - Fixed render order (v1 :41-71, hostedBrowserSessions): Electron destroys a moved webview's guest, so tabs are sorted
//   by runtime tab id, never by display order.
// - Which tabs: v1 hosts every session its server reports. GOAT 2's tabs come from the local registry
//   (seam/previewStateStore.ts), and a tab is hosted only once it has been SHOWN in this app session (its
//   BrowserSurfaceSlot presented it visible), so app start runs 0 guest processes even with persisted tabs (plan D7
//   perf budget). Once shown it stays hosted for the session (v1 behaviour, no cap: Revision A2); a hidden guest sits
//   offscreen and paints nothing (v1 hostedBrowserWebviewStyle).
// - Closing a Browser tab (its right panel surface goes away) unhosts it, which releases the desktop tab
//   (desktopTabLifetime -> closeTab), and drops it from the registry; v1's server closes the session instead.
// - Runtime tab id = v1 previewRuntimeTabId(threadRef, serverEpoch null, tabId): GOAT 2 has no preview server epoch.
// - Not carried: server tabs (AgentTabPainting, onServerTabCapture), agent pointer + floating stack, annotation theme
//   sync, browser profiles (one partition): none exists in GOAT 2 slice 1 (plan D2/D9).
// - Gate: v1 renders nothing unless isElectron (window.desktopBridge); GOAT 2 never sets desktopBridge, so the gate is
//   GOAT 2's preview bridge (window.goat2Desktop.preview, seam previewBridge.ts).
// - v1's app root provides appAtomRegistry (rpc/atomRegistry.ts) to every atom hook; GOAT 2's root does not, so the host
//   provides it here (as V1ThreadTerminal does): HostedBrowserWebview reads the recording index browserRecording.ts
//   publishes there (keeps a recording tab painting while hidden).
import { parseScopedThreadKey, scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { type DesktopPreviewOpenLinkEvent, FILL_PREVIEW_VIEWPORT, type ScopedThreadRef } from "@goat/contracts";
import { useEffect } from "react";
import { create } from "zustand";

import { HostedBrowserWebview } from "../../../browser/HostedBrowserWebview";
import { useBrowserDefaults } from "../../../browser/browserDefaults";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { previewRuntimeTabId } from "../../../browser/previewRuntimeTabId";
import { type Goat2AgentTabRequest, previewBridge } from "../../../components/preview/previewBridge";
import { randomUUID } from "../../../lib/utils";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import {
  type Goat2ThreadBrowserState,
  openGoat2BrowserTab,
  removeGoat2BrowserTabs,
  useGoat2BrowserTabsStore,
} from "../../previewStateStore";
import { type RightPanelSurface, selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { isViewedRightPanelThread } from "../rightPanel/viewedRightPanelThreads";

/** Runtime tab ids shown in this app session (their guest may start); app start = none. */
const useShownBrowserTabs = create<{ readonly shown: ReadonlySet<string> }>()(() => ({ shown: new Set<string>() }));

/** Threads for which an agent has opened at least one browser tab in this session (auto-reveal on closed panel applies only to the first). */
const agentOpenedThreads = new Set<string>();

/** Test helper: clears per-session agent-tab auto-reveal memory. */
export function resetAgentOpenedThreadsForTests(): void {
  agentOpenedThreads.clear();
}

function markShown(runtimeTabIds: ReadonlyArray<string>): void {
  const { shown } = useShownBrowserTabs.getState();
  const added = runtimeTabIds.filter((tabId) => !shown.has(tabId));
  if (added.length > 0) useShownBrowserTabs.setState({ shown: new Set([...shown, ...added]) });
}

function forgetShown(runtimeTabIds: ReadonlyArray<string>): void {
  const { shown } = useShownBrowserTabs.getState();
  if (!runtimeTabIds.some((tabId) => shown.has(tabId))) return;
  const next = new Set(shown);
  for (const tabId of runtimeTabIds) next.delete(tabId);
  useShownBrowserTabs.setState({ shown: next });
}

/** The runtime tab id GOAT 2 uses for a thread's Browser tab (v1 previewRuntimeTabId with no server epoch). */
export function goat2RuntimeTabId(threadRef: ScopedThreadRef, tabId: string): string {
  return previewRuntimeTabId(threadRef, null, tabId);
}

/** Preview resource ids of a thread's open Browser surfaces ("browser:<tabId>"). */
function openBrowserTabIds(threadKey: string): ReadonlySet<string> {
  const ref = parseScopedThreadKey(threadKey);
  if (!ref) return new Set();
  const state = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
  return new Set(
    state.surfaces.flatMap((surface) => (surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : [])),
  );
}

/** Every tab this window hosts, in a fixed (non-display) order (v1 hostedBrowserSessions, ElectronBrowserHost.tsx:41-71). */
function hostedBrowserTabs(
  byThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>,
  shown: ReadonlySet<string>,
  openByThreadKey: (threadKey: string) => ReadonlySet<string>,
) {
  const tabs = Object.entries(byThreadKey).flatMap(([threadKey, state]) => {
    const threadRef = parseScopedThreadKey(threadKey);
    if (!threadRef) return [];
    const open = openByThreadKey(threadKey);
    return Object.values(state.tabs)
      .map((tab) => ({ threadRef, tab, runtimeTabId: tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId) }))
      .filter(({ tab, runtimeTabId }) => shown.has(runtimeTabId) && open.has(tab.tabId))
      .map((entry) => ({
        ...entry,
        viewport: state.viewportByTabId[entry.tab.tabId] ?? FILL_PREVIEW_VIEWPORT,
        zoomFactor: state.desktopByTabId[entry.tab.tabId]?.zoomFactor ?? 1,
      }));
  });
  // Electron destroys a moved webview's guest, so the render order must not follow the display
  // order. Any fixed order works; this one is not a display order.
  return tabs.toSorted((left, right) =>
    left.runtimeTabId < right.runtimeTabId ? -1 : left.runtimeTabId > right.runtimeTabId ? 1 : 0,
  );
}

/** A guest's link or popup opens as a new Browser tab of the same thread (v1 openLinkInPreview + openUrlInPreview). */
function openLinkInPreview({ tabId, url, background }: DesktopPreviewOpenLinkEvent): void {
  const byThreadKey = useGoat2BrowserTabsStore.getState().byThreadKey;
  for (const [threadKey, state] of Object.entries(byThreadKey)) {
    const threadRef = parseScopedThreadKey(threadKey);
    if (!threadRef) continue;
    const source = Object.values(state.tabs).find(
      (tab) => (tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId)) === tabId,
    );
    if (!source) continue;
    const newTabId = randomUUID();
    openGoat2BrowserTab(threadRef, newTabId, url);
    const store = useRightPanelStore.getState();
    const before = selectThreadRightPanelState(store.byThreadKey, threadRef).activeSurfaceId;
    store.openBrowser(threadRef, newTabId);
    // v1 openUrlInPreview: a background open keeps the tab the person is on.
    if (background && before !== null) {
      const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
      if (after.surfaces.some((surface) => surface.id === before)) store.activateSurface(threadRef, before);
    }
    return;
  }
}

/**
 * The desktop automation port opens or closes an agent tab (GOAT 2, P3-B / Wave A-2).
 * - Always resolves the right-panel room under `GOAT2_ENVIRONMENT_ID` ("goat2-local") while preserving the exact
 *   `runtimeTabId` derived from `request.threadKey` so desktop `AutomationPorts` and Web never drift into a ghost room.
 * - Auto-reveal (P1-1):
 *   (a) Viewed thread with active `"browser:new"` placeholder while open -> replace placeholder & activate.
 *   (b) Viewed thread with closed right panel on the first agent tab in this session -> open panel & activate.
 *   (c) User viewing another non-empty tab, closed panel after a prior agent tab, or background thread -> append quietly.
 * - Hosted at once so its guest attaches without waiting for user presentation. Close: closes its Browser surface.
 */
function handleAgentTab(request: Goat2AgentTabRequest): void {
  const rawRef = parseScopedThreadKey(request.threadKey);
  if (!rawRef) return;
  const panelRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, rawRef.threadId);
  const panelKey = scopedThreadKey(panelRef);
  const runtimeTabId = goat2RuntimeTabId(rawRef, request.tabId);
  const store = useRightPanelStore.getState();
  const surfaces = selectThreadRightPanelState(store.byThreadKey, panelRef);
  if (request.action === "close") {
    const surface = surfaces.surfaces.find((each) => each.kind === "preview" && each.resourceId === request.tabId);
    if (surface) store.closeSurface(panelRef, surface.id);
    return;
  }
  openGoat2BrowserTab(panelRef, request.tabId, request.url, runtimeTabId);
  const isViewed = isViewedRightPanelThread(panelKey);
  const isFirstAgentTab = !agentOpenedThreads.has(panelKey);
  agentOpenedThreads.add(panelKey);
  const surfaceId = `browser:${request.tabId}` as const;
  useRightPanelStore.setState((state) => {
    const current = selectThreadRightPanelState(state.byThreadKey, panelRef);
    if (current.surfaces.some((surface) => surface.id === surfaceId)) return state;
    const surface: RightPanelSurface = { id: surfaceId, kind: "preview", resourceId: request.tabId };
    if (isViewed && current.isOpen && current.activeSurfaceId === "browser:new") {
      const nextSurfaces = current.surfaces.map((entry) => (entry.id === "browser:new" ? surface : entry));
      return {
        byThreadKey: {
          ...state.byThreadKey,
          [panelKey]: { ...current, isOpen: true, activeSurfaceId: surfaceId, surfaces: nextSurfaces },
        },
      };
    }
    if (isViewed && !current.isOpen && isFirstAgentTab) {
      const hasNewPlaceholder = current.surfaces.some((entry) => entry.id === "browser:new");
      const nextSurfaces = hasNewPlaceholder
        ? current.surfaces.map((entry) => (entry.id === "browser:new" ? surface : entry))
        : [...current.surfaces, surface];
      return {
        byThreadKey: {
          ...state.byThreadKey,
          [panelKey]: { ...current, isOpen: true, activeSurfaceId: surfaceId, surfaces: nextSurfaces },
        },
      };
    }
    return {
      byThreadKey: {
        ...state.byThreadKey,
        [panelKey]: { ...current, surfaces: [...current.surfaces, surface] },
      },
    };
  });
  markShown([runtimeTabId]);
}

/** App-lifetime work: shown tabs, closed tabs, guest links, agent tabs (v1 startElectronBrowserHost). */
function useBrowserHostLifetime(): void {
  useEffect(() => {
    const bridge = previewBridge;
    if (!bridge) return;
    // A slot presenting a tab visible is what "shown" means (v1 BrowserSurfaceSlot -> browserSurfaceStore).
    const recordShown = (byTabId: ReturnType<typeof useBrowserSurfaceStore.getState>["byTabId"]) =>
      markShown(Object.entries(byTabId).flatMap(([tabId, presentation]) => (presentation?.visible ? [tabId] : [])));
    recordShown(useBrowserSurfaceStore.getState().byTabId);
    const unsubscribeSurface = useBrowserSurfaceStore.subscribe((state, previous) => {
      if (state.byTabId !== previous.byTabId) recordShown(state.byTabId);
    });
    // A Browser surface that closes takes its tab along (registry entry and hosted guest).
    const unsubscribePanel = useRightPanelStore.subscribe((state, previous) => {
      if (state.byThreadKey === previous.byThreadKey) return;
      for (const [threadKey, before] of Object.entries(previous.byThreadKey)) {
        const after = state.byThreadKey[threadKey];
        if (after === before) continue;
        if (after === undefined) agentOpenedThreads.delete(threadKey);
        const kept = new Set(
          (after?.surfaces ?? []).flatMap((surface) =>
            surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : [],
          ),
        );
        const closed = before.surfaces.flatMap((surface) =>
          surface.kind === "preview" && surface.resourceId && !kept.has(surface.resourceId) ? [surface.resourceId] : [],
        );
        if (closed.length === 0) continue;
        const currentTabs = useGoat2BrowserTabsStore.getState().byThreadKey[threadKey]?.tabs ?? {};
        const threadRef = parseScopedThreadKey(threadKey);
        if (threadRef) {
          forgetShown(
            closed.map((tabId) => currentTabs[tabId]?.runtimeTabId ?? goat2RuntimeTabId(threadRef, tabId)),
          );
        }
        removeGoat2BrowserTabs(threadKey, closed);
      }
    });
    const unsubscribeLinks = bridge.onOpenLink(openLinkInPreview);
    const unsubscribeAgentTabs = bridge.onAgentTab?.(handleAgentTab) ?? (() => undefined);
    return () => {
      unsubscribeSurface();
      unsubscribePanel();
      unsubscribeLinks();
      unsubscribeAgentTabs();
    };
  }, []);
}

export function Goat2BrowserHost() {
  useBrowserHostLifetime();
  const byThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const shown = useShownBrowserTabs((state) => state.shown);
  // Re-render when surfaces open or close, so a closed tab's guest goes away with it.
  useRightPanelStore((state) => state.byThreadKey);
  // v1 useTabProfileId: the default profile, fixed before the guest attaches (one partition in GOAT 2).
  const profileId = useBrowserDefaults().profileId;
  if (!previewBridge) return null;
  const tabs = hostedBrowserTabs(byThreadKey, shown, openBrowserTabIds);
  return (
    <AppAtomRegistryProvider>
      <div className="contents" data-electron-browser-host data-goat2-browser-host>
        {tabs.map(({ threadRef, tab, runtimeTabId, viewport, zoomFactor }) => (
          <HostedBrowserWebview
            key={runtimeTabId}
            threadRef={threadRef}
            tabId={tab.tabId}
            runtimeTabId={runtimeTabId}
            initialUrl={tab.url}
            viewport={viewport}
            pictureInPicture={false}
            profileId={profileId}
            zoomFactor={zoomFactor}
          />
        ))}
      </div>
    </AppAtomRegistryProvider>
  );
}
