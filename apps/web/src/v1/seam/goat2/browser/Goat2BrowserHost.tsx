// App-root host for GOAT 2 built-in browser tabs.
// Renders one HostedBrowserWebview per shown browser tab in a fixed runtime-id order (so Electron
// never destroys a guest due to DOM reordering), keeps pictureInPicture disabled, forwards chosen
// per-tab profileId partitions, and owns app-lifetime preview bridge and agent cursor listeners.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import {
  type DesktopPreviewOpenLinkEvent,
  FILL_PREVIEW_VIEWPORT,
  type PreviewForwardedShortcut,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";

import { useOptionalHostClient } from "../../../../host/HostProvider";
import { deriveThread } from "../../../../host/store";
import {
  resolveComputerUseCursorSettings,
  type HostSettingsWithCursor,
} from "../../../../host/computerUseViewModel";
import { handlePreviewFindShortcut, hasActiveBrowserPreview } from "../../../../ui-state/shortcuts";
import { handleBrowserReloadShortcut } from "../../../../ui-state/browserReloadShortcut";
import { HostedBrowserWebview } from "../../../browser/HostedBrowserWebview";
import { forgetHibernatedTabDefaults } from "../../../browser/desktopTabLifetime";
import { forgetBrowserTabPoster } from "./browserTabPosters";
import { forgetWebviewDocumentScroll } from "../../../browser/webviewScrollRestore";
import { readActiveBrowserRecordingTabIds, useActiveBrowserRecordingTabIds } from "../../../browser/browserRecording";
import { getBrowserDefaults, useBrowserDefaults } from "../../../browser/browserDefaults";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { type Goat2AgentTabRequest, previewBridge } from "../../../components/preview/previewBridge";
import { dispatchPreviewAction } from "../../../components/preview/previewActionBus";
import { createCaptureActivity, projectDesktopState } from "../../../components/preview/usePreviewBridge";
import { isBrowserSurfaceFocused } from "../../../lib/previewFocus";
import { randomUUID } from "../../../lib/utils";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import {
  type DesktopPreviewOverlay,
  type Goat2ThreadBrowserState,
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
  setGoat2BrowserTabViewport,
  useGoat2BrowserTabsStore,
} from "../../previewStateStore";
import { type RightPanelSurface, selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { threadKeyParts } from "../../../../host/threadIdentity.ts";
import { watchEnvironmentDevices } from "../device/agentOpenedDevices";
import { updateAgentCursorSettings } from "./agentCursorSettings";
import { subscribeHostAgentCursorSettings } from "./agentCursorSettings";
import { clearThreadAgentCursors, subscribeHostAgentCursors } from "./agentCursorStore";
import {
  clearDesktopExplicitHumanTakeover,
  explicitTakeoverTabIdsForThread,
  noteBrowserOwner,
  noteExplicitBrowserTakeover,
  notePersonInput,
  releasePersonHolds,
  usePersonHeldBrowserTabs,
} from "./personHold";
import { BROWSER_REQUEST_GRACE_MS, browserWarmLimits, selectWarmBrowserTabIds } from "./browserWarmSet";
import { browserMemoryToneStore } from "./browserMemoryPressure";
import { goat2RuntimeTabId } from "./browserRuntimeTabId";
import { useAgentBrowserSessions } from "../preview-sessions/agentBrowserSessions";
import { usePreviewSessionStack } from "../preview-sessions/previewSessionStackStore";
import { closeWithoutReopenRecord, rememberClosedBrowserTabs } from "../rightPanel/reopenClosedTab";
import { useClosedViewStore } from "../../../closedViewStore";
import { getResolvedKeybindings, resolveCommandForKeyboardEvent, subscribeResolvedKeybindings } from "../keybindingsStore";
import { forwardedPreviewShortcuts } from "./forwardedShortcuts";
import { BrowserDownloadsTracker } from "./BrowserDownloadPill";
import { BrowserPermissionDock } from "./BrowserPermissionDock";
import { BrowserPromptDock } from "./BrowserPromptDock";
import { watchRemoteBrowserTabs } from "./remoteBrowserTabs";
import { useShownBrowserTabs } from "./shownBrowserTabs";

export { goat2RuntimeTabId } from "./browserRuntimeTabId";

const agentOwnedTabs = new Set<string>();
const NO_CARDS = {};
const NOOP_SUBSCRIBE = () => () => undefined;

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

function markShown(runtimeTabIds: ReadonlyArray<string>): void {
  if (!runtimeTabIds.length) return;
  const { shown, requests, hibernated } = useShownBrowserTabs.getState();
  const nextShown = new Set(shown), nextRequests = new Map(requests), nextHibernated = new Set(hibernated);
  for (const id of runtimeTabIds) { nextShown.add(id); nextHibernated.delete(id); nextRequests.set(id, { version: (requests.get(id)?.version ?? 0) + 1, at: Date.now() }); }
  useShownBrowserTabs.setState({ shown: nextShown, requests: nextRequests, hibernated: nextHibernated });
}

function forgetShown(runtimeTabIds: ReadonlyArray<string>): void {
  const { explicitTakeovers } = usePersonHeldBrowserTabs.getState();
  for (const tabId of runtimeTabIds) {
    if (tabId in explicitTakeovers) {
      void clearDesktopExplicitHumanTakeover(tabId);
    }
  }
  // A closed tab's person hold ends whether or not this window showed it (a hold can come from another window, personHold.ts).
  releasePersonHolds(runtimeTabIds);
  for (const tabId of runtimeTabIds) {
    agentOwnedTabs.delete(tabId);
    useAgentBrowserSessions.getState().close(tabId);
  }
  const { shown } = useShownBrowserTabs.getState();
  if (!runtimeTabIds.some((tabId) => shown.has(tabId))) return;
  const next = new Set(shown);
  const requests = new Map(useShownBrowserTabs.getState().requests), hibernated = new Set(useShownBrowserTabs.getState().hibernated);
  for (const tabId of runtimeTabIds) {
    // A hibernated tab has no guest whose unmount would close it: tell the desktop, so an agent's sleeping tab ends too.
    if (hibernated.has(tabId)) void previewBridge?.closeTab(tabId);
    next.delete(tabId);
    requests.delete(tabId);
    hibernated.delete(tabId);
    forgetWebviewDocumentScroll(tabId);
    forgetHibernatedTabDefaults(tabId);
    forgetBrowserTabPoster(tabId);
  }
  useShownBrowserTabs.setState({ shown: next, requests, hibernated });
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
        audioMuted: state.desktopByTabId[entry.tab.tabId]?.audioMuted ?? false,
        colorScheme: state.desktopByTabId[entry.tab.tabId]?.colorScheme ?? "system",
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
 * - Registers the surface in the background without changing panel visibility or selection.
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
  if (request.action === "wake") {
    // The agent's next step on a tab that hibernated for idleness (desktop AutomationAgentTabSleep.ts): a new show request
    // reloads its guest with the kept URL, scroll and zoom (a hibernation still finishing remounts it, HostedBrowserWebview).
    // A tab this window no longer hosts is closed for the desktop, so the agent hears it is gone instead of waiting.
    if (useShownBrowserTabs.getState().shown.has(runtimeTabId)) markShown([runtimeTabId]);
    else void previewBridge?.closeTab(runtimeTabId);
    return;
  }
  if (request.action === "close") {
    agentOwnedTabs.delete(runtimeTabId);
    useAgentBrowserSessions.getState().close(runtimeTabId);
    const surface = surfaces.surfaces.find((each) => each.kind === "preview" && each.resourceId === request.tabId);
    if (surface) closeWithoutReopenRecord(() => store.closeSurface(panelRef, surface.id));
    return;
  }
  const existing = readGoat2ThreadBrowser(panelRef).tabs[request.tabId];
  // Browser 4.1: an agent profile tab (profileId, "incognito" for the in-memory profile) opens its guest in that profile;
  // the desktop reads the partition back before it loads the agent's page.
  // An agent tab without a profile is pinned to the default profile of its open: a hibernated tab that wakes after the
  // default changed must reload in the same session (the desktop also closes a woken guest in another partition).
  openGoat2BrowserTab(panelRef, request.tabId, request.url, runtimeTabId, request.profileId ?? existing?.profileId ?? getBrowserDefaults().profileId);
  if (!existing) setGoat2BrowserTabViewport(panelRef, request.tabId, { _tag: "freeform", width: 1280, height: 800 });
  agentOwnedTabs.add(runtimeTabId);
  const stackState = usePreviewSessionStack.getState();
  if (!getBrowserDefaults().autoShowFloatingPreview && stackState.shown[rawRef.threadId] === undefined) {
    stackState.setShown(rawRef.threadId, false);
  }
  useAgentBrowserSessions.getState().open({
    environmentId: rawRef.environmentId,
    threadId: rawRef.threadId,
    tabId: request.tabId,
    runtimeTabId,
    url: request.url,
  });
  const surfaceId = `browser:${request.tabId}` as const;
  useRightPanelStore.setState((state) => {
    const current = selectThreadRightPanelState(state.byThreadKey, panelRef);
    if (current.surfaces.some((surface) => surface.id === surfaceId)) return state;
    const surface: RightPanelSurface = { id: surfaceId, kind: "preview", resourceId: request.tabId };
    return {
      byThreadKey: {
        ...state.byThreadKey,
        [panelKey]: { ...current, surfaces: [...current.surfaces, surface] },
      },
    };
  });
  markShown([runtimeTabId]);
}

interface HostCardLifecycle {
  readonly status: string;
  readonly activeRunId?: unknown;
  readonly archivedAt?: string | null;
  readonly machine?: unknown;
}

/** Closes unprotected background agent-owned browser surfaces when a local thread finishes or archives. */
function closeFinishedAgentBrowserTabs(
  before: Readonly<Record<string, HostCardLifecycle>>,
  after: Readonly<Record<string, HostCardLifecycle>>,
): void {
  const byThreadKey = useGoat2BrowserTabsStore.getState().byThreadKey;
  const shown = useShownBrowserTabs.getState().shown;
  const tabs = hostedBrowserTabs(byThreadKey, shown, openBrowserTabIds);
  if (tabs.length === 0) return;
  const surfaceState = useBrowserSurfaceStore.getState();
  const recordings = readActiveBrowserRecordingTabIds();
  for (const entry of tabs) {
    if (!agentOwnedTabs.has(entry.runtimeTabId)) continue;
    const old = before[entry.threadRef.threadId];
    const current = after[entry.threadRef.threadId];
    const finished =
      !!old &&
      !!current &&
      !old.machine &&
      !current.machine &&
      (((!!old.activeRunId || old.status === "running") &&
        !current.activeRunId &&
        (current.status === "idle" || current.status === "failed")) ||
        (!old.archivedAt && !!current.archivedAt));
    if (!finished) continue;
    const overlay = byThreadKey[scopedThreadKey(entry.threadRef)]?.desktopByTabId[entry.tab.tabId];
    const updated = overlay?.updatedAt ? Date.parse(overlay.updatedAt) : NaN;
    const knownIdle =
      !!overlay &&
      overlay.hasWebContents &&
      overlay.captureKnown &&
      overlay.responsivenessKnown &&
      Number.isFinite(updated) &&
      !current.machine &&
      (current.status === "idle" || current.status === "failed") &&
      !current.activeRunId;
    if (!knownIdle) continue;
    const isProtected =
      surfaceState.byTabId[entry.runtimeTabId]?.visible === true ||
      (surfaceState.activityByTabId[entry.runtimeTabId] ?? 0) > 0 ||
      recordings.has(entry.runtimeTabId) ||
      overlay.loading ||
      overlay.audible ||
      overlay.downloading === true ||
      overlay.pictureInPicture ||
      overlay.unresponsive ||
      overlay.capturing ||
      overlay.controller !== "none";
    if (isProtected) continue;
    const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, entry.threadRef);
    const surface = panel.surfaces.find(
      (item) => item.kind === "preview" && item.resourceId === entry.tab.tabId,
    );
    if (surface) closeWithoutReopenRecord(() => useRightPanelStore.getState().closeSurface(entry.threadRef, surface.id));
  }
}

