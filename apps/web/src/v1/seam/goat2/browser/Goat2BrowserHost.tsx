// App-root host for GOAT 2 built-in browser tabs.
// Renders one HostedBrowserWebview per shown browser tab in a fixed runtime-id order (so Electron
// never destroys a guest due to DOM reordering), keeps pictureInPicture disabled, forwards chosen
// per-tab profileId partitions, and owns app-lifetime preview bridge and agent cursor listeners.
import { parseScopedThreadKey, scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import {
  type DesktopPreviewOpenLinkEvent,
  FILL_PREVIEW_VIEWPORT,
  type PreviewForwardedShortcut,
  type ScopedThreadRef,
} from "@goat/contracts";
import { useEffect } from "react";
import { create } from "zustand";

import { useOptionalHostClient } from "../../../../host/HostProvider";
import {
  resolveComputerUseCursorSettings,
  type HostSettingsWithCursor,
} from "../../../../host/computerUseViewModel";
import { handlePreviewFindShortcut, hasActiveBrowserPreview } from "../../../../ui-state/shortcuts";
import { HostedBrowserWebview } from "../../../browser/HostedBrowserWebview";
import { useBrowserDefaults } from "../../../browser/browserDefaults";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { previewRuntimeTabId } from "../../../browser/previewRuntimeTabId";
import { type Goat2AgentTabRequest, previewBridge } from "../../../components/preview/previewBridge";
import { isBrowserSurfaceFocused } from "../../../lib/previewFocus";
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
import { updateAgentCursorSettings } from "./agentCursorSettings";
import { subscribeHostAgentCursorSettings } from "./agentCursorSettings";
import { clearThreadAgentCursors, subscribeHostAgentCursors } from "./agentCursorStore";

/** Runtime tab ids shown in this app session (their guest may start); app start = none. */
const useShownBrowserTabs = create<{ readonly shown: ReadonlySet<string> }>()(() => ({ shown: new Set<string>() }));

const modShortcut = (key: string): PreviewForwardedShortcut["shortcut"] => ({
  key,
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  modKey: true,
});

/** Preview shortcuts forwarded from focused guest webviews back to the desktop host window. */
export const DEFAULT_PREVIEW_FORWARDED_SHORTCUTS: ReadonlyArray<PreviewForwardedShortcut> = [
  { command: "preview.find", shortcut: modShortcut("f") },
  { command: "preview.focusUrl", shortcut: modShortcut("l") },
  { command: "preview.zoomIn", shortcut: modShortcut("=") },
  { command: "preview.zoomIn", shortcut: modShortcut("+") },
  { command: "preview.zoomOut", shortcut: modShortcut("-") },
  { command: "preview.resetZoom", shortcut: modShortcut("0") },
];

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

/** The runtime tab id GOAT 2 uses for a thread's Browser tab. */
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

/** Every tab this window hosts, in a fixed non-display order so Electron preserves guest webviews. */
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
  return tabs.toSorted((left, right) =>
    left.runtimeTabId < right.runtimeTabId ? -1 : left.runtimeTabId > right.runtimeTabId ? 1 : 0,
  );
}

/** Opens a guest link or popup as a new Browser tab of the same thread (preserving profileId). */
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
    openGoat2BrowserTab(threadRef, newTabId, url, undefined, source.profileId);
    const store = useRightPanelStore.getState();
    const before = selectThreadRightPanelState(store.byThreadKey, threadRef).activeSurfaceId;
    store.openBrowser(threadRef, newTabId);
    if (background && before !== null) {
      const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
      if (after.surfaces.some((surface) => surface.id === before)) store.activateSurface(threadRef, before);
    }
    return;
  }
}

