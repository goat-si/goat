import { useLatestRef, useStableCallback } from "../lib/useLatest";
import { useWebT, webT } from "../i18n/index";
// GOAT 2 right-panel Browser tab body.
// Renders navigation and address bar chrome (with trailing menu and Ask button), mounts the
// browser surface slot with DOM overlays above the <webview> (live <AgentCursor /> and Cmd+F
// find bar), and shows zoom and unreachable-page recovery states.
import {
  FILL_PREVIEW_VIEWPORT,
  INCOGNITO_BROWSER_PROFILE_ID,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { resolveAddressBarInput } from "@goat2/client/runtime/shared/preview";
import { resolveSearchUrlTemplate } from "./searchUrlTemplate";
import { useEffect, useEffectEvent, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";

import { BrowserSurfaceSlot } from "./BrowserSurfaceSlot";
import { useBrowserDefaults } from "./browserDefaults";
import {
  findActiveBrowserRecordingRuntimeTabId,
  useActiveBrowserRecordingTabIds,
} from "./browserRecording";
import { useBrowserSurfaceStore } from "./browserSurfaceStore";
import { commitBrowserViewportChange } from "./browserViewportActions";
import { resolveResponsiveBrowserViewportSize } from "./browserViewportLayout";
import { openEnvironmentUrlExternally } from "./openEnvironmentUrl";
import { useBrowserLayoutZoomFactor } from "./useBrowserLayoutZoomFactor";
import { browserTabOf } from "../lib/previewFocus";
import { PreviewChromeRow } from "../components/preview/PreviewChromeRow";
import {
  desktopPreviewAction,
  subscribePreviewAction,
  type PreviewAction,
} from "../components/preview/previewActionBus";
import {
  previewBridge,
  type Goat2PreviewAnnotationCapturedEvent,
  type Goat2PreviewPickStateEvent,
} from "../components/preview/previewBridge";
import { reportPreviewAddressError } from "../components/preview/previewAddressError";
import { previewNavigationStatus } from "../components/preview/previewEmptyStateLogic";
import { Button } from "../components/ui/button";
import { toastManager } from "../components/ui/toast";
import { AppToastProvider } from "../popup/AppToasts.tsx";
import { useHasAppRootToastProvider } from "../V1AppRootOverlay";
import { getClientSettings } from "../hooks/useSettings";
import { randomUUID } from "../lib/utils";
import { type RightPanelSurface, useRightPanelStore } from "../rightPanelStore";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import {
  BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
  recordVisitForThread,
  useThreadRecentHistory,
} from "../browserHistoryStore";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  resolveGoat2RuntimeTabId,
  useGoat2ThreadBrowser,
} from "../previewStateStore";
import { BrowserAgentCursorOverlay } from "./BrowserAgentCursorOverlay";
import { BrowserDownloadPill } from "./BrowserDownloadPill";
import { ThreadBrowserEnginePill } from "./ThreadBrowserEnginePill";
import { BrowserFindBar } from "./BrowserFindBar";
import { goat2RuntimeTabId } from "./browserRuntimeTabId";
import { PreviewMoreMenu, type PreviewMoreMenuActions } from "./PreviewMoreMenu";
import { PreviewUnreachable, SANDBOX_OFF_ERROR } from "./PreviewUnreachable";
import { resetPreviewAutoRetry } from "./previewAutoRetry.ts";
import { ZoomIndicator } from "./ZoomIndicator";
import { PanelZoomControl } from "../rightPanel/PanelZoomControl";
import { handlePreviewCapture } from "./previewCapture";
import { addThreadPreviewAnnotation } from "./threadPreviewAnnotations";
import { useAgentBrowserSessions } from "../preview-sessions/agentBrowserSessions";
import { useSpacePreviewThumbnailCapture } from "../preview/spaceThumbnailCapture";
import { useOptionalHostClient } from "../host/HostProvider";
import { deriveThread } from "../host/store";
import {
  clearDesktopExplicitHumanTakeover,
  noteExplicitBrowserTakeover,
  useExplicitTakeoverTabs,
} from "./personHold";
import { useLocalMachineName } from "./localMachineName";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { RemoteBrowserLiveView, useHostBrowserThread, useRemoteBrowserThread } from "./RemoteBrowserLiveView";
import "../i18n/groups/drawerView.ts";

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
    case "preview.find":
    case "find":
      return "find";
    case "focus-url":
    case "zoom-in":
    case "zoom-out":
    case "reset-zoom":
      return action;
    default:
      return undefined;
  }
}