/** App-lifetime subscriptions: shown tabs, closed tabs, guest links, agent tabs, finished-run cleanup, and host cursor frames. */
function useBrowserHostLifetime(): void {
  const client = useOptionalHostClient();

  // ratchet-allow react-effect-hooks -- app-lifetime watch of the host's device sessions so an agent-opened device opens its thread's Device tab (v1 appInit.tsx:174 startAgentOpenedPreviews -> agentOpenedDevices.ts:88)
  useEffect(() => watchEnvironmentDevices(GOAT2_ENVIRONMENT_ID), []);

  // ratchet-allow react-effect-hooks -- wires app-lifetime browser surface, right-panel close, desktop link/agent-tab, forwarded shortcuts, host card-finish cleanup, and host agent_cursor/settings subscriptions
  useEffect(() => {
    let previousCards = (client?.getSnapshot().state.cards ?? NO_CARDS) as Readonly<Record<string, HostCardLifecycle>>;
    const openHandoffsByThread = new Map<string, boolean>();
    const syncHandoffCompletion = () => {
      if (!client) return;
      const threads = client.getSnapshot().state?.threads;
      if (!threads) return;
      const seenThreads = new Set<string>();
      for (const [tid, threadView] of Object.entries(threads)) {
        seenThreads.add(tid);
        const hasOpenHandoff = deriveThread(threadView).openRequests.some((req) => req.kind === "handoff");
        if (openHandoffsByThread.get(tid) === true && !hasOpenHandoff) {
          for (const tabId of explicitTakeoverTabIdsForThread(tid)) {
            noteExplicitBrowserTakeover(tid, tabId, false);
            void clearDesktopExplicitHumanTakeover(tabId);
          }
        }
        openHandoffsByThread.set(tid, hasOpenHandoff);
      }
      // B-P1-7: Release any explicit browser takeover latch for threads evicted/unsubscribed from host state.
      for (const trackedTid of [...openHandoffsByThread.keys()]) {
        if (seenThreads.has(trackedTid)) continue;
        openHandoffsByThread.delete(trackedTid);
        for (const tabId of explicitTakeoverTabIdsForThread(trackedTid)) {
          noteExplicitBrowserTakeover(trackedTid, tabId, false);
          void clearDesktopExplicitHumanTakeover(tabId);
        }
      }
    };
    syncHandoffCompletion();
    const unsubscribeCards = client?.subscribe(() => {
      syncHandoffCompletion();
      const after = (client.getSnapshot().state.cards ?? NO_CARDS) as Readonly<Record<string, HostCardLifecycle>>;
      if (after === previousCards) return;
      const before = previousCards;
      previousCards = after;
      closeFinishedAgentBrowserTabs(before, after);
    });
    const unsubscribeCursors = client ? subscribeHostAgentCursors(client) : undefined;
    // Tabs a thread on another machine opens there arrive in its screen_run cells, with or without the desktop bridge;
    // without the bridge (hosted web over WS) the host's own threads' tabs arrive the same way (Track 6A-3).
    const unsubscribeRemoteTabs = client
      ? watchRemoteBrowserTabs(client, { includeHostThreads: previewBridge === null })
      : undefined;
    const unsubscribeHoldCursors = client?.subscribeBrowserOwners((event) => {
      if (event.type === "browser_tab_owner" && event.closed) {
        const previous = usePersonHeldBrowserTabs.getState().owners[event.tabId];
        if (!previous || event.sequence > previous.sequence) {
          useAgentBrowserSessions.getState().close(event.tabId, event.threadId);
        }
      }
      noteBrowserOwner(event);
    });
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
      // Cmd/Ctrl+R and Cmd/Ctrl+Shift+R with focus in the Browser panel's chrome reload its page, never the GOAT
      // window; a chord the person bound to a command stays theirs. Without the desktop bridge (hosted web) there is no
      // page here to reload, and the web browser keeps its own reload keys.
      if (previewBridge) {
        handleBrowserReloadShortcut(event, {
          browserFocused: isBrowserSurfaceFocused(),
          claimedByKeybinding: (keys) => {
            const command = resolveCommandForKeyboardEvent(keys, { platform: navigator.platform, terminalFocus: false });
            return command !== null && command !== "preview.refresh";
          },
          dispatch: dispatchPreviewAction,
        });
      }
    };
    window.addEventListener("keydown", onWindowKeyDown);
    const unsubscribeCursorSettings = client ? subscribeHostAgentCursorSettings(client) : undefined;
    const bridge = previewBridge;
    if (!bridge) {
      return () => {
        window.removeEventListener("keydown", onWindowKeyDown);
        unsubscribeCards?.();
        unsubscribeRemoteTabs?.();
        unsubscribeSettings?.();
        unsubscribeCursors?.();
        unsubscribeHoldCursors?.();
        unsubscribeCursorSettings?.();
      };
    }
    const activities = new Map<string, ReturnType<typeof createCaptureActivity>>();
    const unsubscribeState = bridge.onStateChange((runtimeTabId, state) => {
      if (!useShownBrowserTabs.getState().shown.has(runtimeTabId)) return;
      const entries = hostedBrowserTabs(useGoat2BrowserTabsStore.getState().byThreadKey, useShownBrowserTabs.getState().shown, openBrowserTabIds);
      const entry = entries.find((candidate) => candidate.runtimeTabId === runtimeTabId);
      if (!entry) return;
      const activity = activities.get(runtimeTabId) ?? createCaptureActivity(runtimeTabId);
      activities.set(runtimeTabId, activity);
      if (typeof state.capturing === "boolean") activity.update(state.capturing);
      const projected = projectDesktopState(state);
      notePersonInput(entry.threadRef.threadId, runtimeTabId, projected.controller);
      applyPreviewDesktopState(entry.threadRef, entry.tab.tabId, projected);
      if (projected.navStatus._tag !== "Idle") {
        useAgentBrowserSessions.getState().updateUrl(runtimeTabId, projected.navStatus.url, projected.navStatus.title);
      }
    });
    // The chords the desktop forwards out of a focused page: the preview ones plus v1's layout chords from the person's
    // keybindings, Cmd+Shift+T only while a closed tab can come back (forwardedShortcuts.ts).
    let forwardedReopen: boolean | null = null;
    const sendForwardedShortcuts = (force: boolean) => {
      const canReopen = useClosedViewStore.getState().entries.length > 0;
      if (!force && canReopen === forwardedReopen) return;
      forwardedReopen = canReopen;
      void bridge.setForwardedShortcuts?.(forwardedPreviewShortcuts(DEFAULT_PREVIEW_FORWARDED_SHORTCUTS, getResolvedKeybindings(), canReopen)).catch(() => undefined);
    };
    sendForwardedShortcuts(true);
    const unsubscribeKeybindings = subscribeResolvedKeybindings(() => sendForwardedShortcuts(true));
    const unsubscribeClosedViews = useClosedViewStore.subscribe(() => sendForwardedShortcuts(false));
    const recordShown = (byTabId: ReturnType<typeof useBrowserSurfaceStore.getState>["byTabId"], previous: ReturnType<typeof useBrowserSurfaceStore.getState>["byTabId"] = {}) =>
      markShown(Object.entries(byTabId).flatMap(([tabId, presentation]) => (presentation?.visible && previous[tabId]?.visible !== true ? [tabId] : [])));
    recordShown(useBrowserSurfaceStore.getState().byTabId);
    const unsubscribeSurface = useBrowserSurfaceStore.subscribe((state, previous) => {
      if (state.byTabId !== previous.byTabId) recordShown(state.byTabId, previous.byTabId);
    });
    const unsubscribePanel = useRightPanelStore.subscribe((state, previous) => {
      if (state.byThreadKey === previous.byThreadKey) return;
      for (const [threadKey, before] of Object.entries(previous.byThreadKey)) {
        const after = state.byThreadKey[threadKey];
        if (after === before) continue;
        if (after === undefined) {
          const closedThreadRef = parseScopedThreadKey(threadKey);
          if (closedThreadRef) {
            clearThreadAgentCursors(closedThreadRef.threadId);
            for (const tabId of explicitTakeoverTabIdsForThread(closedThreadRef.threadId)) {
              noteExplicitBrowserTakeover(closedThreadRef.threadId, tabId, false);
              void clearDesktopExplicitHumanTakeover(tabId);
            }
          }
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
        // A person's close (the store counted a close action) is remembered for Cmd+Shift+T before the tab's page goes.
        rememberClosedBrowserTabs(threadKey, closed, state.closeRevisionByThreadKey[threadKey] !== previous.closeRevisionByThreadKey[threadKey], before.activeSurfaceId);
        const currentTabs = useGoat2BrowserTabsStore.getState().byThreadKey[threadKey]?.tabs ?? {};
        const threadRef = parseScopedThreadKey(threadKey);
        if (threadRef) {
          for (const tabId of closed) {
            const runtimeTabId = currentTabs[tabId]?.runtimeTabId ?? goat2RuntimeTabId(threadRef, tabId);
            activities.get(runtimeTabId)?.release();
            activities.delete(runtimeTabId);
          }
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
      unsubscribeCards?.();
      unsubscribeRemoteTabs?.();
      unsubscribeSettings?.();
      unsubscribeCursors?.();
      unsubscribeHoldCursors?.();
      unsubscribeCursorSettings?.();
      unsubscribeSurface();
      unsubscribePanel();
      unsubscribeLinks();
      unsubscribeAgentTabs();
      unsubscribeKeybindings();
      unsubscribeClosedViews();
      unsubscribeState();
      for (const activity of activities.values()) activity.release();
    };
  }, [client]);
}

export function Goat2BrowserHost() {
  return <AppAtomRegistryProvider><Goat2BrowserHostContent /></AppAtomRegistryProvider>;
}

/** A browser tab this window draws, as a card can show it (GOAT 1 NativeBrowserPicture.tsx useHostedTab:47-72 @916b5ccc1b2). */
export interface Goat2HostedBrowserTab {
  readonly threadId: string;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly overlay: DesktopPreviewOverlay | null;
}

/**
 * The hosted webview of a thread's browser tab, found by the tab's id or its runtime id: null without the desktop
 * bridge, and null while the tab is not hosted here (not shown yet, closed, or hibernated), so a card never holds a
 * tab this window does not draw.
 */
export function useGoat2HostedBrowserTab(threadId: string | undefined, tabId: string | undefined): Goat2HostedBrowserTab | null {
  const byThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const { shown, hibernated } = useShownBrowserTabs();
  // Re-render when surfaces open or close: a tab closed in its thread's right panel is no longer hosted.
  useRightPanelStore((state) => state.byThreadKey);
  const entry = !previewBridge || !threadId || !tabId ? undefined : hostedBrowserTabs(byThreadKey, shown, openBrowserTabIds).find(
    (candidate) =>
      candidate.threadRef.environmentId === GOAT2_ENVIRONMENT_ID &&
      candidate.threadRef.threadId === threadId &&
      (candidate.tab.tabId === tabId || candidate.runtimeTabId === tabId) &&
      !hibernated.has(candidate.runtimeTabId),
  );
  if (!entry || !threadId) return null;
  return {
    threadId,
    tabId: entry.tab.tabId,
    runtimeTabId: entry.runtimeTabId,
    overlay: byThreadKey[scopedThreadKey(entry.threadRef)]?.desktopByTabId[entry.tab.tabId] ?? null,
  };
}

/** The fields of hosted tabs' thread cards that the warmth decision reads, as one string ("" when no tab has a card). */
function hostedTabCardKey(cards: Readonly<Record<string, unknown>>, tabs: ReadonlyArray<{ readonly threadRef: { readonly environmentId: string; readonly threadId: string } }>): string {
  let key = "";
  for (const { threadRef } of tabs) {
    if (threadRef.environmentId !== GOAT2_ENVIRONMENT_ID || threadKeyParts(threadRef.threadId)) continue;
    const card = cards[threadRef.threadId] as { status: string; activeRunId?: unknown; machine?: unknown } | undefined;
    if (card) key += threadRef.threadId + "\0" + card.status + "\0" + String(card.activeRunId ?? "") + "\0" + (card.machine ? "m" : "") + "\n";
  }
  return key;
}

function Goat2BrowserHostContent() {
  useBrowserHostLifetime();
  const client = useOptionalHostClient();
  const byThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const { shown, requests, hibernated } = useShownBrowserTabs();
  const surfaces = useBrowserSurfaceStore(useShallow((state) => Object.fromEntries(
    Object.entries(state.byTabId).map(([tabId, presentation]) => [tabId, presentation?.visible === true]),
  )));
  const activities = useBrowserSurfaceStore((state) => state.activityByTabId);
  const [clockTick, setClockTick] = useState(0);
  // Re-render when surfaces open or close so a closed tab's guest unmounts cleanly.
  useRightPanelStore((state) => state.byThreadKey);
  const defaultProfileId = useBrowserDefaults().profileId;
  const tabs = hostedBrowserTabs(byThreadKey, shown, openBrowserTabIds);
  // PERF-P0-05: only the cards of threads with a hosted tab decide warmth (idle, no active run, local), so the host
  // re-renders when one of those changes, not on every card change.
  const tabCardKey = useSyncExternalStore(client ? client.subscribe : NOOP_SUBSCRIBE, () => hostedTabCardKey(client?.getSnapshot().state.cards ?? NO_CARDS, tabs), () => "");
  const cards = tabCardKey === "" ? NO_CARDS : client?.getSnapshot().state.cards ?? NO_CARDS;
  const now = Date.now();
  const recordings = useActiveBrowserRecordingTabIds();
  // SB-09: fewer warm idle guests, for less time, while this machine's memory is pressed.
  const memoryTone = browserMemoryToneStore(client);
  const limits = browserWarmLimits(useSyncExternalStore(memoryTone.subscribe, memoryTone.getSnapshot, () => null));
  const candidates = tabs.map(({ threadRef, tab, runtimeTabId }) => {
    const request = requests.get(runtimeTabId) ?? { version: 0, at: now };
    const overlay = byThreadKey[scopedThreadKey(threadRef)]?.desktopByTabId[tab.tabId];
    const card = threadRef.environmentId === GOAT2_ENVIRONMENT_ID && !threadKeyParts(threadRef.threadId)
      ? (cards as Record<string, { status: string; activeRunId?: unknown; machine?: unknown }>)[threadRef.threadId] : undefined;
    const surface = surfaces[runtimeTabId];
    const updated = overlay?.updatedAt ? Date.parse(overlay.updatedAt) : NaN;
    const known = !!overlay && overlay.hasWebContents && overlay.captureKnown && overlay.responsivenessKnown && Number.isFinite(updated) && !!card && !card.machine && (card.status === "idle" || card.status === "failed") && !card.activeRunId;
    return { runtimeTabId, requestVersion: request.version, requestedAt: request.at, lastActivityAt: Math.max(request.at, Number.isFinite(updated) ? updated : 0), readiness: known ? "knownIdle" as const : "unknown" as const, protected: surface === true || (activities[runtimeTabId] ?? 0) > 0 || recordings.has(runtimeTabId) || !!overlay && (overlay.loading || overlay.audible || overlay.downloading === true || overlay.pictureInPicture || overlay.unresponsive || overlay.capturing || overlay.controller !== "none") };
  });
  const warm = selectWarmBrowserTabIds({ now, candidates, ...limits });
  const overWarmCap = candidates.length > limits.softCap;
  const deadlines = candidates.flatMap((candidate) => candidate.readiness === "knownIdle" && !candidate.protected ? [candidate.lastActivityAt + limits.idleTtlMs, ...(overWarmCap ? [candidate.requestedAt + BROWSER_REQUEST_GRACE_MS] : [])].filter((deadline) => deadline > now) : []);
  const deadline = deadlines.length ? Math.min(...deadlines) : null;
  // ratchet-allow react-effect-hooks -- schedules a window timer to re-evaluate warm browser tab deadlines for idle hibernation
  useEffect(() => {
    if (deadline === null) return;
    const timer = window.setTimeout(
      () => setClockTick((value) => value + 1),
      Math.min(2_147_483_647, Math.max(0, deadline - Date.now())),
    );
    return () => window.clearTimeout(timer);
  }, [deadline, clockTick]);
  if (!previewBridge) return null;
  return (
    <div className="contents" data-electron-browser-host data-goat2-browser-host>
        <BrowserPermissionDock />
        <BrowserPromptDock />
        <BrowserDownloadsTracker />
        {tabs.filter(({ runtimeTabId }) => !hibernated.has(runtimeTabId)).map(({ threadRef, tab, runtimeTabId, viewport, zoomFactor, audioMuted, colorScheme }) => {
          const requestVersion = requests.get(runtimeTabId)?.version ?? 0;
          const canHibernate = () => {
            const currentRequest = useShownBrowserTabs.getState().requests.get(runtimeTabId);
            const currentSurface = useBrowserSurfaceStore.getState();
            const overlay = useGoat2BrowserTabsStore.getState().byThreadKey[scopedThreadKey(threadRef)]?.desktopByTabId[tab.tabId];
            const card = threadRef.environmentId === GOAT2_ENVIRONMENT_ID && !threadKeyParts(threadRef.threadId)
              ? client?.getSnapshot().state.cards[threadRef.threadId] : undefined;
            const updated = overlay?.updatedAt ? Date.parse(overlay.updatedAt) : NaN;
            return currentRequest?.version === requestVersion &&
              !currentSurface.byTabId[runtimeTabId]?.visible && !(currentSurface.activityByTabId[runtimeTabId] ?? 0) &&
              !readActiveBrowserRecordingTabIds().has(runtimeTabId) && !!overlay && overlay.hasWebContents && overlay.captureKnown && overlay.responsivenessKnown &&
              Number.isFinite(updated) && updated >= (currentRequest?.at ?? Number.POSITIVE_INFINITY) && !overlay.loading && !overlay.audible && overlay.downloading !== true && !overlay.pictureInPicture &&
              !overlay.unresponsive && !overlay.capturing && overlay.controller === "none" && !!card && !card.machine &&
              !card.activeRunId && (card.status === "idle" || card.status === "failed");
          };
          const canRemainHibernated = () => {
            const currentRequest = useShownBrowserTabs.getState().requests.get(runtimeTabId);
            const currentSurface = useBrowserSurfaceStore.getState();
            const overlay = useGoat2BrowserTabsStore.getState().byThreadKey[scopedThreadKey(threadRef)]?.desktopByTabId[tab.tabId];
            const card = threadRef.environmentId === GOAT2_ENVIRONMENT_ID && !threadKeyParts(threadRef.threadId)
              ? client?.getSnapshot().state.cards[threadRef.threadId] : undefined;
            return currentRequest?.version === requestVersion &&
              !currentSurface.byTabId[runtimeTabId]?.visible && !(currentSurface.activityByTabId[runtimeTabId] ?? 0) &&
              !readActiveBrowserRecordingTabIds().has(runtimeTabId) && !!overlay && !overlay.loading && !overlay.audible && overlay.downloading !== true &&
              !overlay.pictureInPicture && !overlay.capturing && !overlay.unresponsive && overlay.controller === "none" &&
              !!card && !card.machine && !card.activeRunId && (card.status === "idle" || card.status === "failed");
          };
          return (
            <HostedBrowserWebview
              key={runtimeTabId}
              threadRef={threadRef}
              tabId={tab.tabId}
              runtimeTabId={runtimeTabId}
              initialUrl={tab.url}
              viewport={viewport}
              fixedAgentViewport={agentOwnedTabs.has(runtimeTabId) && viewport._tag !== "fill"}
              pictureInPicture={false}
              profileId={tab.profileId ?? defaultProfileId}
              zoomFactor={zoomFactor}
              hibernationRequested={!warm.has(runtimeTabId)}
              warmthVersion={requestVersion}
              canHibernate={canHibernate}
              canRemainHibernated={canRemainHibernated}
              preservedDefaults={{ zoomFactor, audioMuted, colorScheme }}
              onHibernateResult={(version, success) => {
                const state = useShownBrowserTabs.getState();
                if (state.requests.get(runtimeTabId)?.version !== version) return;
                if (!success) { markShown([runtimeTabId]); return; }
                if (!canRemainHibernated()) {
                  markShown([runtimeTabId]);
                  return;
                }
                useShownBrowserTabs.setState({ hibernated: new Set([...state.hibernated, runtimeTabId]) });
              }}
            />
          );
        })}
    </div>
  );
}
