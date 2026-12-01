// GOAT 2 Browser tab body (P3-B; plan D7-D9). The role of v1 apps/web/src/components/preview/PreviewView.tsx
// @916b5ccc1b2: renders the lifted PreviewChromeRow (Back / Forward / Refresh-Stop + PreviewAddressBar + Capture +
// PreviewMoreMenu + Ask), the lifted BrowserSurfaceSlot (where Goat2BrowserHost places the tab's <webview>),
// ZoomIndicator, and PreviewUnreachable load-failure recovery surface.
import { FILL_PREVIEW_VIEWPORT, type ScopedThreadRef } from "@goat/contracts";
import { resolveAddressBarInput, resolveSearchUrlTemplate } from "@goat/shared/preview";
import { useEffect, useEffectEvent, useState } from "react";

import { BrowserSurfaceSlot } from "../../../browser/BrowserSurfaceSlot";
import { useBrowserDefaults } from "../../../browser/browserDefaults";
import {
  findActiveBrowserRecordingRuntimeTabId,
  useActiveBrowserRecordingTabIds,
} from "../../../browser/browserRecording";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { commitBrowserViewportChange } from "../../../browser/browserViewportActions";
import { resolveResponsiveBrowserViewportSize } from "../../../browser/browserViewportLayout";
import { openEnvironmentUrlExternally } from "../../../browser/openEnvironmentUrl";
import { useBrowserLayoutZoomFactor } from "../../../browser/useBrowserLayoutZoomFactor";
import { PreviewChromeRow } from "../../../components/preview/PreviewChromeRow";
import {
  desktopPreviewAction,
  subscribePreviewAction,
  type PreviewAction,
} from "../../../components/preview/previewActionBus";
import { previewBridge } from "../../../components/preview/previewBridge";
import { reportPreviewAddressError } from "../../../components/preview/previewAddressError";
import { previewNavigationStatus } from "../../../components/preview/previewEmptyStateLogic";
import { Button } from "../../../components/ui/button";
import { ToastProvider } from "../../../components/ui/toast";
import { useHasAppRootToastProvider } from "../V1AppRootOverlay";
import { getClientSettings } from "../../../hooks/useSettings";
import { randomUUID } from "../../../lib/utils";
import { type RightPanelSurface, useRightPanelStore } from "../../../rightPanelStore";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import {
  BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
  recordVisitForThread,
  useThreadRecentHistory,
} from "../../browserHistoryStore";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  resolveGoat2RuntimeTabId,
  useGoat2ThreadBrowser,
} from "../../previewStateStore";
import { goat2RuntimeTabId } from "./Goat2BrowserHost";
import { PreviewMoreMenu, type PreviewMoreMenuActions } from "./PreviewMoreMenu";
import { PreviewUnreachable } from "./PreviewUnreachable";
import { ZoomIndicator } from "./ZoomIndicator";
import { handlePreviewCapture } from "./previewCapture";

/** The page Ask hands to the thread's composer. */
export interface Goat2BrowserAskPage {
  readonly url: string;
  readonly title: string;
}

const FALLBACK_RESPONSIVE_VIEWPORT_SIZE = { width: 1024, height: 768 } as const;

function resolveDesktopMenuPreviewAction(action: string): PreviewAction | undefined {
  const mapped = desktopPreviewAction(action);
  if (mapped) return mapped;
  switch (action) {
    case "preview.refresh":
    case "refresh":
      return "refresh";
    case "preview.back":
    case "back":
      return "back";
    case "preview.forward":
    case "forward":
      return "forward";
    case "focus-url":
    case "zoom-in":
    case "zoom-out":
    case "reset-zoom":
      return action;
    default:
      return undefined;
  }
}

interface V1BrowserTabProps {
  readonly threadRef: ScopedThreadRef;
  /** The surface's preview resource id; null for the "browser:new" placeholder. */
  readonly tabId: string | null;
  /** The panel is open with this tab active (v1 PreviewViewProps.visible). */
  readonly visible: boolean;
  /** The thread's right panel surfaces (address bar tab results). */
  readonly surfaces: ReadonlyArray<RightPanelSurface>;
  /** Ask about this page in the thread's composer; absent when there is no composer (Ask is hidden). */
  readonly onAsk?: ((page: Goat2BrowserAskPage) => void) | undefined;
}