/**
 * Handles desktop automation requests to open or close an agent browser tab:
 * - Resolves the right-panel room under `GOAT2_ENVIRONMENT_ID` while preserving the exact
 *   `runtimeTabId` derived from `request.threadKey`.
 * - Auto-reveals cleanly on the active thread when replacing an empty placeholder or opening
 *   the first agent tab on a closed right panel (without spawning any extra floating mini-player).
 * - Marks the tab shown immediately so its guest attaches without waiting for user selection.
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

/** App-lifetime subscriptions: shown tabs, closed tabs, guest links, agent tabs, and host cursor frames. */
function useBrowserHostLifetime(): void {
  const client = useOptionalHostClient();

  // ratchet-allow react-effect-hooks -- wires app-lifetime browser surface, right-panel close, desktop link/agent-tab, forwarded shortcuts, host cursor settings, and host agent_cursor/settings subscriptions
  useEffect(() => {
    const unsubscribeCursors = client ? subscribeHostAgentCursors(client) : undefined;
    const unsubscribeSettings = client?.watchSettings((settings) => {
      if (!settings) return;
      const resolved = resolveComputerUseCursorSettings(settings as HostSettingsWithCursor);
      updateAgentCursorSettings({
        showAgentCursor: resolved.showAgentCursor,
        nameLabel: resolved.cursorNameLabel,
        windowBorder: resolved.cursorWindowBorder,
      });
    });
    const onWindowKeyDown = (event: KeyboardEvent) => {
      const hasVisibleSurface = Object.values(useBrowserSurfaceStore.getState().byTabId).some(
        (entry) => entry?.visible === true,
      );
      handlePreviewFindShortcut(event, {
        hasActivePreview:
          (hasVisibleSurface || hasActiveBrowserPreview(document)) && isBrowserSurfaceFocused(),
      });
    };
    window.addEventListener("keydown", onWindowKeyDown);
    const unsubscribeCursorSettings = client ? subscribeHostAgentCursorSettings(client) : undefined;
    const bridge = previewBridge;
    if (!bridge) {
      return () => {
        window.removeEventListener("keydown", onWindowKeyDown);
        unsubscribeSettings?.();
        unsubscribeCursors?.();
        unsubscribeCursorSettings?.();
      };
    }
    void bridge.setForwardedShortcuts?.(DEFAULT_PREVIEW_FORWARDED_SHORTCUTS).catch(() => undefined);
    const recordShown = (byTabId: ReturnType<typeof useBrowserSurfaceStore.getState>["byTabId"]) =>
      markShown(Object.entries(byTabId).flatMap(([tabId, presentation]) => (presentation?.visible ? [tabId] : [])));
    recordShown(useBrowserSurfaceStore.getState().byTabId);
    const unsubscribeSurface = useBrowserSurfaceStore.subscribe((state, previous) => {
      if (state.byTabId !== previous.byTabId) recordShown(state.byTabId);
    });
    const unsubscribePanel = useRightPanelStore.subscribe((state, previous) => {
      if (state.byThreadKey === previous.byThreadKey) return;
      for (const [threadKey, before] of Object.entries(previous.byThreadKey)) {
        const after = state.byThreadKey[threadKey];
        if (after === before) continue;
        if (after === undefined) {
          agentOpenedThreads.delete(threadKey);
          const closedThreadRef = parseScopedThreadKey(threadKey);
          if (closedThreadRef) clearThreadAgentCursors(closedThreadRef.threadId);
        }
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
      window.removeEventListener("keydown", onWindowKeyDown);
      unsubscribeSettings?.();
      unsubscribeCursors?.();
      unsubscribeCursorSettings?.();
      unsubscribeSurface();
      unsubscribePanel();
      unsubscribeLinks();
      unsubscribeAgentTabs();
    };
  }, [client]);
}

export function Goat2BrowserHost() {
  useBrowserHostLifetime();
  const byThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const shown = useShownBrowserTabs((state) => state.shown);
  // Re-render when surfaces open or close so a closed tab's guest unmounts cleanly.
  useRightPanelStore((state) => state.byThreadKey);
  const defaultProfileId = useBrowserDefaults().profileId;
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
            profileId={tab.profileId ?? defaultProfileId}
            zoomFactor={zoomFactor}
          />
        ))}
      </div>
    </AppAtomRegistryProvider>
  );
}
