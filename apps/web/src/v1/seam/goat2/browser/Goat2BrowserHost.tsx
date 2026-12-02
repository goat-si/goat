// App-root host for GOAT 2 built-in browser tabs.
// Renders one HostedBrowserWebview per live browser tab in the LRU pool in a fixed runtime-id
// order (so Electron never destroys surviving guests due to DOM reordering), keeps pictureInPicture
// disabled, forwards chosen per-tab profileId partitions, and owns app-lifetime preview bridge,
// LRU suspension/reclamation, and agent cursor listeners.
import { parseScopedThreadKey, scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import {
  type DesktopPreviewOpenLinkEvent,
  FILL_PREVIEW_VIEWPORT,
  type PreviewForwardedShortcut,
  type ScopedThreadRef,
} from "@goat/contracts";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { useEffect } from "react";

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
import {
  clearThreadAgentCursors,
  selectAgentCursorForTab,
  subscribeHostAgentCursors,
  useAgentCursorStore,
} from "./agentCursorStore";
import {
  reconcileWebviewLruPool,
  resetWebviewLruPoolForTests,
  touchAndReconcileWebviewTab,
  useWebviewLruPoolStore,
} from "./webviewLruPool";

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

/** Test helper: clears per-session agent-tab auto-reveal memory and LRU pool state. */
export function resetAgentOpenedThreadsForTests(): void {
  agentOpenedThreads.clear();
  resetWebviewLruPoolForTests();
}

function escapeCssAttributeValue(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

function restoreWebviewScrollPosition(
  runtimeTabId: string,
  scrollLeft: number,
  scrollTop: number,
): void {
  const safeLeft = Number.isFinite(scrollLeft) ? Math.max(0, Math.round(scrollLeft)) : 0;
  const safeTop = Number.isFinite(scrollTop) ? Math.max(0, Math.round(scrollTop)) : 0;
  if (safeLeft === 0 && safeTop === 0) return;
  if (typeof document === "undefined") return;
  const escaped = escapeCssAttributeValue(runtimeTabId);
  const wrapper = document.querySelector<HTMLElement>(`[data-preview-viewport="${escaped}"]`);
  if (wrapper && typeof wrapper.scrollTo === "function") {
    wrapper.scrollTo({ left: safeLeft, top: safeTop });
  }
  const webview = document.querySelector<
    HTMLElement & { readonly executeJavaScript?: (code: string, userGesture?: boolean) => Promise<unknown> }
  >(`webview[data-preview-tab="${escaped}"]`);
  if (webview && typeof webview.executeJavaScript === "function") {
    void webview.executeJavaScript(`window.scrollTo(${safeLeft}, ${safeTop})`, false).catch(() => undefined);
  }
}

function isCursorActive(snapshot: AgentCursorSnapshot): boolean {
  return snapshot.phase !== "hidden" && snapshot.phase !== "yielded";
}

function activeCursorTargetKeysChanged(
  previousByThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  nextByThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
): boolean {
  const threadIds = new Set([...Object.keys(previousByThreadId), ...Object.keys(nextByThreadId)]);
  for (const threadId of threadIds) {
    const prevTargets = previousByThreadId[threadId];
    const nextTargets = nextByThreadId[threadId];
    if (prevTargets === nextTargets) continue;
    const prevActive = new Set<string>();
    if (prevTargets) {
      for (const [targetId, snapshot] of Object.entries(prevTargets)) {
        if (isCursorActive(snapshot)) prevActive.add(targetId);
      }
    }
    const nextActive = new Set<string>();
    if (nextTargets) {
      for (const [targetId, snapshot] of Object.entries(nextTargets)) {
        if (isCursorActive(snapshot)) nextActive.add(targetId);
      }
    }
    if (prevActive.size !== nextActive.size) return true;
    for (const targetId of nextActive) {
      if (!prevActive.has(targetId)) return true;
    }
  }
  return false;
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

/** Every live tab this window hosts, in a fixed non-display order so Electron preserves guest webviews. */
function hostedBrowserTabs(
  byThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>,
  liveTabIds: ReadonlySet<string>,
  openByThreadKey: (threadKey: string) => ReadonlySet<string>,
) {
  const tabs = Object.entries(byThreadKey).flatMap(([threadKey, state]) => {
    const threadRef = parseScopedThreadKey(threadKey);
    if (!threadRef) return [];
    const open = openByThreadKey(threadKey);
    return Object.values(state.tabs)
      .map((tab) => ({ threadRef, tab, runtimeTabId: tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId) }))
      .filter(({ tab, runtimeTabId }) => liveTabIds.has(runtimeTabId) && open.has(tab.tabId))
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
 * - Pins and marks the tab live in the LRU pool immediately so its guest attaches without waiting
 *   for user selection and cannot be evicted while the agent owns it.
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
    else useWebviewLruPoolStore.getState().forgetTabs([runtimeTabId]);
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
  touchAndReconcileWebviewTab(runtimeTabId, { pinAgent: true });
}

function touchTabsWithActiveAgentCursors(
  nextByThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  previousByThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>> | null,
): void {
  const byThreadKey = useGoat2BrowserTabsStore.getState().byThreadKey;
  const pool = useWebviewLruPoolStore.getState();
  for (const [threadKey, threadState] of Object.entries(byThreadKey)) {
    const threadRef = parseScopedThreadKey(threadKey);
    if (!threadRef) continue;
    const open = openBrowserTabIds(threadKey);
    for (const tab of Object.values(threadState.tabs)) {
      if (!open.has(tab.tabId)) continue;
      const runtimeTabId = tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId);
      const hasNow =
        selectAgentCursorForTab(nextByThreadId, threadRef.threadId, tab.tabId, runtimeTabId).snapshot !== null;
      if (!hasNow) continue;
      const hadBefore =
        previousByThreadId !== null &&
        selectAgentCursorForTab(previousByThreadId, threadRef.threadId, tab.tabId, runtimeTabId).snapshot !== null;
      if (!hadBefore || !pool.liveTabIds.has(runtimeTabId)) {
        pool.touchTab(runtimeTabId);
      }
    }
  }
}

/** App-lifetime subscriptions: LRU live pool, closed tabs, guest links, agent tabs, and host cursor frames. */
function useBrowserHostLifetime(): void {
  const client = useOptionalHostClient();

  // ratchet-allow react-effect-hooks -- wires app-lifetime browser surface, LRU pool reconciliation, right-panel close, desktop link/agent-tab, forwarded shortcuts, host cursor settings, and host agent_cursor/settings subscriptions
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

    const syncInitialPool = () => {
      const pool = useWebviewLruPoolStore.getState();
      const surface = useBrowserSurfaceStore.getState();
      for (const [runtimeTabId, presentation] of Object.entries(surface.byTabId)) {
        if (presentation?.visible === true) pool.touchTab(runtimeTabId);
      }
      for (const [runtimeTabId, count] of Object.entries(surface.activityByTabId)) {
        if ((count ?? 0) > 0) pool.touchTab(runtimeTabId);
      }
      for (const [threadKey, threadState] of Object.entries(useGoat2BrowserTabsStore.getState().byThreadKey)) {
        const threadRef = parseScopedThreadKey(threadKey);
        if (!threadRef) continue;
        const open = openBrowserTabIds(threadKey);
        for (const tab of Object.values(threadState.tabs)) {
          if (!open.has(tab.tabId)) continue;
          if (threadState.desktopByTabId[tab.tabId]?.controller === "agent") {
            pool.touchTab(tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId));
          }
        }
      }
      touchTabsWithActiveAgentCursors(useAgentCursorStore.getState().byThreadId, null);
      reconcileWebviewLruPool();
    };
    syncInitialPool();

    const unsubscribeSurface = useBrowserSurfaceStore.subscribe((state, previous) => {
      let needsReconcile = false;
      const pool = useWebviewLruPoolStore.getState();

      if (state.byTabId !== previous.byTabId) {
        const tabIds = new Set([...Object.keys(previous.byTabId), ...Object.keys(state.byTabId)]);
        for (const runtimeTabId of tabIds) {
          const prevVisible = previous.byTabId[runtimeTabId]?.visible === true;
          const nextVisible = state.byTabId[runtimeTabId]?.visible === true;
          if (nextVisible && (!prevVisible || !pool.liveTabIds.has(runtimeTabId))) {
            pool.touchTab(runtimeTabId);
            needsReconcile = true;
          } else if (prevVisible && !nextVisible) {
            needsReconcile = true;
          }
        }
      }

      if (state.activityByTabId !== previous.activityByTabId) {
        const tabIds = new Set([
          ...Object.keys(previous.activityByTabId),
          ...Object.keys(state.activityByTabId),
        ]);
        for (const runtimeTabId of tabIds) {
          const prevActive = (previous.activityByTabId[runtimeTabId] ?? 0) > 0;
          const nextActive = (state.activityByTabId[runtimeTabId] ?? 0) > 0;
          if (nextActive && (!prevActive || !pool.liveTabIds.has(runtimeTabId))) {
            pool.touchTab(runtimeTabId);
            needsReconcile = true;
          } else if (prevActive && !nextActive) {
            needsReconcile = true;
          }
        }
      }

      if (needsReconcile) reconcileWebviewLruPool();
    });

    const unsubscribeBrowserTabs = useGoat2BrowserTabsStore.subscribe((state, previous) => {
      if (state.byThreadKey === previous.byThreadKey) return;
      let needsReconcile = false;
      const pool = useWebviewLruPoolStore.getState();

      for (const [threadKey, threadState] of Object.entries(state.byThreadKey)) {
        const prevThread = previous.byThreadKey[threadKey];
        if (threadState.desktopByTabId === prevThread?.desktopByTabId) continue;
        const threadRef = parseScopedThreadKey(threadKey);
        if (!threadRef) continue;

        const tabIds = new Set([
          ...Object.keys(prevThread?.desktopByTabId ?? {}),
          ...Object.keys(threadState.desktopByTabId),
        ]);
        for (const tabId of tabIds) {
          const prevOverlay = prevThread?.desktopByTabId[tabId];
          const nextOverlay = threadState.desktopByTabId[tabId];
          if (prevOverlay === nextOverlay) continue;
          const tab = threadState.tabs[tabId] ?? prevThread?.tabs[tabId];
          const runtimeTabId = tab?.runtimeTabId ?? goat2RuntimeTabId(threadRef, tabId);

          if (nextOverlay?.hasWebContents === true) {
            const restoring = useWebviewLruPoolStore.getState().restoringByRuntimeTabId[runtimeTabId];
            if (restoring !== undefined) {
              pool.clearRestoring(runtimeTabId);
              restoreWebviewScrollPosition(runtimeTabId, restoring.scrollLeft, restoring.scrollTop);
            }
          }

          if (
            nextOverlay?.controller === "agent" &&
            (prevOverlay?.controller !== "agent" || !useWebviewLruPoolStore.getState().liveTabIds.has(runtimeTabId))
          ) {
            pool.touchTab(runtimeTabId);
            needsReconcile = true;
          } else if (
            prevOverlay?.controller !== nextOverlay?.controller ||
            prevOverlay?.pictureInPicture !== nextOverlay?.pictureInPicture
          ) {
            needsReconcile = true;
          }
        }
      }

      if (needsReconcile) reconcileWebviewLruPool();
    });

    const unsubscribeAgentCursors = useAgentCursorStore.subscribe((state, previous) => {
      if (state.byThreadId === previous.byThreadId) return;
      if (!activeCursorTargetKeysChanged(previous.byThreadId, state.byThreadId)) return;
      touchTabsWithActiveAgentCursors(state.byThreadId, previous.byThreadId);
      reconcileWebviewLruPool();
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
          useWebviewLruPoolStore
            .getState()
            .forgetTabs(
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
      unsubscribeBrowserTabs();
      unsubscribeAgentCursors();
      unsubscribePanel();
      unsubscribeLinks();
      unsubscribeAgentTabs();
    };
  }, [client]);
}

export function Goat2BrowserHost() {
  useBrowserHostLifetime();
  const byThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const liveTabIds = useWebviewLruPoolStore((state) => state.liveTabIds);
  const restoringByRuntimeTabId = useWebviewLruPoolStore((state) => state.restoringByRuntimeTabId);
  // Re-render when surfaces open or close so a closed tab's guest unmounts cleanly.
  useRightPanelStore((state) => state.byThreadKey);
  const defaultProfileId = useBrowserDefaults().profileId;
  if (!previewBridge) return null;
  const tabs = hostedBrowserTabs(byThreadKey, liveTabIds, openBrowserTabIds);
  return (
    <AppAtomRegistryProvider>
      <div className="contents" data-electron-browser-host data-goat2-browser-host>
        {tabs.map(({ threadRef, tab, runtimeTabId, viewport, zoomFactor }) => (
          <HostedBrowserWebview
            key={runtimeTabId}
            threadRef={threadRef}
            tabId={tab.tabId}
            runtimeTabId={runtimeTabId}
            initialUrl={restoringByRuntimeTabId[runtimeTabId]?.url ?? tab.url}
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