// v1's app root provides appAtomRegistry to atom hooks; GOAT 2's does not, so the tab provides it (as V1ThreadTerminal
// does) for useActiveBrowserRecordingTabIds, which reads the index browserRecording.ts publishes there.
export function V1BrowserTab(props: V1BrowserTabProps) {
  return (
    <AppAtomRegistryProvider>
      <V1BrowserTabBody {...props} />
    </AppAtomRegistryProvider>
  );
}

function V1BrowserTabBody(props: V1BrowserTabProps) {
  const { threadRef, tabId, visible } = props;
  const hasAppRootToast = useHasAppRootToastProvider();
  const browser = useGoat2ThreadBrowser(threadRef);
  const recentHistoryEntries = useThreadRecentHistory(
    threadRef,
    BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
  );
  const tab = tabId ? (browser.tabs[tabId] ?? null) : null;
  const runtimeTabId = resolveGoat2RuntimeTabId(threadRef, tab, goat2RuntimeTabId, tabId);
  // v1 PreviewView.tsx:127, :162-167.
  const activeRecordingTabIds = useActiveBrowserRecordingTabIds();
  const recordingRuntimeTabId =
    tabId && runtimeTabId
      ? activeRecordingTabIds.has(runtimeTabId)
        ? runtimeTabId
        : findActiveBrowserRecordingRuntimeTabId(threadRef, tabId)
      : null;
  const desktopOverlay = tabId ? (browser.desktopByTabId[tabId] ?? null) : null;
  const snapshot = tab
    ? goat2PreviewSnapshot(threadRef.threadId, tab, null, tabId ? browser.viewportByTabId[tabId] : undefined)
    : null;
  // v1 PreviewView.tsx:192-211.
  const layoutZoomFactor = useBrowserLayoutZoomFactor(desktopOverlay?.zoomFactor ?? 1);
  const navStatus = previewNavigationStatus(snapshot, desktopOverlay?.navStatus);
  const url = navStatus._tag === "Idle" ? "" : navStatus.url;
  const loading = navStatus._tag === "Loading" || (desktopOverlay?.loading ?? false);
  const canGoBack = desktopOverlay?.canGoBack ?? snapshot?.canGoBack ?? false;
  const canGoForward = desktopOverlay?.canGoForward ?? snapshot?.canGoForward ?? false;
  const refreshDisabled = navStatus._tag === "Idle";
  const showEmptyState = navStatus._tag === "Idle";
  const isUnreachable = navStatus._tag === "LoadFailed"; // v1 :199
  const viewport = snapshot?.viewport ?? FILL_PREVIEW_VIEWPORT;
  const browserDefaults = useBrowserDefaults();
  const panelRect = useBrowserSurfaceStore((state) =>
    runtimeTabId ? (state.byTabId[runtimeTabId]?.rect ?? null) : null,
  );
  // v1 focusUrlNonce: a new tab's address bar takes focus when it opens, and preview.focusUrl increments it.
  const [focusUrlNonce, setFocusUrlNonce] = useState<number | undefined>(() =>
    tabId === null ? 1 : undefined,
  );

  const navigateToResolvedUrl = async (resolvedUrl: string) => {
    if (tab && runtimeTabId && previewBridge) {
      await previewBridge.navigate(runtimeTabId, resolvedUrl);
      return;
    }
    // No page yet: the tab starts at this URL once the host attaches its guest.
    const nextTabId = tabId ?? randomUUID();
    openGoat2BrowserTab(threadRef, nextTabId, resolvedUrl);
    if (tabId === null) useRightPanelStore.getState().openBrowser(threadRef, nextTabId);
  };
  const handleSubmitUrl = async (next: string) => {
    try {
      const resolved = resolveAddressBarInput(next, resolveSearchUrlTemplate(getClientSettings()));
      await navigateToResolvedUrl(resolved);
      recordVisitForThread(threadRef, resolved);
    } catch (error) {
      reportPreviewAddressError(error);
    }
  };
  const handleRefresh = () => {
    if (previewBridge && runtimeTabId) void previewBridge.refresh(runtimeTabId).catch(() => undefined);
  };
  const handleStopLoading = () => {
    if (runtimeTabId) void previewBridge?.stopLoading?.(runtimeTabId).catch(() => undefined);
  };
  const canStopLoading = Boolean(previewBridge?.stopLoading);
  const handleBack = () => {
    if (previewBridge && runtimeTabId) void previewBridge.goBack(runtimeTabId).catch(() => undefined);
  };
  const handleForward = () => {
    if (previewBridge && runtimeTabId) void previewBridge.goForward(runtimeTabId).catch(() => undefined);
  };
  const handleZoomIn = () => {
    if (previewBridge && runtimeTabId) void previewBridge.zoomIn(runtimeTabId).catch(() => undefined);
  };
  const handleZoomOut = () => {
    if (previewBridge && runtimeTabId) void previewBridge.zoomOut(runtimeTabId).catch(() => undefined);
  };
  const handleResetZoom = () => {
    if (previewBridge && runtimeTabId) void previewBridge.resetZoom(runtimeTabId).catch(() => undefined);
  };
  const handleHardReload = () => {
    if (previewBridge && runtimeTabId) void previewBridge.hardReload(runtimeTabId).catch(() => undefined);
  };
  const handleOpenDevTools = () => {
    if (previewBridge && runtimeTabId) void previewBridge.openDevTools(runtimeTabId).catch(() => undefined);
  };
  const handleToggleAudioMuted = () => {
    if (previewBridge && runtimeTabId) {
      void previewBridge
        .setAudioMuted(runtimeTabId, !(desktopOverlay?.audioMuted ?? false))
        .catch(() => undefined);
    }
  };
  const handleToggleDeviceToolbar = () => {
    if (!runtimeTabId || !tabId) return;
    const target = { threadRef, tabId, runtimeTabId };
    if (viewport._tag !== "fill") {
      void commitBrowserViewportChange(target, FILL_PREVIEW_VIEWPORT).catch(() => undefined);
      return;
    }
    const nextViewport =
      browserDefaults.viewport._tag !== "fill"
        ? browserDefaults.viewport
        : ({
            _tag: "freeform",
            ...(panelRect
              ? resolveResponsiveBrowserViewportSize(panelRect, layoutZoomFactor)
              : FALLBACK_RESPONSIVE_VIEWPORT_SIZE),
          } as const);
    void commitBrowserViewportChange(target, nextViewport).catch(() => undefined);
  };
  const handleOpenInBrowser = () => {
    if (!url) return;
    void openEnvironmentUrlExternally(threadRef.environmentId, url);
  };
  const handleCapture = (record: boolean) =>
    handlePreviewCapture({ bridge: previewBridge, runtimeTabId, tabId, threadRef, recordingRuntimeTabId }, record);

  const onPreviewAction = useEffectEvent((action: PreviewAction) => {
    switch (action) {
      case "refresh":
        handleRefresh();
        return;
      case "back":
        handleBack();
        return;
      case "forward":
        handleForward();
        return;
      case "focus-url":
        setFocusUrlNonce((value) => (value ?? 0) + 1);
        return;
      case "zoom-in":
        handleZoomIn();
        return;
      case "zoom-out":
        handleZoomOut();
        return;
      case "reset-zoom":
        handleResetZoom();
        return;
      case "find":
      case "toggle-panel":
        return;
    }
  });
  // ratchet-allow react-effect-hooks -- subscribes to preview action bus and desktop menu-action IPC while this browser tab is visible
  useEffect(() => {
    if (!visible) return;
    const unsubscribeAction = subscribePreviewAction((action) => onPreviewAction(action));
    const unsubscribeGoat2Menu = window.goat2Desktop?.onMenuAction?.((action) => {
      const previewAction = resolveDesktopMenuPreviewAction(action);
      if (previewAction) onPreviewAction(previewAction);
    });
    const unsubscribeDesktopMenu = window.desktopBridge?.onMenuAction?.((action) => {
      const previewAction = resolveDesktopMenuPreviewAction(action);
      if (previewAction) onPreviewAction(previewAction);
    });
    return () => {
      unsubscribeAction();
      unsubscribeGoat2Menu?.();
      unsubscribeDesktopMenu?.();
    };
  }, [visible]);

  const activateAddressTab = (targetTabId: string) => {
    const surface = props.surfaces.find((entry) => entry.kind === "preview" && entry.resourceId === targetTabId);
    if (!surface || !browser.tabs[targetTabId]) return false;
    useRightPanelStore.getState().activateSurface(threadRef, surface.id);
    return true;
  };
  const addressTabs = props.surfaces.flatMap((surface) => {
    if (surface.kind !== "preview" || !surface.resourceId) return [];
    const entry = browser.tabs[surface.resourceId];
    if (!entry) return [];
    const session = goat2PreviewSnapshot(
      threadRef.threadId,
      entry,
      browser.desktopByTabId[surface.resourceId] ?? null,
      undefined,
    );
    if (session.navStatus._tag === "Idle") return [];
    return [{ tabId: session.tabId, url: session.navStatus.url, title: session.navStatus.title }];
  });

  const moreMenuActions: PreviewMoreMenuActions = {
    hardReload: handleHardReload,
    openDevTools: handleOpenDevTools,
    zoomIn: handleZoomIn,
    zoomOut: handleZoomOut,
    resetZoom: handleResetZoom,
    toggleAudioMuted: handleToggleAudioMuted,
  };
  const moreMenu = previewBridge && tabId ? (
    <PreviewMoreMenu
      enabled={runtimeTabId !== null && (desktopOverlay?.hasWebContents ?? false)}
      actions={moreMenuActions}
      zoomFactor={desktopOverlay?.zoomFactor ?? 1}
      audioMuted={desktopOverlay?.audioMuted ?? false}
      deviceToolbarVisible={viewport._tag !== "fill"}
      onToggleDeviceToolbar={handleToggleDeviceToolbar}
    />
  ) : null;
  const onAsk = props.onAsk;
  const ask = onAsk ? (
    <Button
      variant="secondary"
      size="xs"
      className="shrink-0 rounded-full px-2.5 before:rounded-full"
      type="button"
      disabled={url === ""}
      data-browser-ask=""
      onClick={() => {
        if (url === "") return;
        onAsk({ url, title: navStatus._tag === "Idle" ? "" : navStatus.title });
      }}
    >
      Ask
    </Button>
  ) : null;
  const trailingActions = moreMenu || ask ? (
    <>
      {moreMenu}
      {ask}
    </>
  ) : null;

  return (
    <div className="flex min-h-0 flex-1 flex-col bg-background" data-preview-view data-goat2-browser-tab={tabId ?? "new"}>
      <PreviewChromeRow
        addressKey={runtimeTabId ?? JSON.stringify([threadRef.environmentId, threadRef.threadId, "new"])}
        threadRef={threadRef}
        tabId={tabId}
        tabs={addressTabs}
        history={recentHistoryEntries}
        onActivateTab={activateAddressTab}
        url={url}
        loading={loading}
        canGoBack={canGoBack}
        canGoForward={canGoForward}
        refreshDisabled={refreshDisabled}
        focusUrlNonce={focusUrlNonce}
        onBack={handleBack}
        onForward={handleForward}
        onRefresh={handleRefresh}
        onStopLoading={canStopLoading ? handleStopLoading : undefined}
        onSubmit={(next) => void handleSubmitUrl(next)}
        onInvalidInput={(next) => void handleSubmitUrl(next)}
        onOpenInBrowser={tabId && url ? handleOpenInBrowser : undefined}
        onCapture={previewBridge && tabId ? handleCapture : undefined}
        captureDisabled={!desktopOverlay || isUnreachable}
        recording={recordingRuntimeTabId !== null}
        trailingActions={trailingActions}
      />
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {runtimeTabId && snapshot && !showEmptyState ? (
          previewBridge ? (
            <BrowserSurfaceSlot
              key={runtimeTabId}
              tabId={runtimeTabId}
              visible={visible && !isUnreachable}
              className="absolute inset-0 h-full w-full"
            />
          ) : (
            <div className="flex h-full items-center justify-center p-8 text-center">
              <p className="max-w-sm text-sm text-muted-foreground">
                This tab is open in the GOAT desktop app.
              </p>
            </div>
          )
        ) : null}
        {snapshot && desktopOverlay ? (
          <ZoomIndicator zoomFactor={desktopOverlay.zoomFactor} />
        ) : null}
        {navStatus._tag === "LoadFailed" ? (
          <div className="absolute inset-0 z-10 bg-background">
            <PreviewUnreachable
              url={navStatus.url}
              code={navStatus.code}
              description={navStatus.description}
              onReload={handleRefresh}
            />
          </div>
        ) : null}
      </div>
      {visible && !hasAppRootToast ? <ToastProvider /> : null}
    </div>
  );
}