/** A zoom chord forwarded out of a page is for that page's tab, which holds the focus. */
function zoomedPage(action: PreviewAction): string | undefined {
  const zooms = action === "zoom-in" || action === "zoom-out" || action === "reset-zoom";
  return zooms ? browserTabOf(document.activeElement) : undefined;
}

interface V1BrowserTabProps {
  readonly threadRef: ScopedThreadRef;
  /** The surface's preview resource id; null for the "browser:new" placeholder. */
  readonly tabId: string | null;
  /** True while the right panel is open with this tab active. */
  readonly visible: boolean;
  /** The thread's right panel surfaces (address bar tab suggestions). */
  readonly surfaces: ReadonlyArray<RightPanelSurface>;
  /** Ask about this page in the thread's composer; absent when there is no composer (Ask is hidden). */
  readonly onAsk?: ((page: Goat2BrowserAskPage) => void) | undefined;
}

export function V1BrowserTab(props: V1BrowserTabProps) {
  // A thread on another machine opens its tabs there: show that machine's live view, never a local <webview>.
  const remote = useRemoteBrowserThread(props.threadRef);
  // Without the desktop preview bridge (hosted web over WS) the host's own threads show the host's live view too.
  const hosted = useHostBrowserThread(props.threadRef);
  if (remote) {
    return <RemoteBrowserLiveView threadRef={props.threadRef} tabId={props.tabId} visible={props.visible} thread={remote} />;
  }
  if (hosted) {
    return <RemoteBrowserLiveView threadRef={props.threadRef} tabId={props.tabId} visible={props.visible} thread={hosted} />;
  }
  return (
    <AppAtomRegistryProvider>
      <V1BrowserTabBody {...props} />
    </AppAtomRegistryProvider>
  );
}

