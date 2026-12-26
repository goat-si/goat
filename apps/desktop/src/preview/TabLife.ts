// Preview tab lifecycle (create/close/register/prepare/navigate/zoom/audio/dialogs/popups).
// Synchronous Map swaps replace v1 SynchronizedRef; AsyncLock guards per-tab lifecycle transitions.
import { AsyncLock } from "./asyncLock.ts";
import { alignUserAgentWithRequests } from "./BrowserClientHints.ts";
import { createBrowserJavaScriptDialogs, type BeforeUnloadPrompt, type JavaScriptDialogAnswer, type JavaScriptDialogPresentation } from "./BrowserJavaScriptDialogs.ts";
import { trackEphemeralGuest, releaseEphemeralGuest } from "./BrowserSession.ts";
import type { ControlSessions } from "./ControlSession.ts";
import { detachDestroyedTab, replaceMap } from "./detachDestroyedTab.ts";
import { committedMark, watchCommittedLoads } from "./committedLoads.ts";
import { createRendererCrashRecovery } from "./RendererCrashRecovery.ts";
import { captureFavicon, safeHttpOrigin, selectFaviconCandidates } from "./FaviconCapture.ts";
import { watchFirstPaint } from "./FirstPaintWatch.ts";
import type { GuestInput } from "./Input.ts";
import { loadUrlAllowingRedirects, navigateHistoryAndWait, reloadAndWait, stopLoad } from "./loadUrlAllowingRedirects.ts";
import { adoptManagedPopupTab, composePopupAttachCleanup, isManagedPopupTabId, managedPopupWindowFactory, navigateManagedPopup, noticePopupLimit, resolveLiveTabOrPopupWebContents } from "./TabLifePopupHelpers.ts";
import { clearErrorPageScriptMarker, installGuestNavigationSchemeGuard } from "./errorPageMarker.ts";
import { createCookieFlushScheduler } from "./cookieFlushScheduler.ts";
import { attempt, attemptPromise, PreviewOperationError, PreviewTabNotFoundError, PreviewWebContentsNotFoundError, PreviewWebviewNotInitializedError } from "./ManagerErrors.ts";
import { createManagedPopupRegistry, createPreviewPopupLifecycle, isBlankPopupUrl, previewWindowOpenAction, type ManagedPopupRegistry, type PreviewPopupLifecycleOptions } from "./PopupLifecycle.ts";
import type { DesktopPreviewColorScheme, DesktopPreviewNavStatus, DesktopPreviewOpenLinkEvent, DesktopPreviewTabDefaults, DesktopPreviewTabState, PreviewAutomationLoadError } from "./previewContracts.ts";
import * as PreviewNavigation from "./previewNavigation.ts";
import { deadlineClock, DispatchExpiredError } from "./automation/AutomationPort.ts";
import { canonicalLoopbackOrigin, checkAgentPopupOpenUrl, createWebContentsEgressRegistry, type AgentEgressOptions } from "./automation/egressGuard.ts";
import type { PreviewPort } from "./previewPort.ts";
import { normalizePreviewUrl, stripPreviewUrlUserinfo } from "./previewUrl.ts";
import { DEFAULT_ZOOM_FACTOR, normalizeZoomFactor, nextZoomLevel, ZOOM_EPSILON } from "./previewZoom.ts";
import type { Screencast } from "./Screencast.ts";

export type PreviewNavStatus = DesktopPreviewNavStatus;
export type PreviewTabState = DesktopPreviewTabState;
export type StateListener = (tabId: string, state: PreviewTabState) => void;
export type OpenLinkListener = (event: DesktopPreviewOpenLinkEvent) => void;

interface ManagedListeners {
  readonly attachmentId: symbol;
  readonly cancelFaviconCapture: () => void;
  readonly dispose: () => void;
  readonly webContents: Electron.WebContents;
}

export type TabStore = ReturnType<typeof createTabStore>;

