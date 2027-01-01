import {
  INCOGNITO_BROWSER_PROFILE_ID,
  type DesktopPreviewColorScheme,
  type PreviewViewportSetting,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { useShallow } from "zustand/react/shallow";
import { useEffect, useEffectEvent, useRef, useState, useSyncExternalStore } from "react";
import { useLatestRef } from "../latestRef.ts";

import { previewBridge } from "~/components/preview/previewBridge";
import { usePreviewBridge } from "~/components/preview/usePreviewBridge";
import {
  preventThumbButtonFocus,
  takeThumbButtonNavigation,
} from "~/components/preview/thumbButtons";
import { useClientSettingsHydrated } from "~/hooks/useSettings";
import { useViewportSize } from "~/hooks/useViewportSize";
import { cn, isMacPlatform } from "~/lib/utils";
import { useWebT } from "~/i18n/index";

import { resolveBrowserSurfacePanelRect, useBrowserSurfaceStore } from "./browserSurfaceStore";
import { useActiveBrowserRecordingTabIds } from "./browserRecording";
import {
  browserViewportSettingKey,
  resolveBrowserViewportLayout,
  resolveBrowserViewportTransform,
  resolveFittedBrowserViewport,
  resolveHiddenBrowserViewportFitScale,
  resolveHiddenBrowserViewportSize,
} from "./browserViewportLayout";
import { BrowserDeviceToolbar } from "./BrowserDeviceToolbar";
import { BrowserViewportResizeHandles } from "./BrowserViewportResizeHandles";
import { forgetBrowserTabPoster, readBrowserTabPoster, subscribeBrowserTabPosters } from "./browserTabPosters";
import { acquireDesktopTab, type AcquiredDesktopTab, POSTER_PAINT_TIMEOUT_MS, withDesktopTab } from "./desktopTabLifetime";
import { createGuestFocusShield } from "./guestFocusShield";
import { resolveHostedBrowserWebviewWrapperStyle } from "./hostedBrowserWebviewStyle";
import { usePreviewWebviewConfig } from "./previewWebviewConfigState";
import { useBrowserLayoutZoomFactor } from "./useBrowserLayoutZoomFactor";
import { useBrowserViewportResize } from "./useBrowserViewportResize";
import { captureWebviewDocumentScroll, forgetWebviewDocumentScroll, preserveWebviewDocumentScroll, restoreWebviewDocumentScroll } from "./webviewScrollRestore";
import {
  INITIAL_WEBVIEW_CRASH_RECOVERY_STATE,
  planWebviewCrashRecovery,
  type WebviewCrashRecoveryState,
} from "./webviewCrashRecovery";

interface ElectronWebview extends HTMLElement {
  src: string;
  partition: string;
  preload?: string;
  webpreferences?: string;
  getWebContentsId: () => number;
  executeJavaScript: (code: string, userGesture?: boolean) => Promise<unknown>;
}

declare global {
  interface HTMLElementTagNameMap {
    webview: ElectronWebview;
  }
}

export function HostedBrowserWebview(props: {
  readonly threadRef: ScopedThreadRef;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly initialUrl: string | null;
  readonly viewport: PreviewViewportSetting;
  /** Keep the agent viewport fixed while fitting it to the panel without device controls. */
  readonly fixedAgentViewport?: boolean;
  readonly pictureInPicture: boolean;
  /** Fixed for the tab lifetime; Electron reads partition before guest attachment. */
  readonly profileId: string | undefined;
  readonly zoomFactor: number;
  readonly hibernationRequested?: boolean;
  readonly warmthVersion?: number;
  readonly onHibernateResult?: (version: number, success: boolean) => void;
  readonly canHibernate?: () => boolean;
  readonly canRemainHibernated?: (version: number) => boolean;
  readonly preservedDefaults?: { zoomFactor: number; audioMuted: boolean; colorScheme: DesktopPreviewColorScheme };
  readonly serverDriven?: boolean;
  readonly serverRendering?: {
    readonly colorScheme: DesktopPreviewColorScheme;
    readonly zoomFactor: number;
  };
}) {
  const {
    threadRef,
    tabId,
    runtimeTabId,
    initialUrl,
    viewport,
    pictureInPicture,
    zoomFactor,
    profileId,
    serverDriven = false,
    serverRendering,
  } = props;
  const clientSettingsHydrated = useClientSettingsHydrated();
  const t = useWebT();
  // An incognito tab is keyed by its own id: its in-memory partition is shared with no other tab.
  const config = usePreviewWebviewConfig(
    threadRef.environmentId,
    profileId,
    profileId === INCOGNITO_BROWSER_PROFILE_ID ? runtimeTabId : undefined,
  );
  const [initialSrc] = useState(() => initialUrl ?? "about:blank");
  const tabLeaseRef = useRef<AcquiredDesktopTab | null>(null);
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const webviewRef = useRef<ElectronWebview | null>(null);
  const crashRecoveryRef = useRef<WebviewCrashRecoveryState>(INITIAL_WEBVIEW_CRASH_RECOVERY_STATE);
  /** The desktop's last word on the keyboard, kept for a guest that remounts. */
  const keyboardShieldedRef = useRef(false);
  const [aspectRatioLocked, setAspectRatioLocked] = useState(false);
  const presentation = useBrowserSurfaceStore(
    useShallow((state) => {
      const current = state.byTabId[runtimeTabId];
      return {
        content: current?.content ?? null,
        cornerRadius: current?.cornerRadius ?? 0,
        clipPath: current?.clipPath,
        fitSourceContent: current?.fitSourceContent ?? false,
        fittedSourceContent: current?.fittedSourceContent ?? null,
        rect: resolveBrowserSurfacePanelRect(state.byTabId, runtimeTabId),
        visible: current?.visible ?? false,
        zIndex: current?.zIndex ?? 30,
      };
    }),
  );
  const backgroundActivity = useBrowserSurfaceStore(
    (state) => (state.activityByTabId[runtimeTabId] ?? 0) > 0,
  );
  const recordingActive = useActiveBrowserRecordingTabIds().has(runtimeTabId);
  usePreviewBridge({ threadRef, tabId, runtimeTabId, serverDriven });

  const serverColorScheme = serverRendering?.colorScheme;
  const serverZoomFactor = serverRendering?.zoomFactor;

  useEffect(() => {
    if (!clientSettingsHydrated) return;
    crashRecoveryRef.current = INITIAL_WEBVIEW_CRASH_RECOVERY_STATE;
    const lease = acquireDesktopTab(
      runtimeTabId,
      serverDriven ? { threadId: threadRef.threadId, tabId } : undefined,
    );
    tabLeaseRef.current = lease;
    return () => {
      if (tabLeaseRef.current === lease) tabLeaseRef.current = null;
      lease.release();
    };
  }, [clientSettingsHydrated, runtimeTabId, serverDriven, tabId, threadRef.threadId]);

  useEffect(() => {
    const setColorScheme = previewBridge?.setColorScheme;
    if (!setColorScheme || serverColorScheme === undefined) return;
    withDesktopTab(runtimeTabId, () => setColorScheme(runtimeTabId, serverColorScheme));
  }, [runtimeTabId, serverColorScheme]);
  useEffect(() => {
    const bridge = previewBridge;
    if (!bridge || serverZoomFactor === undefined) return;
    withDesktopTab(runtimeTabId, () => bridge.setZoomFactor(runtimeTabId, serverZoomFactor));
  }, [runtimeTabId, serverZoomFactor]);

  const [webviewGeneration, setWebviewGeneration] = useState(0);
  const [registeredGuestId, setRegisteredGuestId] = useState<number | null>(null);
  const [stalledGuestId, setStalledGuestId] = useState<number | null>(null);
  const [slowGuest, setSlowGuest] = useState<{ id: number; host: string } | null>(null);
  const [agentActive, setAgentActive] = useState(false);
  const [waitingForGuest, setWaitingForGuest] = useState<number | null>(null);
  const waitTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const reloadTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const reloadProgress = useRef({ started: false, failed: false });
  const [recoverySrc, setRecoverySrc] = useState(initialSrc);
  const active = presentation.visible && presentation.rect !== null;
  // P4-E: the hibernation poster capture makes the hidden guest draw behind the app without taking surface activity,
  // which would protect the tab and cancel the hibernation it belongs to.
  const [posterPaint, setPosterPaint] = useState(false);
  const poster = useSyncExternalStore(subscribeBrowserTabPosters, () => readBrowserTabPoster(runtimeTabId));
  // Committed request, read by the hibernation effect's async steps (written at commit, before that effect runs).
  const latestHibernate = useLatestRef({ requested: props.hibernationRequested === true, version: props.warmthVersion ?? 0 });
  // Declared before the hibernation effect that calls it (React Compiler refuses a use before the declaration).
  const remountCrashedWebview = useEffectEvent(() => {
    if (waitTimer.current !== null) clearTimeout(waitTimer.current);
    if (reloadTimer.current !== null) clearTimeout(reloadTimer.current);
    waitTimer.current = null;
    reloadTimer.current = null;
    setWaitingForGuest(null);
    setStalledGuestId(null);
    setSlowGuest(null);
    setRegisteredGuestId(null);
    setRecoverySrc(initialUrl ?? initialSrc);
    setWebviewGeneration((generation) => generation + 1);
  });
  useEffect(() => {
    const lease = tabLeaseRef.current;
    if (!lease) return;
    if (!props.hibernationRequested || registeredGuestId === null) { lease.requestWarmth(); return; }
    const version = props.warmthVersion ?? 0;
    let cancelled = false;
    void (async () => {
      const webview = webviewRef.current;
      const position = webview ? await captureWebviewDocumentScroll(webview) : null;
      if (cancelled || !latestHibernate.current.requested || latestHibernate.current.version !== version) return;
      if (!position) {
        if (!cancelled) props.onHibernateResult?.(version, false);
        return;
      }
      preserveWebviewDocumentScroll(runtimeTabId, position);
      await lease.hibernate(
        registeredGuestId,
        () => latestHibernate.current.requested && latestHibernate.current.version === version && (props.canHibernate?.() ?? false),
        () => {
          setRegisteredGuestId(null);
          setRecoverySrc(initialUrl ?? initialSrc);
          setWebviewGeneration((generation) => generation + 1);
        },
        (version) => props.canRemainHibernated?.(version) ?? false,
        props.preservedDefaults,
        {
          paint: async () => {
            setPosterPaint(true);
            // A window that does not paint (minimized) runs no animation frames: give up quickly, no poster.
            const painted = await new Promise<boolean>((resolve) => {
              const timer = setTimeout(() => resolve(false), POSTER_PAINT_TIMEOUT_MS);
              requestAnimationFrame(() => requestAnimationFrame(() => { clearTimeout(timer); resolve(true); }));
            });
            if (!painted) { setPosterPaint(false); return null; }
            return () => setPosterPaint(false);
          },
        },
      ).then((success) => {
        if (!success && position) forgetWebviewDocumentScroll(runtimeTabId, position);
        if (cancelled || !latestHibernate.current.requested || latestHibernate.current.version !== version) {
          if (success && latestHibernate.current.version !== version) remountCrashedWebview();
          else if (success) props.onHibernateResult?.(version, true);
          return;
        }
        props.onHibernateResult?.(version, success);
      }, () => { if (!cancelled) props.onHibernateResult?.(version, false); });
    })();
    return () => { cancelled = true; if (!lease.isHibernated()) lease.requestWarmth(); };
  }, [props.hibernationRequested, props.warmthVersion, registeredGuestId, runtimeTabId]);
  const shown = active || pictureInPicture;
  const reportedShown = useEffectEvent(() => serverDriven && shown);

  useEffect(() => {
    if (!previewBridge || registeredGuestId === null) return;
    return previewBridge.onStateChange((id, state) => {
      if (id !== runtimeTabId || state.webContentsId !== registeredGuestId) return;
      setStalledGuestId(state.unresponsive === true ? registeredGuestId : null);
      if (state.unresponsive !== true) {
        if (waitTimer.current !== null) clearTimeout(waitTimer.current);
        if (reloadTimer.current !== null) clearTimeout(reloadTimer.current);
        waitTimer.current = null;
        reloadTimer.current = null;
        setWaitingForGuest(null);
      }
      let host = "";
      if (state.navStatus.kind !== "Idle") {
        try { host = new URL(state.navStatus.url).host; } catch { host = state.navStatus.url; }
      }
      setSlowGuest(state.slowLoading === true ? { id: registeredGuestId, host } : null);
      setAgentActive(state.agentActive === true);
    });
  }, [runtimeTabId, registeredGuestId]);

  useEffect(() => {
    setWaitingForGuest(null);
    setAgentActive(false);
    return () => {
      if (waitTimer.current !== null) clearTimeout(waitTimer.current);
      if (reloadTimer.current !== null) clearTimeout(reloadTimer.current);
      waitTimer.current = null;
      reloadTimer.current = null;
    };
  }, [runtimeTabId, registeredGuestId]);

  const waitForGuest = () => {
    if (registeredGuestId === null) return;
    if (waitTimer.current !== null) clearTimeout(waitTimer.current);
    setWaitingForGuest(registeredGuestId);
    waitTimer.current = setTimeout(() => {
      waitTimer.current = null;
      setWaitingForGuest(null);
    }, 30_000);
  };
  const reloadStalledGuest = () => {
    if (reloadTimer.current !== null) clearTimeout(reloadTimer.current);
    reloadProgress.current = { started: false, failed: false };
    reloadTimer.current = setTimeout(() => {
      reloadTimer.current = null;
      remountCrashedWebview();
    }, 5_000);
    void previewBridge?.refresh(runtimeTabId).catch(() => {
      if (reloadTimer.current !== null) {
        clearTimeout(reloadTimer.current);
        reloadTimer.current = null;
        remountCrashedWebview();
      }
    });
  };

  const setWebviewRef = (node: HTMLElement | null) => {
    webviewRef.current = node as ElectronWebview | null;
  };

  useEffect(() => {
    const webview = webviewRef.current;
    const bridge = previewBridge;
    if (!clientSettingsHydrated || !webview || !config || !bridge) return;
    let disposed = false;
    let recoveryTimeout: ReturnType<typeof setTimeout> | null = null;
    let registeredWebContentsId: number | null = null;
    const register = () => {
      const lease = tabLeaseRef.current;
      if (!lease) return;
      void (async () => {
        try {
          // Tab creation and webview attachment use separate effects; wait to avoid PreviewTabNotFoundError.
          await lease.ready;
          if (disposed || webviewRef.current !== webview) return;
          const webContentsId = webview.getWebContentsId();
          if (Number.isInteger(webContentsId) && webContentsId > 0) {
            await bridge.registerWebview(
              runtimeTabId,
              webContentsId,
              bridge.setCaptureDrawn !== undefined,
            );
            if (disposed || webviewRef.current !== webview) return;
            registeredWebContentsId = webContentsId;
            setRegisteredGuestId(webContentsId);
            withDesktopTab(runtimeTabId, () => bridge.setShown(runtimeTabId, reportedShown()));
          }
        } catch {}
      })();
    };
    const recoverGuest = () => {
      if (disposed || recoveryTimeout !== null) return;
      const recovery = planWebviewCrashRecovery(crashRecoveryRef.current, Date.now());
      if (!recovery) return;
      crashRecoveryRef.current = recovery.state;
      recoveryTimeout = setTimeout(() => {
        recoveryTimeout = null;
        if (!disposed) remountCrashedWebview();
      }, recovery.delayMs);
    };
    // Guest clicks never reach this document, so replay a pointerdown to dismiss host popups.
    // The guest preload reports each press, since the guest does not always take focus.
    const dismissHostPopups = () => {
      webview.dispatchEvent(
        new PointerEvent("pointerdown", { bubbles: true, pointerType: "mouse" }),
      );
    };
    const focusShield = createGuestFocusShield(webview, keyboardShieldedRef.current);
    const guestFocused = () => {
      if (!focusShield.guestFocused()) dismissHostPopups();
    };
    const guestPointerDown = (event: Event) => {
      // Mirrors POINTER_DOWN_HOST_CHANNEL in apps/desktop/src/preview/GuestProtocol.ts.
      if ((event as Event & { channel?: string }).channel === "preview:pointer-down") {
        // The page reports the agent's clicks too; those leave the person's open menus alone.
        if (!keyboardShieldedRef.current) dismissHostPopups();
        dropPoster();
      }
    };
    // A woken tab's poster (P4-E) stays over its guest until the guest painted its reloaded page, or the person uses it.
    const dropPoster = () => {
      const shownPoster = readBrowserTabPoster(runtimeTabId);
      if (!shownPoster) return;
      requestAnimationFrame(() => requestAnimationFrame(() => forgetBrowserTabPoster(runtimeTabId, shownPoster)));
    };
    const dropPosterOnMainFrameFailure = (event: Event) => {
      const failure = event as Event & { isMainFrame?: boolean; errorCode?: number };
      if (failure.isMainFrame !== false && failure.errorCode !== -3) dropPoster();
    };
    const restoreDocumentScroll = () => {
      void restoreWebviewDocumentScroll(runtimeTabId, webview);
    };
    const reloadStartedLoading = () => {
      if (reloadTimer.current !== null) reloadProgress.current = { started: true, failed: false };
    };
    const reloadFailedLoading = (event: Event) => {
      const failure = event as Event & { isMainFrame?: boolean; errorCode?: number };
      if (failure.isMainFrame !== false && failure.errorCode !== -3) reloadProgress.current.failed = true;
    };
    const reloadFinished = () => {
      if (!reloadProgress.current.started || reloadProgress.current.failed) return;
      if (reloadTimer.current !== null) clearTimeout(reloadTimer.current);
      reloadTimer.current = null;
    };
    // The desktop clears a destroyed guest's id; nothing reattaches this element, so remount it.
    const unsubscribeState = bridge.onStateChange((changedTabId, state) => {
      if (changedTabId !== runtimeTabId) return;
      keyboardShieldedRef.current = state.keyboardShielded === true;
      focusShield.setShielded(keyboardShieldedRef.current);
      if (registeredWebContentsId === null) return;
      if (state.webContentsId !== null) return;
      const lease = tabLeaseRef.current;
      if (lease?.hasReservation() || lease?.isHibernated()) {
        registeredWebContentsId = null;
        return;
      }
      registeredWebContentsId = null;
      recoverGuest();
    });
    webview.addEventListener("did-attach", register);
    webview.addEventListener("dom-ready", register);
    webview.addEventListener("dom-ready", restoreDocumentScroll);
    webview.addEventListener("did-start-loading", reloadStartedLoading);
    webview.addEventListener("did-fail-load", reloadFailedLoading);
    webview.addEventListener("did-stop-loading", reloadFinished);
    webview.addEventListener("did-stop-loading", dropPoster);
    webview.addEventListener("did-fail-load", dropPosterOnMainFrameFailure);
    webview.addEventListener("render-process-gone", recoverGuest);
    webview.addEventListener("focus", guestFocused);
    webview.addEventListener("ipc-message", guestPointerDown);
    register();
    return () => {
      disposed = true;
      if (recoveryTimeout !== null) clearTimeout(recoveryTimeout);
      unsubscribeState();
      focusShield.dispose();
      webview.removeEventListener("did-attach", register);
      webview.removeEventListener("dom-ready", register);
      webview.removeEventListener("dom-ready", restoreDocumentScroll);
      webview.removeEventListener("did-start-loading", reloadStartedLoading);
      webview.removeEventListener("did-fail-load", reloadFailedLoading);
      webview.removeEventListener("did-stop-loading", reloadFinished);
      webview.removeEventListener("did-stop-loading", dropPoster);
      webview.removeEventListener("did-fail-load", dropPosterOnMainFrameFailure);
      webview.removeEventListener("render-process-gone", recoverGuest);
      webview.removeEventListener("focus", guestFocused);
      webview.removeEventListener("ipc-message", guestPointerDown);
    };
  }, [
    clientSettingsHydrated,
    config,
    runtimeTabId,
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A crash recovery remounts the webview under a new key, so the listeners attach to the new element.
    webviewGeneration,
  ]);

  const lastRect = presentation.rect;
  const layoutZoomFactor = useBrowserLayoutZoomFactor(zoomFactor);
  const viewportWidth = viewport._tag === "fill" ? null : viewport.width;
  const viewportHeight = viewport._tag === "fill" ? null : viewport.height;
  const viewportAspectRatio =
    viewportWidth === null || viewportHeight === null ? null : viewportWidth / viewportHeight;
  const lockedAspectRatio =
    aspectRatioLocked && viewportAspectRatio !== null ? viewportAspectRatio : null;
  const handleAspectRatioChange = (aspectRatio: number | null) => {
    setAspectRatioLocked(aspectRatio !== null);
  };
  const content = presentation.content;
  const windowSize = useViewportSize();
  const { width: hiddenWidth, height: hiddenHeight } = resolveHiddenBrowserViewportSize({
    setting: viewport,
    zoomFactor: layoutZoomFactor,
    content,
    lastRect,
    windowSize,
  });
  // Build from primitives on each side of the resize hook to keep both objects cached.
  const containerSize =
    active && lastRect ? lastRect : { width: hiddenWidth, height: hiddenHeight };
  const deviceToolbarVisible = active && viewport._tag !== "fill" && !presentation.fitSourceContent && !props.fixedAgentViewport;
  const {
    activeDrag,
    commitViewportChange,
    effectiveViewport,
    handleResizeKeyDown,
    handleResizePointerDown,
    layout: viewportLayout,
  } = useBrowserViewportResize({
    target: { threadRef, tabId, runtimeTabId },
    viewport,
    zoomFactor: layoutZoomFactor,
    containerSize,
    deviceToolbarVisible,
    aspectRatio: lockedAspectRatio,
  });
  const fittedSourceViewport =
    presentation.fitSourceContent && lastRect
      ? resolveFittedBrowserViewport(viewport, presentation.fittedSourceContent, layoutZoomFactor)
      : null;
  const layout =
    fittedSourceViewport && lastRect
      ? resolveBrowserViewportLayout(lastRect, fittedSourceViewport, layoutZoomFactor)
      : viewportLayout;

  const syncContentPresentation = () => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    useBrowserSurfaceStore.getState().presentContent(runtimeTabId, {
      x: layout.viewportX,
      y: layout.viewportY,
      width: layout.viewportWidth,
      height: layout.viewportHeight,
      scale: layout.viewportScale,
      scrollLeft: wrapper.scrollLeft,
      scrollTop: wrapper.scrollTop,
    });
  };

  useEffect(() => {
    const frameId = window.requestAnimationFrame(syncContentPresentation);
    return () => window.cancelAnimationFrame(frameId);
  }, [syncContentPresentation]);

  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    wrapper.scrollTo({ left: 0, top: 0 });
  }, [
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A new tab or viewport size starts the canvas scrolled to its origin.
    runtimeTabId,
    viewport._tag,
    viewportHeight,
    viewportWidth,
  ]);

  // oxlint-disable-next-line goat/react-effect-budget -- Report the mounted webview's visibility to the desktop host.
  useEffect(() => {
    const bridge = previewBridge;
    if (!clientSettingsHydrated || !bridge || !serverDriven) return;
    withDesktopTab(runtimeTabId, () => bridge.setShown(runtimeTabId, shown));
    return () => withDesktopTab(runtimeTabId, () => bridge.setShown(runtimeTabId, false));
  }, [clientSettingsHydrated, runtimeTabId, serverDriven, shown]);

  const fullDetail = backgroundActivity || pictureInPicture || recordingActive;
  // oxlint-disable-next-line goat/react-effect-budget -- A screenshot waits for the registered guest's full-detail compositor frame.
  useEffect(() => {
    const report = previewBridge?.setCaptureDrawn;
    if (!clientSettingsHydrated || !serverDriven || registeredGuestId === null || !report) return;
    const send = (drawn: boolean) =>
      withDesktopTab(runtimeTabId, () => report(runtimeTabId, registeredGuestId, drawn));
    if (!fullDetail) {
      send(false);
      return;
    }
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => send(true));
    });
    return () => {
      cancelAnimationFrame(frame);
      send(false);
    };
  }, [clientSettingsHydrated, fullDetail, registeredGuestId, runtimeTabId, serverDriven]);

  if (!clientSettingsHydrated || !config) return null;

  // This fixed wrapper sits outside the right panel shell, so it takes thumb presses on host
  // chrome itself. Presses inside the guest never reach this DOM; the desktop preview manager
  // navigates those.
  const navigateThumb = (direction: "back" | "forward") => {
    if (direction === "back") void previewBridge?.goBack(runtimeTabId);
    else void previewBridge?.goForward(runtimeTabId);
  };

  const renderingActive = active || fullDetail || posterPaint || agentActive;
  // Electron clips a guest's native surface at the window edge, so a hidden guest draws scaled to fit.
  const fitScale =
    active && lastRect
      ? 1
      : resolveHiddenBrowserViewportFitScale(
          { width: hiddenWidth, height: hiddenHeight },
          windowSize,
        );
  const viewportScale = layout.viewportScale * fitScale;
  const viewportTransform = resolveBrowserViewportTransform(viewportScale, fullDetail);
  const wrapperStyle = resolveHostedBrowserWebviewWrapperStyle({
    active,
    renderingActive,
    // Electron 43 can permanently blank a macOS webview after `visibility: hidden`.
    keepPaintableWhenInactive: isMacPlatform(navigator.platform),
    cornerRadius: presentation.cornerRadius,
    clipPath: presentation.clipPath,
    zIndex: presentation.zIndex,
    rect: lastRect,
    hiddenSize: { width: hiddenWidth, height: hiddenHeight },
  });

  return (
    <div
      ref={wrapperRef}
      className="fixed overflow-hidden bg-muted/35"
      style={{ ...wrapperStyle, overscrollBehavior: "contain" }}
      onScroll={syncContentPresentation}
      onMouseDown={preventThumbButtonFocus}
      onMouseUp={(event) => takeThumbButtonNavigation(event, navigateThumb)}
      data-preview-rendering={renderingActive ? "active" : "suspended"}
      data-preview-viewport={runtimeTabId}
    >
      <div className="relative" style={{ width: layout.canvasWidth, height: layout.canvasHeight }}>
        {active && waitingForGuest !== registeredGuestId && stalledGuestId === registeredGuestId && stalledGuestId !== null ? (
          <div data-preview-stall role="alert" className="absolute inset-x-0 top-0 z-50 flex flex-wrap items-center gap-2 border-b border-border bg-popover p-3 text-[length:max(12px,0.75rem)] text-popover-foreground shadow-md">
            <span className="font-medium">{t("browser.preview.stallTitle")}</span>
            <span className="min-w-0 flex-1 text-muted-foreground">{t("browser.preview.stallWarning")}</span>
            <button type="button" className="shrink-0 rounded-md border border-border/70 bg-popover px-2.5 py-1 font-medium text-popover-foreground hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring" onClick={waitForGuest}>
              {t("browser.preview.stallWait")}
            </button>
            <button
              type="button"
              className="shrink-0 rounded-md border border-border/70 bg-popover px-2.5 py-1 font-medium text-popover-foreground transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
              onClick={reloadStalledGuest}
            >
              {t("browser.preview.stallReload")}
            </button>
          </div>
        ) : null}
        {active && stalledGuestId !== registeredGuestId && slowGuest?.id === registeredGuestId ? (
          <div data-preview-slow-loading role="status" className="absolute inset-x-0 top-0 z-40 flex items-center gap-2 border-b border-border bg-popover px-3 py-2 text-[length:max(12px,0.75rem)] text-muted-foreground">
            <span className="min-w-0 flex-1 truncate">{t("browser.preview.slowLoading", { host: slowGuest.host })}</span>
            {previewBridge?.stopLoading ? (
              <button type="button" className="shrink-0 rounded-md px-2 py-1 text-foreground hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring" onClick={() => { void previewBridge?.stopLoading?.(runtimeTabId).catch(() => undefined); }}>
                {t("browser.preview.stopLoading")}
              </button>
            ) : null}
          </div>
        ) : null}
        {deviceToolbarVisible && effectiveViewport._tag !== "fill" ? (
          <BrowserDeviceToolbar
            setting={effectiveViewport}
            width={Math.max(1, Math.round(active && lastRect ? lastRect.width : hiddenWidth))}
            aspectRatio={lockedAspectRatio}
            onAspectRatioChange={handleAspectRatioChange}
            onChange={commitViewportChange}
          />
        ) : null}
        <div
          // Keyed here, not on the webview: a destroyed guest's element may already be detached.
          key={webviewGeneration}
          className="absolute"
          style={{
            left: layout.viewportX * fitScale,
            top: layout.viewportY * fitScale,
            width: layout.viewportWidth * fitScale,
            height: layout.viewportHeight * fitScale,
            transformStyle: viewportTransform && fullDetail ? "preserve-3d" : undefined,
          }}
        >
          <webview
            ref={setWebviewRef}
            // Electron needs allowpopups at attachment. React drops boolean values for unknown attributes.
            {...({ allowpopups: "true" } as unknown as { readonly allowpopups?: boolean })}
            src={webviewGeneration === 0 ? initialSrc : recoverySrc}
            partition={config.partition}
            webpreferences={config.webPreferences}
            {...(config.preloadUrl ? { preload: config.preloadUrl } : {})}
            data-preview-tab={runtimeTabId}
            data-preview-server-tab={tabId}
            data-preview-viewport-mode={effectiveViewport._tag}
            data-preview-viewport-key={browserViewportSettingKey(effectiveViewport)}
            data-preview-css-width={
              fittedSourceViewport
                ? fittedSourceViewport.width
                : effectiveViewport._tag === "fill"
                  ? Math.max(1, Math.round(layout.viewportWidth / layoutZoomFactor))
                  : effectiveViewport.width
            }
            data-preview-css-height={
              fittedSourceViewport
                ? fittedSourceViewport.height
                : effectiveViewport._tag === "fill"
                  ? Math.max(1, Math.round(layout.viewportHeight / layoutZoomFactor))
                  : effectiveViewport.height
            }
            aria-hidden={active ? undefined : true}
            className={cn(
              "absolute top-0 left-0 flex overflow-hidden bg-white",
              active && !layout.fillsPanel && "ring-1 ring-border/70 shadow-sm",
            )}
            style={{
              width: layout.viewportWidth / layout.viewportScale,
              height: layout.viewportHeight / layout.viewportScale,
              transform: viewportTransform,
              transformOrigin: "top left",
            }}
          />
        </div>
        {active && poster ? (
          // The tab's last redacted frame while its guest wakes (P4-E): decorative, and presses pass to the page.
          <img
            src={poster.dataUrl}
            alt=""
            aria-hidden="true"
            draggable={false}
            data-preview-poster={runtimeTabId}
            className="pointer-events-none absolute z-10 select-none object-cover object-left-top"
            style={{
              left: layout.viewportX * fitScale,
              top: layout.viewportY * fitScale,
              width: layout.viewportWidth * fitScale,
              height: layout.viewportHeight * fitScale,
            }}
          />
        ) : null}
        {active && effectiveViewport._tag !== "fill" && !fittedSourceViewport && !props.fixedAgentViewport ? (
          <>
            <BrowserViewportResizeHandles
              layout={layout}
              activeDirection={activeDrag?.direction ?? null}
              onPointerDown={handleResizePointerDown}
              onKeyDown={handleResizeKeyDown}
            />
            {activeDrag ? (
              <div
                className="pointer-events-none absolute z-40 -translate-x-1/2 rounded-lg border border-border bg-popover px-2 py-1 text-[length:max(12px,0.75rem)] font-medium tabular-nums text-popover-foreground shadow-md"
                style={{
                  left: layout.viewportX + layout.viewportWidth / 2,
                  top: layout.viewportY + 10,
                }}
                aria-hidden="true"
              >
                {activeDrag.width} × {activeDrag.height}
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </div>
  );
}