function V1BrowserTabBody(props: V1BrowserTabProps) {
  const t = useWebT();
  const hostClient = useOptionalHostClient();
  const explicitTakeovers = useExplicitTakeoverTabs();
  const { threadRef, tabId, visible } = props;
  const hasAppRootToast = useHasAppRootToastProvider();
  const browser = useGoat2ThreadBrowser(threadRef);
  const recentHistoryEntries = useThreadRecentHistory(
    threadRef,
    BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
  );
  const tab = tabId ? (browser.tabs[tabId] ?? null) : null;
  const runtimeTabId = resolveGoat2RuntimeTabId(threadRef, tab, goat2RuntimeTabId, tabId);
  const agentTab = useAgentBrowserSessions((state) => runtimeTabId !== null && Boolean(state.sessions[runtimeTabId]));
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
  const layoutZoomFactor = useBrowserLayoutZoomFactor(desktopOverlay?.zoomFactor ?? 1);
  const navStatus = previewNavigationStatus(snapshot, desktopOverlay?.navStatus);
  const url = navStatus._tag === "Idle" ? "" : navStatus.url;
  const loading = navStatus._tag === "Loading" || (desktopOverlay?.loading ?? false);
  const canGoBack = desktopOverlay?.canGoBack ?? snapshot?.canGoBack ?? false;
  const canGoForward = desktopOverlay?.canGoForward ?? snapshot?.canGoForward ?? false;
  const refreshDisabled = navStatus._tag === "Idle";
  const showEmptyState = navStatus._tag === "Idle";
  const isUnreachable = navStatus._tag === "LoadFailed";
  const viewport = snapshot?.viewport ?? FILL_PREVIEW_VIEWPORT;
  const browserDefaults = useBrowserDefaults();
  const panelRect = useBrowserSurfaceStore((state) =>
    runtimeTabId ? (state.byTabId[runtimeTabId]?.rect ?? null) : null,
  );
  const [focusUrlNonce, setFocusUrlNonce] = useState<number | undefined>(() =>
    tabId === null || tab?.url === null ? 1 : undefined,
  );
  const [findOpen, setFindOpen] = useState(false);
  const [findFocusNonce, setFindFocusNonce] = useState(0);
  const [pickActive, setPickActive] = useState(false);
  const pickActiveRef = useLatestRef(pickActive);
  const pickSeqRef = useRef(0);
  const annotationBridge = previewBridge?.annotation;
  const canPick = Boolean(annotationBridge && tabId);
  const pickDisabled =
    !runtimeTabId ||
    !desktopOverlay ||
    !desktopOverlay.hasWebContents ||
    showEmptyState ||
    isUnreachable;
  const pickDisabledReason = isUnreachable
    ? t("browser.pageUnreachable")
    : showEmptyState
      ? t("browser.loadToAnnotate")
      : t("browser.waitingPage");

  useSpacePreviewThumbnailCapture({
    bridge: previewBridge,
    threadId: threadRef.threadId,
    tabId,
    runtimeTabId,
    url,
    visible,
    loading,
    settled: navStatus._tag === "Success",
    unreachable: isUnreachable,
    controller: desktopOverlay?.controller ?? "none",
  });

  const openFindBar = () => {
    if (!runtimeTabId || showEmptyState) return;
    setFindOpen(true);
    setFindFocusNonce((value) => value + 1);
  };

  const navigateToResolvedUrl = async (resolvedUrl: string) => {
    if (tab && tab.url !== null && runtimeTabId && previewBridge) {
      await previewBridge.navigate(runtimeTabId, resolvedUrl);
      return;
    }
    // No page loaded yet (either placeholder or newly created profile tab): preserve profileId and let the host mount.
    const nextTabId = tabId ?? randomUUID();
    openGoat2BrowserTab(threadRef, nextTabId, resolvedUrl, tab?.runtimeTabId, tab?.profileId);
    if (tabId === null) useRightPanelStore.getState().openBrowser(threadRef, nextTabId);
  };
  const handleSubmitUrl = async (next: string) => {
    try {
      const resolved = resolveAddressBarInput(next, resolveSearchUrlTemplate(getClientSettings()));
      if (runtimeTabId) resetPreviewAutoRetry(runtimeTabId);
      await navigateToResolvedUrl(resolved);
      recordVisitForThread(threadRef, resolved);
    } catch (error) {
      reportPreviewAddressError(error);
    }
  };
  const handleRefresh = () => {
    if (previewBridge && runtimeTabId) void previewBridge.refresh(runtimeTabId).catch(() => undefined);
  };
  const clearAutoRetryRef = useStableCallback((node: HTMLSpanElement | null) => {
    if (node && runtimeTabId) resetPreviewAutoRetry(runtimeTabId);
  });
  const handleStopLoading = () => {
    if (runtimeTabId) void previewBridge?.stopLoading?.(runtimeTabId).catch(() => undefined);
  };
  const canStopLoading = Boolean(previewBridge?.stopLoading);
  const handleBack = () => {
    if (previewBridge && runtimeTabId) {
      resetPreviewAutoRetry(runtimeTabId);
      void previewBridge.goBack(runtimeTabId).catch(() => undefined);
    }
  };
  const handleForward = () => {
    if (previewBridge && runtimeTabId) {
      resetPreviewAutoRetry(runtimeTabId);
      void previewBridge.goForward(runtimeTabId).catch(() => undefined);
    }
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
    if (previewBridge && runtimeTabId) {
      resetPreviewAutoRetry(runtimeTabId);
      void previewBridge.hardReload(runtimeTabId).catch(() => undefined);
    }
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
  const clearDataInput = {
    environmentId: threadRef.environmentId,
    ...(tab?.profileId !== undefined ? { profileId: tab.profileId } : {}),
    ...(tab?.profileId === INCOGNITO_BROWSER_PROFILE_ID ? { incognito: true } : {}),
    // An incognito tab clears its own in-memory partition (HostedBrowserWebview keys it by the tab id).
    ...(tab?.profileId === INCOGNITO_BROWSER_PROFILE_ID && runtimeTabId !== null ? { tabNonce: runtimeTabId } : {}),
  };
  const handleClearCookies = previewBridge?.clearCookies
    ? () => {
        const clearCookies = previewBridge?.clearCookies;
        if (!clearCookies) return;
        void Promise.resolve(clearCookies(clearDataInput)).then(
          () => {
            toastManager.add({ type: "success", title: t("browser.preview.cookiesCleared") });
          },
          (error) => {
            const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
            toastManager.add({ type: "error", title: t("browser.preview.clearCookiesFailed"), description: detail });
          },
        );
      }
    : undefined;
  const handleClearCache = previewBridge?.clearCache
    ? () => {
        const clearCache = previewBridge?.clearCache;
        if (!clearCache) return;
        void Promise.resolve(clearCache(clearDataInput)).then(
          () => {
            toastManager.add({ type: "success", title: t("browser.preview.cacheCleared") });
          },
          (error) => {
            const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
            toastManager.add({ type: "error", title: t("browser.preview.clearCacheFailed"), description: detail });
          },
        );
      }
    : undefined;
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
  const handleTogglePickElement = () => {
    if (!annotationBridge || !runtimeTabId || pickDisabled) return;
    const seq = ++pickSeqRef.current;
    if (pickActive) {
      setPickActive(false);
      void annotationBridge.cancelPick(runtimeTabId).catch(() => undefined);
      return;
    }
    const theme =
      typeof document !== "undefined" && document.documentElement.classList.contains("dark")
        ? "dark"
        : "light";
    const canSendAnnotation = Boolean(props.onAsk);
    void annotationBridge
      .startPick(runtimeTabId, { theme, sendEnabled: canSendAnnotation })
      .then(() => {
        if (pickSeqRef.current === seq) setPickActive(true);
      })
      .catch(() => {
        if (pickSeqRef.current !== seq) return;
        setPickActive(false);
        toastManager.add({
          type: "error",
          title: t("browser.pickerFailed"),
        });
      });
  };
  const onAnnotationCaptured = useEffectEvent((event: Goat2PreviewAnnotationCapturedEvent) => {
    if (event.tabId !== runtimeTabId) return;
    addThreadPreviewAnnotation(threadRef.threadId, event.annotation);
    toastManager.add({
      type: "success",
      title: event.screenshotFailed
        ? t("browser.elementAttachedNoThumbnail")
        : t("browser.annotationAttached"),
    });
  });
  const onPickStateChange = useEffectEvent((event: Goat2PreviewPickStateEvent) => {
    if (event.tabId !== runtimeTabId) return;
    pickSeqRef.current += 1;
    setPickActive(event.active);
  });
  // ratchet-allow react-effect-hooks -- subscribes to desktop element picker state and captured annotations for the active runtime tab
  useEffect(() => {
    if (!annotationBridge || !runtimeTabId) {
      setPickActive(false);
      return;
    }
    const offState = annotationBridge.onPickStateChange((event) => onPickStateChange(event));
    const offCaptured = annotationBridge.onCaptured((event) => onAnnotationCaptured(event));
    return () => {
      offState();
      offCaptured();
      if (pickActiveRef.current) {
        setPickActive(false);
        void annotationBridge.cancelPick(runtimeTabId).catch(() => undefined);
      }
    };
  }, [annotationBridge, runtimeTabId]);
  const canSendAnnotation = Boolean(props.onAsk);
  // ratchet-allow react-effect-hooks -- cancels active element picker when the browser tab is hidden or becomes unreachable, and syncs sendEnabled while active
  useEffect(() => {
    if (!pickActive) return;
    if (!visible || isUnreachable) {
      setPickActive(false);
      if (annotationBridge && runtimeTabId) {
        void annotationBridge.cancelPick(runtimeTabId).catch(() => undefined);
      }
      return;
    }
    if (annotationBridge && runtimeTabId && typeof annotationBridge.setSendEnabled === "function") {
      void annotationBridge.setSendEnabled(runtimeTabId, canSendAnnotation).catch(() => undefined);
    }
  }, [annotationBridge, canSendAnnotation, isUnreachable, pickActive, runtimeTabId, visible]);

  // With two Browser tabs on screen an action may be for one of them.
  const onPreviewAction = useEffectEvent((action: PreviewAction, forTab?: string) => {
    if (forTab !== undefined && forTab !== runtimeTabId) return;
    switch (action) {
      case "refresh":
        handleRefresh();
        return;
      case "hard-reload":
        handleHardReload();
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
        openFindBar();
        return;
      case "toggle-panel":
        return;
    }
  });
  // ratchet-allow react-effect-hooks -- subscribes to preview action bus and desktop menu-action IPC while this browser tab is visible
  useEffect(() => {
    if (!visible) return;
    const unsubscribeAction = subscribePreviewAction((action, tab) => onPreviewAction(action, tab));
    const unsubscribeGoat2Menu = window.goat2Desktop?.onMenuAction?.((action) => {
      const previewAction = resolveDesktopMenuPreviewAction(action);
      if (previewAction) onPreviewAction(previewAction, zoomedPage(previewAction));
    });
    const unsubscribeDesktopMenu = window.desktopBridge?.onMenuAction?.((action) => {
      const previewAction = resolveDesktopMenuPreviewAction(action);
      if (previewAction) onPreviewAction(previewAction, zoomedPage(previewAction));
    });
    return () => {
      unsubscribeAction();
      unsubscribeGoat2Menu?.();
      unsubscribeDesktopMenu?.();
    };
  }, [visible]);

  const handleContainerKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!visible || !runtimeTabId || showEmptyState) return;
    if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f") {
      event.preventDefault();
      event.stopPropagation();
      openFindBar();
    }
  };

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
    ...(handleClearCookies ? { clearCookies: handleClearCookies } : {}),
    ...(handleClearCache ? { clearCache: handleClearCache } : {}),
  };
  const moreMenu = previewBridge && tabId ? (
    <PreviewMoreMenu
      enabled={runtimeTabId !== null && (desktopOverlay?.hasWebContents ?? false)}
      actions={moreMenuActions}
      zoomFactor={desktopOverlay?.zoomFactor ?? 1}
      audioMuted={desktopOverlay?.audioMuted ?? false}
      deviceToolbarVisible={viewport._tag !== "fill"}
      onToggleDeviceToolbar={agentTab ? undefined : handleToggleDeviceToolbar}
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
      {t("browser.ask")}
    </Button>
  ) : null;
  const downloadsPill = previewBridge?.downloads ? <BrowserDownloadPill /> : null;
  const zoomControl = moreMenu && desktopOverlay ? (
    <PanelZoomControl
      level={desktopOverlay.zoomFactor}
      onZoom={(direction) => (direction === "in" ? handleZoomIn() : direction === "out" ? handleZoomOut() : handleResetZoom())}
    />
  ) : null;
  const trailingActions = downloadsPill || moreMenu || ask ? (
    <>
      {downloadsPill}
      {zoomControl}
      {moreMenu}
      {ask}
    </>
  ) : null;
  // Which engine draws this tab and on which machine (PRD part3/engines.md:181): a Browser tab is this desktop's own
  // <webview>, so the built-in engine on the machine this window's host runs on.
  const localMachineName = useLocalMachineName();

  const surfaceVisible = visible && !isUnreachable;

  return (
    <div
      className="@container/browser-tab flex min-h-0 flex-1 flex-col bg-background"
      data-preview-view
      data-browser-runtime-tab={runtimeTabId ?? undefined}
      data-goat2-browser-tab={tabId ?? "new"}
      onKeyDown={handleContainerKeyDown}
    >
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
        onHardReload={handleHardReload}
        onStopLoading={canStopLoading ? handleStopLoading : undefined}
        onSubmit={(next) => void handleSubmitUrl(next)}
        onInvalidInput={(next) => void handleSubmitUrl(next)}
        onOpenInBrowser={tabId && url ? handleOpenInBrowser : undefined}
        onPickElement={canPick ? handleTogglePickElement : undefined}
        pickActive={pickActive}
        pickDisabled={pickDisabled}
        pickDisabledReason={pickDisabledReason}
        onCapture={previewBridge && tabId ? handleCapture : undefined}
        captureDisabled={!desktopOverlay || isUnreachable}
        recording={recordingRuntimeTabId !== null}
        leadingActions={
          <ThreadBrowserEnginePill
            threadId={threadRef.environmentId === GOAT2_ENVIRONMENT_ID ? threadRef.threadId : null}
            device={localMachineName}
          />
        }
        trailingActions={trailingActions}
      />
      {runtimeTabId && explicitTakeovers[runtimeTabId] ? (
        <div
          data-browser-takeover-banner=""
          className="flex items-center justify-between gap-2 border-b border-warning/20 bg-warning-surface px-3 py-1.5 text-[length:max(12px,0.75rem)] text-warning-foreground"
        >
          <span>{t("previewSessions.inControl")}</span>
          <Button
            type="button"
            size="xs"
            variant="outline"
            onClick={() => {
              const reportError = (error: unknown) => {
                const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
                toastManager.add({ type: "error", title: t("previewSessions.resume"), description: detail });
              };
              noteExplicitBrowserTakeover(threadRef.threadId, runtimeTabId, false);
              void clearDesktopExplicitHumanTakeover(runtimeTabId, reportError);
              if (hostClient) {
                const threadView = hostClient.getSnapshot().state.threads[threadRef.threadId];
                const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
                if (openHandoff && typeof hostClient.command === "function") {
                  void Promise.resolve(
                    hostClient.command({ type: "resolve_request", threadId: threadRef.threadId, requestId: openHandoff.requestId, outcome: "accept" }),
                  ).then(
                    (res) => {
                      if (res && typeof res === "object" && "ok" in res && res.ok === false) {
                        const err = (res as { error?: { message?: string; reason?: string; code?: string }; message?: string; code?: string });
                        reportError(err.error?.message ?? err.error?.reason ?? err.error?.code ?? err.message ?? err.code ?? webT("drawerView.handBackBrowserFailed"));
                      }
                    },
                    reportError,
                  );
                }
              }
            }}
          >
            {t("previewSessions.resume")}
          </Button>
        </div>
      ) : null}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {runtimeTabId && snapshot && !showEmptyState ? (
          previewBridge ? (
            <BrowserSurfaceSlot
              key={runtimeTabId}
              tabId={runtimeTabId}
              visible={surfaceVisible}
              className="absolute inset-0 h-full w-full"
            >
              {surfaceVisible ? (
                <>
                  <BrowserAgentCursorOverlay
                    threadId={threadRef.threadId}
                    tabId={tabId}
                    runtimeTabId={runtimeTabId}
                    controller={desktopOverlay?.controller ?? "none"}
                  />
                  <BrowserFindBar
                    runtimeTabId={runtimeTabId}
                    open={findOpen}
                    focusNonce={findFocusNonce}
                    onClose={() => setFindOpen(false)}
                  />
                </>
              ) : null}
            </BrowserSurfaceSlot>
          ) : (
            <div className="flex h-full items-center justify-center p-8 text-center">
              <p className="max-w-sm text-sm text-muted-foreground">
                {t("browser.desktopTab")}
              </p>
            </div>
          )
        ) : null}
        {snapshot && desktopOverlay ? (
          <ZoomIndicator zoomFactor={desktopOverlay.zoomFactor} />
        ) : null}
        {runtimeTabId && (navStatus._tag === "Success" || navStatus._tag === "Idle") ? (
          <span
            key={`retry-clear:${runtimeTabId}:${navStatus._tag}`}
            ref={clearAutoRetryRef}
            aria-hidden="true"
            hidden
          />
        ) : null}
        {navStatus._tag === "LoadFailed" ? (
          <div className="absolute inset-0 z-10 bg-background">
            <PreviewUnreachable
              url={navStatus.url}
              code={navStatus.code}
              description={navStatus.description}
              // The refused page never loaded, so a reload would bring back the page before it.
              onReload={navStatus.description === SANDBOX_OFF_ERROR ? () => void handleSubmitUrl(navStatus.url) : handleRefresh}
              autoRetry={
                runtimeTabId
                  ? { scopeKey: runtimeTabId, active: visible, loading }
                  : undefined
              }
            />
          </div>
        ) : null}
      </div>
      {visible && !hasAppRootToast ? <AppToastProvider /> : null}
    </div>
  );
}