/** The tab map and its state-change listeners (v1 tabsRef + listenersRef). */
export const createTabStore = (port: PreviewPort) => {
  let tabs: ReadonlyMap<string, PreviewTabState> = new Map();
  const listeners = new Set<StateListener>();

  const deliverEvent = (
    eventKind: "state-change" | "open-link" | "recording-input" | "recording-private",
    tabId: string,
    delivery: () => void,
  ) => {
    try {
      delivery();
    } catch (cause) {
      port.log(`Desktop preview event listener failed. eventKind=${eventKind} tabId=${tabId} cause=${String(cause)}`);
    }
  };
  const emit = (tabId: string, state: PreviewTabState): void => {
    for (const listener of [...listeners]) deliverEvent("state-change", tabId, () => listener(tabId, state));
  };
  const emitIfCurrent = (tabId: string, state: PreviewTabState): void => {
    if (tabs.get(tabId) === state) emit(tabId, state);
  };
  const nowIso = () => new Date(port.now()).toISOString();
  const set = (tabId: string, state: PreviewTabState): void => {
    tabs = replaceMap(tabs, (copy) => {
      copy.set(tabId, state);
    });
  };
  const update = (tabId: string, patch: Partial<PreviewTabState>): void => {
    const current = tabs.get(tabId);
    if (!current) return;
    const state: PreviewTabState = { ...current, ...patch, updatedAt: nowIso() };
    set(tabId, state);
    // syncTabAudible can commit after this update; emitIfCurrent prevents publishing a stale snapshot.
    emitIfCurrent(tabId, state);
  };
  return {
    get: () => tabs,
    replace: (next: ReadonlyMap<string, PreviewTabState>) => {
      tabs = next;
    },
    set,
    update,
    emit,
    emitIfCurrent,
    nowIso,
    deliverEvent,
    tabIdForWebContents: (webContentsId: number): string | null =>
      Array.from(tabs.entries()).find(([, tab]) => tab.webContentsId === webContentsId)?.[0] ?? null,
    subscribe: (listener: StateListener): (() => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    clearListeners: () => listeners.clear(),
  };
};
export type TabLife = ReturnType<typeof createTabLife>;

export const createTabLife = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: ControlSessions;
  readonly input: GuestInput;
  /** v1 keepFrameCaptureWebContentsUnthrottled at registerWebview (Manager.ts:1646, slice 2a) and the dom-ready
   * recording flag restore (:1021-1035, :1391, slice 2b). */
  readonly screencast: Pick<Screencast, "keepFrameCaptureWebContentsUnthrottled" | "restoreRecordingCursor" | "withIdleSession">;
  /** The window whose page hosts the guests (v1 mainWindowRef). */
  readonly mainWindow: () => Electron.BrowserWindow | undefined;
  readonly popupRegistry?: ManagedPopupRegistry;
  readonly createManagedPopupHost?: PreviewPopupLifecycleOptions["createManagedHost"]; readonly popupPreload?: string | undefined;
  readonly isAgentTab?: (tabId: string) => boolean; /** A person's tab the agent claimed, and a popup the person had open under it: both keep the person's own rules while the person uses them. */ readonly isClaimedPersonTab?: (tabId: string) => boolean; readonly isPrivatePopup?: (popupTabId: string) => boolean;
  readonly isAgentActive?: (tabId: string) => boolean;
  /** A tab that must keep running while hidden (agent-owned or agent-driven, or showing a dialog): unthrottled, and never idle-closed unless keepFromIdleClose says otherwise. */ readonly mustStayAwake?: (tabId: string) => boolean; /** Whether a tab must not hibernate (an idle agent tab may; AutomationAgentTabSleep.ts), and the hook run right before an idle close. */ readonly keepFromIdleClose?: (tabId: string) => boolean; readonly onIdleClose?: (tabId: string) => void;
  readonly authorizedLoopbackOrigin?: (tabId: string) => string | null;
  readonly isExplicitAgentLoopbackNav?: (tabId: string, url: string) => boolean;
  readonly egress?: Pick<AgentEgressOptions, "lookup" | "failClosedOnDnsError">;
  readonly onPersonDialog?: (presentation: JavaScriptDialogPresentation) => void; readonly onGuestPromptReset?: (webContentsId: number) => void; /** #5783: the person's Leave/Cancel answer to a person-owned tab's (or its popup's) beforeunload. */ readonly onBeforeUnload?: BeforeUnloadPrompt;
}) => {
  const { port, store, control, input } = deps;
  const popupRegistry = deps.popupRegistry ?? createManagedPopupRegistry();
  const createManagedHost = deps.createManagedPopupHost ?? managedPopupWindowFactory();
  const jsDialogs = createBrowserJavaScriptDialogs({ now: () => port.now(), onDialogEvent: (id, record) => { if (record.type === "beforeunload" && record.autoAccepted) port.log(`Left an agent page with unsaved work. webContentsId=${id} origin=${record.origin}`); }, ...(deps.onPersonDialog ? { onPersonDialog: deps.onPersonDialog } : {}), ...(deps.onBeforeUnload ? { onBeforeUnload: deps.onBeforeUnload } : {}), ...(deps.onGuestPromptReset ? { onDialogsCancelled: deps.onGuestPromptReset } : {}) });
  /** false: a person controls the tab; true: the agent drives it; undefined: a person's tab, where focus decides "background" for alerts (a beforeunload still asks, #5783). */ const isAgentDrivenFor = (tabId: string): boolean | undefined => { const tab = store.get().get(tabId); if (input.isHumanControlling?.(tabId) === true || input.isExplicitHumanTakeover?.(tabId) === true || tab?.controller === "human") return false; return deps.isAgentTab?.(tabId) === true || tab?.controller === "agent" || input.isAgentInjectingInput?.(tabId) === true ? true : undefined; };
  const isAgentOrBackgroundFor = (tabId: string, wc?: Electron.WebContents): boolean => {
    const driven = isAgentDrivenFor(tabId);
    if (driven !== undefined) return driven;
    const win = deps.mainWindow();
    if (win && !win.isDestroyed() && (win.isMinimized?.() === true || win.isVisible?.() === false || win.isFocused?.() === false)) return true;
    return wc !== undefined && typeof wc.isFocused === "function" && !wc.isFocused();
  };
  const isAgentOwnedTab = (tabId: string): boolean => deps.isAgentTab?.(tabId) === true || store.get().get(tabId)?.controller === "agent";
  const mustStayAwake = (tabId: string): boolean => isAgentOwnedTab(tabId) || deps.mustStayAwake?.(tabId) === true;
  const idleCloseBlocked = (tabId: string): boolean => deps.keepFromIdleClose ? store.get().get(tabId)?.controller === "agent" || deps.keepFromIdleClose(tabId) : mustStayAwake(tabId);
  const allowedLoopbackOriginFor = (tabId: string, wc: Electron.WebContents): string | null =>
    deps.authorizedLoopbackOrigin ? deps.authorizedLoopbackOrigin(tabId) : canonicalLoopbackOrigin(wc.isDestroyed() ? "" : wc.getURL());
  const egressRegistry = createWebContentsEgressRegistry({
    isAgentWebContents: (id) => { const tid = store.tabIdForWebContents(id); return tid !== null && isAgentOwnedTab(tid); },
    getAllowedLoopbackOrigin: (id, wc) => { const tid = store.tabIdForWebContents(id); return tid !== null ? allowedLoopbackOriginFor(tid, wc as Electron.WebContents) : null; },
    isExplicitAgentNav: (id, url) => { const tid = store.tabIdForWebContents(id); return tid !== null && deps.isExplicitAgentLoopbackNav?.(tid, url) === true; },
    egress: deps.egress, onBlocked: (id, _u, reason) => port.log(`Blocked agent egress. webContentsId=${id} reason=${reason}`),
  });
  const popupLifecycles = new Map<string, ReturnType<typeof createPreviewPopupLifecycle>>();
  const attached = new Map<number, ManagedListeners>();
  const openLinkListeners = new Set<OpenLinkListener>();
  const closingTabIds = new Set<string>();
  const tabLifecycleLocks = new Map<string, { readonly lock: AsyncLock; users: number }>();
  const tabLifecycleGenerations = new Map<string, number>();
  let nextTabLifecycleGeneration = 0;
  const idleReservations = new Map<string, { id: string; version: number; guest: number; expires: number; active: boolean; cancelPending: boolean; timer: unknown; settled: Promise<void>; settle: () => void }>();
  let reservationSequence = 0;
  let disposing = false;
  // A guest can fail its first load before registerWebview installs its tab listeners.
  const guestLoadFailures = new Map<number, PreviewAutomationLoadError>();
  const crashRecovery = createRendererCrashRecovery({ port, store, control, onGone: (id, failure) => guestLoadFailures.set(id, failure) });
  const paintWatches = new Map<number, ReturnType<typeof watchFirstPaint>>();
  const ensurePaintWatch = (wc: Electron.WebContents) => {
    const existing = paintWatches.get(wc.id);
    if (existing) return existing;
    const watch = watchFirstPaint(wc, port);
    paintWatches.set(wc.id, watch);
    return watch;
  };
  const disposePaintWatch = (id: number) => { paintWatches.get(id)?.dispose(); paintWatches.delete(id); };
  const activeDownloadCounts = new Map<number, number>();
  const downloadListeners = new Map<number, { readonly session: Electron.Session; readonly listener: (event: Electron.Event, item: Electron.DownloadItem, downloadWebContents: Electron.WebContents) => void }>();

  const withTabLifecycleLock = async <A>(tabId: string, work: () => Promise<A>): Promise<A> => {
    const lifecycle = tabLifecycleLocks.get(tabId) ?? { lock: new AsyncLock(), users: 0 };
    lifecycle.users += 1;
    tabLifecycleLocks.set(tabId, lifecycle);
    try {
      return await lifecycle.lock.run(work);
    } finally {
      lifecycle.users -= 1;
      if (lifecycle.users === 0 && tabLifecycleLocks.get(tabId) === lifecycle) {
        tabLifecycleLocks.delete(tabId);
      }
    }
  };

  const emitOpenLink = (event: DesktopPreviewOpenLinkEvent): void => {
    for (const listener of [...openLinkListeners])
      store.deliverEvent("open-link", event.tabId, () => listener(event));
  };

  /** Read zoom after awaits so concurrent zoom actions cannot be rolled back by an older snapshot. */
  const assertTabZoom = (tabId: string): void => {
    const tab = store.get().get(tabId);
    if (!tab || tab.webContentsId == null) return;
    const wc = port.fromId(tab.webContentsId);
    if (!wc || wc.isDestroyed()) return;
    try {
      attempt({ operation: "assertTabZoom", tabId, webContentsId: wc.id }, () =>
        wc.setZoomFactor(tab.zoomFactor),
      );
    } catch {
      // v1: Effect.ignore.
    }
  };

  /** Read committed mute and current guest at call time so stale snapshots cannot roll back newer actions. */
  const assertTabAudioMuted = (tabId: string): void => {
    const tab = store.get().get(tabId);
    if (!tab || tab.webContentsId == null) return;
    const wc = port.fromId(tab.webContentsId);
    if (!wc || wc.isDestroyed()) return;
    attempt({ operation: "assertTabAudioMuted", tabId, webContentsId: wc.id }, () =>
      wc.setAudioMuted(tab.audioMuted),
    );
  };

  const syncTabAudible = (tabId: string, wc: Electron.WebContents, audible: boolean): void => {
    if (wc.isDestroyed()) return;
    const current = store.get().get(tabId);
    if (
      !current ||
      current.webContentsId !== wc.id ||
      port.fromId(wc.id) !== wc ||
      current.audible === audible
    ) {
      return;
    }
    const state: PreviewTabState = { ...current, audible, updatedAt: store.nowIso() };
    store.set(tabId, state);
    store.emitIfCurrent(tabId, state);
  };

  const syncTabDownloading = (tabId: string, wc: Electron.WebContents, downloading: boolean): void => {
    if (wc.isDestroyed()) return;
    const current = store.get().get(tabId);
    if (!current || current.webContentsId !== wc.id || port.fromId(wc.id) !== wc || current.downloading === downloading) return;
    const state: PreviewTabState = { ...current, downloading, updatedAt: store.nowIso() };
    store.set(tabId, state);
    store.emitIfCurrent(tabId, state);
  };
  const requireWebContents = (tabId: string): Electron.WebContents => {
    const tab = store.get().get(tabId);
    if (!tab) {
      const popupWc = resolveLiveTabOrPopupWebContents(tabId, undefined, port.fromId, popupRegistry.getPopup);
      if (popupWc) return popupWc;
      throw new PreviewTabNotFoundError({ tabId });
    }
    if (tab.webContentsId == null) throw new PreviewWebviewNotInitializedError({ tabId });
    const wc = port.fromId(tab.webContentsId);
    if (!wc) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: tab.webContentsId });
    return wc;
  };
  const cleanupDownloadListener = (webContentsId: number): void => {
    const download = downloadListeners.get(webContentsId);
    try {
      if (!download) return;
      try { download.session.off("will-download", download.listener); } catch (e) { port.log(`download listener detach failed: ${String(e)}`); }
      try { void releaseEphemeralGuest(download.session, webContentsId).catch((e) => port.log(`browser session release failed: ${String(e)}`)); } catch (e) { port.log(`browser session release failed: ${String(e)}`); }
    } finally { downloadListeners.delete(webContentsId); activeDownloadCounts.delete(webContentsId); }
  };
  const detachListeners = (webContentsId: number): void => {
    try { jsDialogs.disposeFor(webContentsId, { closing: true }); } catch { /* destroyed */ }
    try { disposePaintWatch(webContentsId); } catch { /* destroyed */ }
    try { egressRegistry.dispose(webContentsId); } catch { /* destroyed */ }
    try { cleanupDownloadListener(webContentsId); } catch { /* destroyed */ }
    const managed = attached.get(webContentsId);
    attached.delete(webContentsId);
    if (!managed) return;
    try { managed.cancelFaviconCapture(); } catch { /* ignore */ }
    try { managed.dispose(); } catch { /* destroyed */ }
  };
  const detachGuest = (webContentsId: number): Promise<void> =>
    Promise.all([control.detachControlSession(webContentsId), detachListeners(webContentsId)]).then(
      () => undefined,
    );
  const attachListeners = (tabId: string, wc: Electron.WebContents): void => {
    crashRecovery.watch(wc);
    const detachLifecycle = control.attachGuestLifecycle(tabId, wc, deps.mainWindow);
    const attachmentId = Symbol();
    let popups: ReturnType<typeof createPreviewPopupLifecycle> | undefined;
    let detachInput: (() => void) | undefined;
    let detachSchemeGuard: (() => void) | undefined;
    const cookieFlush = createCookieFlushScheduler({
      flushPartition: async () => { await (wc.session as { cookies?: { flushStore?(): Promise<void> } } | undefined)?.cookies?.flushStore?.(); },
      setTimeoutFn: (fn, ms) => port.setTimeout(fn, ms) as ReturnType<typeof setTimeout>,
      clearTimeoutFn: (timer) => port.clearTimeout(timer),
    });
    let documentId = 0;
    let rendererUnresponsive = false;
    const publishResponsiveness = () => {
      const current = store.get().get(tabId);
      if (!current || current.webContentsId !== wc.id || port.fromId(wc.id) !== wc || wc.isDestroyed()) return;
      if (current.unresponsive !== rendererUnresponsive) store.update(tabId, { unresponsive: rendererUnresponsive });
    };
    const onUnresponsive = () => { rendererUnresponsive = true; publishResponsiveness(); };
    const onResponsive = () => { rendererUnresponsive = false; publishResponsiveness(); };
    const onLoadingStart = () => { sync(); };
    const onLoadingStop = () => { sync(); };
    let nextRequestId = 0;
    let activeCapture: {
      readonly controller: AbortController;
      readonly documentId: number;
      readonly eventKey: string;
      readonly requestId: number;
    } | null = null;
    const cancelFaviconCapture = () => {
      documentId += 1;
      activeCapture?.controller.abort();
      activeCapture = null;
    };
    const syncState = (preserveLoadFailure: boolean, confirmedNavigation = false): void => {
      if (wc.isDestroyed()) return;
      const computedNavStatus = PreviewNavigation.computeNavStatus(wc);
      const canGoBack = wc.navigationHistory.canGoBack();
      const canGoForward = wc.navigationHistory.canGoForward();
      const current = store.get().get(tabId);
      if (!current || current.webContentsId !== wc.id || port.fromId(wc.id) !== wc) return;
      const crash = preserveLoadFailure && computedNavStatus.kind === "Success" ? crashRecovery.failureOf(wc) : undefined;
      // did-stop-loading follows did-fail-load without proving successful navigation.
      const navStatus = crash ? { kind: "LoadFailed" as const, title: wc.getTitle(), ...crash } :
        preserveLoadFailure &&
        current.navStatus.kind === "LoadFailed" &&
        computedNavStatus.kind === "Success"
          ? current.navStatus
          : computedNavStatus;
      const clearFavicon =
        confirmedNavigation &&
        current.favicon !== undefined &&
        safeHttpOrigin(current.favicon.pageUrl) !==
          safeHttpOrigin(navStatus.kind === "Idle" ? wc.getURL() : navStatus.url);
      const { favicon: _favicon, ...currentWithoutFavicon } = current;
      const state: PreviewTabState = {
        ...(clearFavicon ? currentWithoutFavicon : current),
        navStatus,
        canGoBack,
        canGoForward,
        // Guest zoom inherits app zoom; mirroring it would overwrite the tab's own setting.
        updatedAt: store.nowIso(),
      };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    };
    const sync = () => syncState(true);
    const syncNavigation = () => {
      syncState(false, true);
      if (!isAgentOwnedTab(tabId)) cookieFlush.schedule(tabId);
    };
    const syncInPageNavigation = () => syncState(false);
    const restoreRecordingCursor = () => deps.screencast.restoreRecordingCursor(tabId, wc);
    const navigationStarted = (
      event: Electron.Event<Electron.WebContentsDidStartNavigationEventParams>,
    ) => {
      if (event.isMainFrame && !event.isSameDocument) cancelFaviconCapture();
    };
    const audioStateChanged = (
      event: Electron.Event<Electron.WebContentsAudioStateChangedEventParams>,
    ) => syncTabAudible(tabId, wc, event.audible);
    const publishFavicon = (input: {
      readonly captureDocumentId: number;
      readonly dataUrl: string;
      readonly pageUrl: string;
      readonly requestId: number;
    }): void => {
      const pageOrigin = safeHttpOrigin(input.pageUrl);
      const managed = attached.get(wc.id);
      if (
        !pageOrigin ||
        wc.isDestroyed() ||
        port.fromId(wc.id) !== wc ||
        managed?.attachmentId !== attachmentId ||
        activeCapture?.documentId !== input.captureDocumentId ||
        activeCapture.requestId !== input.requestId ||
        safeHttpOrigin(wc.getURL()) !== pageOrigin
      ) {
        return;
      }
      const capturedAt = port.now();
      const current = store.get().get(tabId);
      if (
        !current ||
        current.webContentsId !== wc.id ||
        port.fromId(wc.id) !== wc ||
        activeCapture?.documentId !== input.captureDocumentId ||
        activeCapture.requestId !== input.requestId
      ) {
        return;
      }
      const state: PreviewTabState = {
        ...current,
        favicon: { dataUrl: input.dataUrl, pageUrl: pageOrigin, capturedAt },
        updatedAt: store.nowIso(),
      };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    };
    const faviconUpdated = (_event: Event, rawCandidates: ReadonlyArray<string>): void => {
      const pageUrl = stripPreviewUrlUserinfo(wc.getURL());
      if (!safeHttpOrigin(pageUrl)) return;
      const candidates = selectFaviconCandidates(rawCandidates);
      if (candidates.length === 0) return;
      const eventKey = JSON.stringify([pageUrl, ...candidates]);
      if (activeCapture?.eventKey === eventKey) return;
      activeCapture?.controller.abort();
      const captureDocumentId = documentId;
      const requestId = ++nextRequestId;
      const controller = new AbortController();
      activeCapture = { controller, documentId: captureDocumentId, eventKey, requestId };
      void captureFavicon({ webContents: wc, pageUrl, candidates, signal: controller.signal })
        .then(
          (result) => {
            if (result.kind === "captured")
              publishFavicon({ captureDocumentId, dataUrl: result.dataUrl, pageUrl, requestId });
          },
          (cause: unknown) => {
            if (controller.signal.aborted) return;
            const error = new PreviewOperationError({
              operation: "captureFavicon",
              tabId,
              webContentsId: wc.id,
              cause,
            });
            port.log(`Favicon capture failed. ${error.message}: ${String(cause)}`);
          },
        )
        .finally(() => {
          if (activeCapture?.requestId === requestId) activeCapture = null;
        });
    };
    const failed = (
      _event: Event,
      code: number,
      description: string,
      validatedUrl: string,
      isMainFrame: boolean,
    ): void => {
      if (code === -3 || !isMainFrame || wc.isDestroyed()) return;
      clearErrorPageScriptMarker(wc);
      const url = stripPreviewUrlUserinfo(validatedUrl || wc.getURL());
      const current = store.get().get(tabId);
      if (!current || current.webContentsId !== wc.id || wc.isDestroyed() || port.fromId(wc.id) !== wc) {
        return;
      }
      const state: PreviewTabState = {
        ...current,
        navStatus: { kind: "LoadFailed", url, title: wc.getTitle(), code, description, ...committedMark(wc) },
        updatedAt: store.nowIso(),
      };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    };
    const dispose = () => {
      try { detachLifecycle(); } catch { /* destroyed guest */ }
      try {
        cancelFaviconCapture();
        void cookieFlush.flushPendingNow().finally(() => cookieFlush.dispose());
        detachSchemeGuard?.();
        if (popups && popupLifecycles.get(tabId) === popups) popupLifecycles.delete(tabId);
        popups?.dispose();
        wc.off("did-start-navigation", navigationStarted);
        wc.off("did-navigate", syncNavigation);
        wc.off("did-navigate-in-page", syncInPageNavigation);
        wc.off("page-title-updated", sync);
        wc.off("page-favicon-updated", faviconUpdated as never);
        wc.off("did-start-loading", onLoadingStart);
        wc.off("did-stop-loading", onLoadingStop);
        wc.off("unresponsive", onUnresponsive);
        wc.off("responsive", onResponsive);
        wc.off("dom-ready", restoreRecordingCursor);
        wc.off("did-fail-load", failed as never);
        wc.off("audio-state-changed", audioStateChanged);
      } catch { /* v1: attempt({ operation: "detachListeners" }).pipe(Effect.ignore). */ }
      finally { try { detachInput?.(); } catch { /* destroyed */ } }
    };
    try {
      attempt({ operation: "attachListeners", tabId, webContentsId: wc.id }, () => {
        if (!egressRegistry.has(wc.id)) egressRegistry.install(wc as never);
        detachSchemeGuard = installGuestNavigationSchemeGuard(wc, { allowLocalPreview: true, onBlocked: (kind) => port.log(`Blocked guest ${kind} to disallowed scheme. tabId=${tabId}`) });
        const isAgentOrBackground = (): boolean => isAgentOrBackgroundFor(tabId, wc);
        const popupLifecycle = createPreviewPopupLifecycle(wc, input.syncMenuShortcuts, {
          openerTabId: tabId, isAgentOrBackground, isAgent: (id) => isAgentOwnedTab(tabId) && deps.isPrivatePopup?.(id) !== true, getAllowedLoopbackOrigin: () => allowedLoopbackOriginFor(tabId, wc), ...(deps.egress ? { egress: deps.egress } : {}), onEgressBlocked: (_u, reason) => port.log(`Blocked agent popup egress. openerTabId=${tabId} reason=${reason}`), registry: popupRegistry, popupPreload: deps.popupPreload, ...(createManagedHost ? { createManagedHost } : {}), isAgentDriven: (sourceTabId) => input.isHumanControlling?.(sourceTabId) !== true && deps.isPrivatePopup?.(sourceTabId) !== true && isAgentDrivenFor(tabId) === true,
          onLimitRefused: noticePopupLimit((sourceTabId) => dialogWcId(sourceTabId), jsDialogs, port.log), onAttachWebContents: (popupWc, meta) => { alignUserAgentWithRequests(popupWc); return composePopupAttachCleanup(jsDialogs.install(popupWc, { tabId: meta.tabId, isAgentOrBackground: () => (input.isHumanControlling?.(meta.tabId) === true || deps.isPrivatePopup?.(meta.tabId) === true ? false : isAgentOrBackgroundFor(tabId, popupWc)), isAgentDriven: () => input.isHumanControlling?.(meta.tabId) !== true && deps.isPrivatePopup?.(meta.tabId) !== true && isAgentDrivenFor(tabId) === true, ...(deps.onPersonDialog ? { onPersonDialog: deps.onPersonDialog } : {}) }), control, popupWc.id, input.attach(meta.tabId, popupWc)); },
        });
        popups = popupLifecycle;
        popupLifecycles.set(tabId, popupLifecycle);
        jsDialogs.install(wc, { tabId, isAgentOrBackground, isAgentDriven: () => isAgentDrivenFor(tabId) === true, ...(deps.onPersonDialog ? { onPersonDialog: deps.onPersonDialog } : {}) });
        wc.setIgnoreMenuShortcuts(true);
        wc.on("did-start-navigation", navigationStarted);
        wc.on("did-navigate", syncNavigation);
        wc.on("did-navigate-in-page", syncInPageNavigation);
        wc.on("page-title-updated", sync);
        wc.on("page-favicon-updated", faviconUpdated as never);
        wc.on("did-start-loading", onLoadingStart);
        wc.on("did-stop-loading", onLoadingStop);
        wc.on("unresponsive", onUnresponsive);
        wc.on("responsive", onResponsive);
        wc.on("dom-ready", restoreRecordingCursor);
        wc.on("did-fail-load", failed as never);
        wc.on("audio-state-changed", audioStateChanged);
        wc.setWindowOpenHandler((details) => {
          if (isAgentOwnedTab(tabId) && !isBlankPopupUrl(details.url)) {
            const verdict = checkAgentPopupOpenUrl(details.url, { sourceUrl: wc.isDestroyed() ? "" : wc.getURL(), allowedLoopbackOrigin: allowedLoopbackOriginFor(tabId, wc) });
            if (!verdict.allowed) { port.log(`Blocked agent window.open egress. tabId=${tabId} reason=${verdict.reason}`); return { action: "deny" }; }
          }
          const action = previewWindowOpenAction(details);
          if (action === "popup" || (action === "new-tab" && isAgentOwnedTab(tabId) && !(deps.isClaimedPersonTab?.(tabId) === true && isAgentDrivenFor(tabId) === false))) return popupLifecycle.open(details);
          if (action === "new-tab") { emitOpenLink({ tabId, url: stripPreviewUrlUserinfo(details.url), background: details.disposition === "background-tab" || isAgentOrBackground() }); return { action: "deny" }; }
          return { action: "deny" };
        });
        detachInput = input.attach(tabId, wc);
      });
    } catch (error) {
      dispose();
      throw error;
    }
    attached.set(wc.id, { attachmentId, cancelFaviconCapture, dispose, webContents: wc });
  };
  const createTabUnlocked = (tabId: string, defaults?: DesktopPreviewTabDefaults): PreviewTabState => {
    const existing = store.get().get(tabId);
    const state: PreviewTabState = existing ?? {
      tabId, webContentsId: null, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: normalizeZoomFactor(defaults?.zoomFactor), pictureInPicture: false,
      colorScheme: defaults?.colorScheme ?? "system", audioMuted: defaults?.audioMuted ?? false,
      audible: false, controller: "none", capturing: false, unresponsive: false,
      downloading: false, slowLoading: false, updatedAt: store.nowIso(),
    };
    if (!existing) {
      store.set(tabId, state);
      tabLifecycleGenerations.set(tabId, ++nextTabLifecycleGeneration);
    }
    store.emit(tabId, state);
    return state;
  };

  const createTab = (tabId: string, defaults?: DesktopPreviewTabDefaults): Promise<PreviewTabState> =>
    withTabLifecycleLock(tabId, async () => createTabUnlocked(tabId, defaults));
  const closeTabUnlocked = async (tabId: string): Promise<void> => {
    const closedTab = store.get().get(tabId);
    if (!closedTab) return;
    tabLifecycleGenerations.delete(tabId);
    store.replace(
      replaceMap(store.get(), (copy) => {
        copy.delete(tabId);
      }),
    );
    if (closedTab.webContentsId != null) await detachGuest(closedTab.webContentsId);
    const closed: PreviewTabState = {
      ...closedTab, webContentsId: null, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: DEFAULT_ZOOM_FACTOR, pictureInPicture: false, colorScheme: "system", audioMuted: false,
      audible: false, controller: "none", capturing: false, unresponsive: false, downloading: false,
      slowLoading: false, updatedAt: store.nowIso(),
    };
    store.emit(tabId, closed);
  };

  const clearReservation = (tabId: string): void => {
    const reservation = idleReservations.get(tabId);
    if (!reservation) return;
    port.clearTimeout(reservation.timer);
    idleReservations.delete(tabId);
    closingTabIds.delete(tabId);
    reservation.settle();
  };
  const reserveIdleTabClose = (tabId: string, guest: number, version: number): Promise<string | null> =>
    withTabLifecycleLock(tabId, () => deps.screencast.withIdleSession(tabId, () => {
      const tab = store.get().get(tabId);
      const wc = port.fromId(guest);
      if (disposing || !tab || tab.webContentsId !== guest || !wc || wc.isDestroyed() || closingTabIds.has(tabId) ||
        tab.controller !== "none" || tab.audible || tab.downloading === true || tab.pictureInPicture || tab.capturing ||
        tab.unresponsive !== false || tab.navStatus.kind === "Loading" || wc.isLoadingMainFrame() || wc.isCurrentlyAudible() || idleCloseBlocked(tabId)) return null;
      const id = `${++reservationSequence}`;
      let settle!: () => void;
      const settled = new Promise<void>((resolve) => { settle = resolve; });
      const reservation = { id, version, guest, expires: port.now() + 60_000, active: false, cancelPending: false, timer: undefined as unknown, settled, settle };
      closingTabIds.add(tabId);
      idleReservations.set(tabId, reservation);
      reservation.timer = port.setTimeout(() => {
        void withTabLifecycleLock(tabId, async () => {
          if (idleReservations.get(tabId) !== reservation) return;
          if (reservation.active) reservation.cancelPending = true;
          else clearReservation(tabId);
        });
      }, 60_000);
      return id;
    }));
  const matchingReservation = (tabId: string, id: string, version: number) => {
    const r = idleReservations.get(tabId);
    return r?.id === id && r.version === version ? r : undefined;
  };
  const beginIdleTabCleanup = (tabId: string, id: string, version: number): Promise<boolean> =>
    withTabLifecycleLock(tabId, async () => {
      const r = matchingReservation(tabId, id, version);
      const wc = r && port.fromId(r.guest);
      if (!r || r.active || r.cancelPending || port.now() >= r.expires || !wc || wc.isDestroyed() || store.get().get(tabId)?.webContentsId !== r.guest) { if (r && !r.active) clearReservation(tabId); return false; }
      r.active = true;
      return true;
    });
  const requestIdleTabCloseCancel = (tabId: string, id: string, version: number): Promise<void> =>
    withTabLifecycleLock(tabId, async () => {
      const r = matchingReservation(tabId, id, version);
      if (r?.active) r.cancelPending = true;
      else if (r) clearReservation(tabId);
    });
  const cancelIdleTabClose = (tabId: string, id: string, version: number): Promise<void> =>
    withTabLifecycleLock(tabId, async () => { if (matchingReservation(tabId, id, version)) clearReservation(tabId); });
  /** The guest of a begun idle close, not cancelled or expired, still the tab's guest (finish; the hibernation poster). */
  const activeIdleCloseGuest = (tabId: string, id: string, version: number): number | null => { const r = matchingReservation(tabId, id, version); return r && r.active && !r.cancelPending && port.now() < r.expires && store.get().get(tabId)?.webContentsId === r.guest ? r.guest : null; };
  const finishIdleTabClose = (tabId: string, id: string, version: number): Promise<boolean> =>
    withTabLifecycleLock(tabId, async () => {
      const guest = activeIdleCloseGuest(tabId, id, version), tab = store.get().get(tabId), wc = guest === null ? null : port.fromId(guest);
      if (!tab || !wc || wc.isDestroyed() || wc.isCurrentlyAudible() || wc.isLoadingMainFrame() || tab.audible || tab.downloading === true ||
        tab.controller !== "none" || tab.pictureInPicture || tab.capturing || tab.unresponsive !== false || tab.navStatus.kind === "Loading" || idleCloseBlocked(tabId)) return false;
      deps.onIdleClose?.(tabId); await closeTabUnlocked(tabId); // removes the tab from the store before its first await: nothing slips in after the checks
      clearReservation(tabId);
      return true;
    });

  const closeTab = async (tabId: string): Promise<void> => {
    const reservation = idleReservations.get(tabId);
    if (reservation) {
      await requestIdleTabCloseCancel(tabId, reservation.id, reservation.version);
      await reservation.settled;
    }
    if (closingTabIds.has(tabId)) return;
    closingTabIds.add(tabId);
    try {
      await withTabLifecycleLock(tabId, () => closeTabUnlocked(tabId));
    } finally {
      closingTabIds.delete(tabId);
    }
  };
  const isStale = (tabId: string, expectedGeneration: number | undefined) =>
    !store.get().get(tabId) ||
    tabLifecycleGenerations.get(tabId) !== expectedGeneration ||
    closingTabIds.has(tabId);
  const registerWebviewUnlocked = async (
    tabId: string,
    webContentsId: number,
    expectedGeneration: number | undefined,
  ): Promise<void> => {
    const tab = store.get().get(tabId);
    if (!tab || isStale(tabId, expectedGeneration)) throw new PreviewTabNotFoundError({ tabId });
    const wc = port.fromId(webContentsId);
    const mainWindow = deps.mainWindow();
    if (
      !wc ||
      wc.isDestroyed() ||
      wc.getType() !== "webview" ||
      (mainWindow !== undefined &&
        !mainWindow.isDestroyed() &&
        wc.hostWebContents !== mainWindow.webContents)
    ) {
      throw new PreviewWebContentsNotFoundError({ tabId, webContentsId });
    }
    const currentAttachment = attached.get(webContentsId);
    await deps.screencast.keepFrameCaptureWebContentsUnthrottled(tabId, wc);
    // prepareWebview throttles every guest; a tab that must stay awake (an agent's tab) runs unthrottled when hidden.
    if (mustStayAwake(tabId)) try { wc.setBackgroundThrottling?.(false); } catch { /* destroyed guest */ }
    if (tab.webContentsId === webContentsId && currentAttachment?.webContents === wc) {
      assertTabZoom(tabId);
      return;
    }
    const replacedWebContentsId =
      tab.webContentsId != null &&
      (tab.webContentsId !== webContentsId || currentAttachment?.webContents !== wc)
        ? tab.webContentsId
        : null;
    if (replacedWebContentsId !== null) await detachGuest(replacedWebContentsId);
    const currentTab = store.get().get(tabId);
    if (!currentTab || isStale(tabId, expectedGeneration)) throw new PreviewTabNotFoundError({ tabId });
    // Restore the tab's zoom before publishing the guest so it never paints at inherited app zoom.
    attempt({ operation: "registerWebview.restoreZoomFactor", tabId, webContentsId }, () =>
      wc.setZoomFactor(currentTab.zoomFactor),
    );
    // Replacement guests start unmuted; restore mute before publishing them.
    attempt({ operation: "registerWebview.restoreAudioMuted", tabId, webContentsId }, () =>
      wc.setAudioMuted(currentTab.audioMuted),
    );
    attachListeners(tabId, wc);
    const readAudible = (): boolean => {
      try {
        return attempt({ operation: "registerWebview.readAudible", tabId, webContentsId }, () =>
          wc.isCurrentlyAudible(),
        );
      } catch {
        return false;
      }
    };
    const attachedAudible = readAudible();
    const current = store.get().get(tabId);
    if (!current || isStale(tabId, expectedGeneration)) {
      await detachGuest(webContentsId);
      throw new PreviewTabNotFoundError({ tabId });
    }
    const pendingUrl = current.navStatus.kind === "Loading" ? current.navStatus.url : null;
    const failure = guestLoadFailures.get(webContentsId);
    const { favicon: _favicon, ...currentWithoutFavicon } = current;
    const registered: PreviewTabState = {
      ...currentWithoutFavicon,
      webContentsId,
      navStatus:
        failure && (pendingUrl === null || pendingUrl === failure.url)
          ? { kind: "LoadFailed", title: wc.getTitle(), ...failure }
          : pendingUrl === null
            ? PreviewNavigation.computeNavStatus(wc)
            : current.navStatus,
      canGoBack: wc.navigationHistory.canGoBack(),
      canGoForward: wc.navigationHistory.canGoForward(),
      audible: attachedAudible,
      unresponsive: false,
      downloading: (activeDownloadCounts.get(webContentsId) ?? 0) > 0,
      slowLoading: false,
      ...(deps.isAgentActive?.(tabId) ? { agentActive: true } : {}),
      updatedAt: store.nowIso(),
    };
    store.set(tabId, registered);
    // Concurrent actions targeted the previous guest; reconcile this one with committed zoom and mute.
    assertTabZoom(tabId);
    try { assertTabAudioMuted(tabId); } catch { /* v1: Effect.ignore */ }
    if (isAgentOwnedTab(tabId)) await (control.restoreControlSessionBounded?.(tabId, wc, 1_500) ?? control.restoreControlSession(tabId, wc));
    else void control.restoreControlSession(tabId, wc);
    store.emitIfCurrent(tabId, registered);
    // Ownership checks dropped pre-attach audibility events; reconcile through the event path.
    syncTabAudible(tabId, wc, readAudible());
    const latestNavStatus = store.get().get(tabId)?.navStatus;
    if (latestNavStatus?.kind === "Loading") ensurePaintWatch(wc).startIfNeeded();
    ensurePaintWatch(wc).subscribe((slowLoading) => {
      const current = store.get().get(tabId);
      if (current?.webContentsId === wc.id && port.fromId(wc.id) === wc && !wc.isDestroyed() && current.slowLoading !== slowLoading)
        store.update(tabId, { slowLoading });
    });
    if (
      pendingUrl &&
      latestNavStatus?.kind === "Loading" &&
      latestNavStatus.url === pendingUrl &&
      !wc.isDestroyed() &&
      wc.getURL() !== pendingUrl
    ) {
      void attemptPromise({ operation: "registerWebview.loadPendingUrl", tabId, webContentsId }, () =>
        wc.loadURL(pendingUrl),
      ).catch(() => undefined);
    }
  };

  const registerWebview = (tabId: string, webContentsId: number): Promise<void> => {
    const expectedGeneration = tabLifecycleGenerations.get(tabId);
    return withTabLifecycleLock(tabId, () =>
      registerWebviewUnlocked(tabId, webContentsId, expectedGeneration),
    );
  };

  // Clears a tab's dead guest so callers see "no webview" until the renderer registers a new one.
  const detachDestroyedWebContents = async (tabId: string, webContentsId: number): Promise<void> => {
    const expectedAttachment = attached.get(webContentsId);
    await withTabLifecycleLock(tabId, async () => {
      const currentTab = store.get().get(tabId);
      const currentAttachment = attached.get(webContentsId);
      const currentWebContents = port.fromId(webContentsId);
      if (
        currentTab?.webContentsId !== webContentsId ||
        currentAttachment !== expectedAttachment ||
        (currentWebContents && !currentWebContents.isDestroyed())
      ) {
        return;
      }
      const reservation = idleReservations.get(tabId);
      if (reservation?.guest === webContentsId) {
        clearReservation(tabId);
      }
      await detachGuest(webContentsId);
      const [detached, next] = detachDestroyedTab(tabId, webContentsId)(store.get());
      store.replace(next);
      if (detached) store.emitIfCurrent(tabId, detached);
    });
  };

  // URL tabs can paint before registerWebview; set the background at attach time.
  const prepareWebview = async (wc: Electron.WebContents): Promise<void> => {
    if (wc.isDestroyed()) return;
    const webContentsId = wc.id;
    let session: Electron.Session;
    try {
      session = wc.session;
    } catch {
      return;
    }
    jsDialogs.install(wc, { isAgentOrBackground: () => { const id = store.tabIdForWebContents(webContentsId); return id !== null ? isAgentOrBackgroundFor(id, wc) : false; }, isAgentDriven: () => { const id = store.tabIdForWebContents(webContentsId); return id !== null && isAgentDrivenFor(id) === true; }, ...(deps.onPersonDialog ? { onPersonDialog: deps.onPersonDialog } : {}) });
    egressRegistry.install(wc as never); alignUserAgentWithRequests(wc);
    trackEphemeralGuest(session, webContentsId);
    try { if (typeof wc.setBackgroundThrottling === "function") wc.setBackgroundThrottling(true); } catch { /* destroyed guest */ }
    ensurePaintWatch(wc);
    crashRecovery.watch(wc); watchCommittedLoads(wc);
    const previousDownload = downloadListeners.get(webContentsId);
    if (previousDownload) { try { previousDownload.session.off("will-download", previousDownload.listener); } catch { /* destroyed */ } }
    const willDownload = (
      _event: Electron.Event,
      item: Electron.DownloadItem,
      downloadWebContents: Electron.WebContents,
    ) => {
      if (downloadWebContents.id !== webContentsId) return;
      // Ignore downloads already cancelled synchronously by an earlier session policy/cap listener.
      if (typeof item.getState === "function" && item.getState() !== "progressing") return;
      const count = (activeDownloadCounts.get(webContentsId) ?? 0) + 1;
      activeDownloadCounts.set(webContentsId, count);
      const tabId = store.tabIdForWebContents(webContentsId);
      if (tabId) syncTabDownloading(tabId, wc, true);
      item.once("done", () => {
        if (downloadListeners.get(webContentsId)?.listener !== willDownload) return;
        const next = Math.max(0, (activeDownloadCounts.get(webContentsId) ?? 1) - 1);
        activeDownloadCounts.set(webContentsId, next);
        const currentTabId = store.tabIdForWebContents(webContentsId);
        if (currentTabId) syncTabDownloading(currentTabId, wc, next > 0);
      });
    };
    downloadListeners.set(webContentsId, { session, listener: willDownload });
    session.on("will-download", willDownload);
    wc.on("did-start-navigation", (event) => {
      if (event.isMainFrame && !event.isSameDocument) { guestLoadFailures.delete(webContentsId); deps.onGuestPromptReset?.(webContentsId); }
    });
    wc.on("did-fail-load", (_event, code, description, validatedUrl, isMainFrame) => {
      if (code === -3 || !isMainFrame) return;
      guestLoadFailures.set(webContentsId, { url: stripPreviewUrlUserinfo(validatedUrl || (wc.isDestroyed() ? "" : wc.getURL())), code, description, ...committedMark(wc) });
    });
    const onDestroyed = () => {
      try { if (downloadListeners.get(webContentsId)?.listener === willDownload) cleanupDownloadListener(webContentsId); }
      catch (e) { port.log(`download listener cleanup failed on destroy: ${String(e)}`); }
      finally {
        try { disposePaintWatch(webContentsId); } catch { /* destroyed */ }
        try { egressRegistry.dispose(webContentsId); } catch { /* destroyed */ }
        guestLoadFailures.delete(webContentsId);
        deps.onGuestPromptReset?.(webContentsId);
        const tabId = store.tabIdForWebContents(webContentsId);
        if (tabId) void detachDestroyedWebContents(tabId, webContentsId).catch(() => undefined);
        try { void Promise.resolve(control.detachControlSession(webContentsId)).catch(() => undefined); } catch { /* destroyed */ }
      }
    };
    wc.on("destroyed", onDestroyed);
    try {
      await control.ensureControlSession(wc);
    } catch (cause) {
      port.log(
        `Preview webview control session was not opened on attach. webContentsId=${webContentsId} cause=${String(cause)}`,
      );
    }
  };

  /** A caller's deadline (P3-S relay) that has passed: nothing is sent to the page. */
  const expired = (deadlineAt: number | undefined): boolean => deadlineAt !== undefined && deadlineClock() >= deadlineAt;
  const navigate = async (tabId: string, rawUrl: string, deadlineAt?: number, held?: () => boolean): Promise<void> => {
    if (closingTabIds.has(tabId)) throw new PreviewTabNotFoundError({ tabId });
    const url = attempt({ operation: "navigate.normalizeUrl", tabId }, () => normalizePreviewUrl(rawUrl));
    if (expired(deadlineAt)) throw new DispatchExpiredError();
    const current = store.get().get(tabId);
    if (!current) {
      const popup = popupRegistry.getPopup(tabId);
      if (popup || isManagedPopupTabId(tabId)) {
        await navigateManagedPopup({ tabId, url, popup, control, deadlineAt, expired });
        return;
      }
    }
    const pending: PreviewTabState = {
      tabId,
      webContentsId: current?.webContentsId ?? null,
      navStatus: {
        kind: "Loading",
        url,
        title: current?.navStatus.kind === "Idle" || !current ? "" : current.navStatus.title,
      },
      canGoBack: current?.canGoBack ?? false,
      canGoForward: current?.canGoForward ?? false,
      zoomFactor: current?.zoomFactor ?? DEFAULT_ZOOM_FACTOR,
      pictureInPicture: current?.pictureInPicture ?? false,
      colorScheme: current?.colorScheme ?? "system",
      // Keep audibility until Chromium replaces the document; clearing it here can lose the final transition.
      audioMuted: current?.audioMuted ?? false,
      audible: current?.audible ?? false,
      controller: current?.controller ?? "none",
      capturing: current?.capturing ?? false,
      ...(current?.unresponsive !== undefined ? { unresponsive: current.unresponsive } : {}),
      ...(current?.downloading !== undefined ? { downloading: current.downloading } : {}),
      slowLoading: false,
      ...(current?.favicon ? { favicon: current.favicon } : {}),
      updatedAt: store.nowIso(),
    };
    store.set(tabId, pending);
    store.emitIfCurrent(tabId, pending);
    if (pending.webContentsId == null) return;
    const webContentsId = pending.webContentsId;
    const wc = port.fromId(webContentsId);
    if (!wc || wc.isDestroyed()) {
      await detachDestroyedWebContents(tabId, webContentsId);
      return;
    }
    await control.leaveBusyPage(wc, deadlineAt);
    // Waiting for a busy page can outlast the caller's deadline: then the page is left alone and the pending
    // Loading state goes back to what it was.
    if (expired(deadlineAt) || held?.() === false) {
      if (current && store.get().get(tabId) === pending) {
        store.set(tabId, current);
        store.emitIfCurrent(tabId, current);
      }
      throw new DispatchExpiredError();
    }
    if (wc.getURL() === url) {
      attempt({ operation: "navigate.reload", tabId, webContentsId: wc.id }, () => wc.reload());
      return;
    }
    await attemptPromise({ operation: "navigate.loadURL", tabId, webContentsId: wc.id }, () =>
      loadUrlAllowingRedirects(wc, url, deadlineAt, deadlineClock),
    );
  };

  const withWebContents = async (
    operation: string,
    tabId: string,
    use: (wc: Electron.WebContents) => void | Promise<void>,
    deadlineAt?: number,
    held?: () => boolean,
  ): Promise<void> => {
    const wc = requireWebContents(tabId);
    if (expired(deadlineAt)) throw new DispatchExpiredError();
    if (PreviewNavigation.needsNavigationProbe(operation)) await control.leaveBusyPage(wc, deadlineAt);
    else await control.resumeIfFrozen(wc);
    if (expired(deadlineAt) || held?.() === false) throw new DispatchExpiredError();
    await attemptPromise({ operation, tabId, webContentsId: wc.id }, async () => { await use(wc); });
  };

  const applyZoom = async (tabId: string, transform: (current: number) => number): Promise<void> => {
    const tab = store.get().get(tabId);
    if (!tab) return;
    const next = transform(tab.zoomFactor);
    if (Math.abs(next - tab.zoomFactor) < ZOOM_EPSILON) return;
    if (tab.webContentsId != null) {
      const wc = port.fromId(tab.webContentsId);
      if (wc && !wc.isDestroyed()) {
        attempt({ operation: "applyZoom", tabId, webContentsId: wc.id }, () => wc.setZoomFactor(next));
      }
    }
    store.update(tabId, { zoomFactor: next });
  };

  const setAudioMuted = async (tabId: string, audioMuted: boolean): Promise<void> => {
    if (!store.get().get(tabId)) throw new PreviewTabNotFoundError({ tabId });
    // Serialize commit/apply, then read committed mute so concurrent toggles cannot reach Chromium out of order.
    await withTabLifecycleLock(tabId, async () => {
      const previous = store.get().get(tabId)?.audioMuted;
      const committed = previous !== undefined && previous !== audioMuted;
      if (committed) store.update(tabId, { audioMuted });
      try {
        assertTabAudioMuted(tabId);
      } catch (error) {
        // Roll back rejected mute commits so the UI reflects actual playback.
        if (committed) store.update(tabId, { audioMuted: previous });
        throw error;
      }
    });
  };

  const setColorScheme = async (tabId: string, colorScheme: DesktopPreviewColorScheme): Promise<void> => {
    const tab = store.get().get(tabId);
    if (!tab || tab.colorScheme === colorScheme) return;
    store.update(tabId, { colorScheme });
    const wc = tab.webContentsId != null ? port.fromId(tab.webContentsId) : null;
    if (wc && !wc.isDestroyed()) await control.applyColorScheme(tabId, wc);
  };
  const dialogWcId = (tabId: string): number | null => { const id = store.get().get(tabId)?.webContentsId; if (id != null) return id; const p = popupRegistry.getPopup(tabId)?.webContents; return p && !p.isDestroyed() ? p.id : null; };
  return {
    createTab, closeTab,
    disposeReservations: () => { disposing = true; for (const tabId of [...idleReservations.keys()]) clearReservation(tabId); for (const id of [...paintWatches.keys()]) disposePaintWatch(id); },
    reserveIdleTabClose, beginIdleTabCleanup, requestIdleTabCloseCancel, finishIdleTabClose, cancelIdleTabClose, activeIdleCloseGuest,
    registerWebview, prepareWebview, navigate, requireWebContents,
    isClosing: (tabId: string): boolean => closingTabIds.has(tabId),
    recordPageNotice: (webContentsId: number, message: string): void => jsDialogs.recordNotice(webContentsId, message),
    goBack: (tabId: string, deadlineAt?: number, held?: () => boolean) => withWebContents("goBack", tabId, (wc) => navigateHistoryAndWait(wc, "back", deadlineAt, deadlineClock), deadlineAt, held),
    goForward: (tabId: string, deadlineAt?: number, held?: () => boolean) => withWebContents("goForward", tabId, (wc) => navigateHistoryAndWait(wc, "forward", deadlineAt, deadlineClock), deadlineAt, held),
    refresh: (tabId: string) => withWebContents("refresh", tabId, (wc) => wc.reload()),
    reloadAndWait: (tabId: string, ignoreCache: boolean, deadlineAt?: number, held?: () => boolean) => withWebContents(ignoreCache ? "hardReload" : "refresh", tabId, (wc) => reloadAndWait(wc, ignoreCache, deadlineAt, deadlineClock), deadlineAt, held),
    stopLoading: (tabId: string) => withWebContents("stopLoading", tabId, (wc) => { stopLoad(wc); paintWatches.get(wc.id)?.cancel(); }),
    hardReload: (tabId: string) => withWebContents("hardReload", tabId, (wc) => wc.reloadIgnoringCache()),
    zoomIn: (tabId: string) => applyZoom(tabId, (current) => nextZoomLevel(current, "in")),
    zoomOut: (tabId: string) => applyZoom(tabId, (current) => nextZoomLevel(current, "out")),
    resetZoom: (tabId: string) => applyZoom(tabId, () => DEFAULT_ZOOM_FACTOR),
    setZoomFactor: (tabId: string, zoomFactor: number) => applyZoom(tabId, () => normalizeZoomFactor(zoomFactor)),
    setAudioMuted, setColorScheme,
    answerJavaScriptDialog: (tabId: string, answer: JavaScriptDialogAnswer): boolean => { const id = dialogWcId(tabId); return id != null ? jsDialogs.answer(id, answer) : false; },
    giveDialogsBack: (tabId: string): void => { const id = dialogWcId(tabId); if (id != null) jsDialogs.giveToPerson(id); },
    restoreForPerson: (tabId: string): void => { assertTabZoom(tabId); const id = store.get().get(tabId)?.webContentsId; const wc = id == null ? undefined : port.fromId(id); if (wc) control.settleHidden(tabId, wc); },
    hasOpenDialog: (tabId: string): boolean => { const id = dialogWcId(tabId); return id != null ? jsDialogs.hasOpen(id) : false; },
    waitForDialogOpen: (tabId: string) => { const id = dialogWcId(tabId); return id != null ? jsDialogs.waitForOpen(id) : { promise: new Promise<never>(() => undefined), cancel: () => undefined }; },
    waitForDialogClosed: (tabId: string) => { const id = dialogWcId(tabId); return id != null ? jsDialogs.waitForClose(id) : { promise: Promise.resolve(), cancel: () => undefined }; },
    observedDialog: (tabId: string) => { const id = dialogWcId(tabId); return id != null ? jsDialogs.observedDialog(id) : null; }, dialogState: (tabId: string) => { const id = dialogWcId(tabId); return id != null ? jsDialogs.getState(id) : null; }, recentAlerts: (tabId: string): ReadonlyArray<string> => { const id = dialogWcId(tabId); return id != null ? jsDialogs.recentAlerts(id).map((r) => r.message) : []; },
    openDevTools: async (tabId: string): Promise<void> => { const wc = requireWebContents(tabId); await control.resumeIfFrozen(wc); await control.openDevTools(tabId, wc); },
    subscribeOpenLinks: (listener: OpenLinkListener): (() => void) => { openLinkListeners.add(listener); return () => { openLinkListeners.delete(listener); }; },
    clearOpenLinkListeners: () => openLinkListeners.clear(),
    popupRegistry,
    listPopups: (openerTabId?: string) => popupRegistry.listPopups(openerTabId),
    getPopup: (popupTabId: string) => popupRegistry.getPopup(popupTabId),
    adoptPopup: (popupTabId: string): boolean => adoptManagedPopupTab(popupTabId, popupRegistry, popupLifecycles),
    /** v1 withTabLifecycleLock, for Recording.ts (start and stop run under the tab's lock). */
    withTabLifecycleLock,
  };
};
