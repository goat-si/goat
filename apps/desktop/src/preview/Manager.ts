// The desktop browser manager: composes TabLife, Input, ControlSession, Screencast and Recording (lane P3-B plan D2,
// 2a and 2b). Lifted from GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain TypeScript:
// setMainWindow :1458-1489 (the frame-capture half in Screencast.ts, stopAllRecordings on close :1478-1486 in
// Recording.ts; no picture-in-picture), destroy :3292-3307, the returned operations :3309-3360 (the slice-1, 2a and
// 2b subset of the v1 PreviewManager service :3362-3473, incl. startRecording / stopRecording / saveRecording /
// subscribeRecordingInputs). GOAT 2: subscribeRecordingPrivate, and a closed tab's recording ends with the tab.
import { redactAxTreePasswords } from "@goat2/browser-core";
import { createAnnotationCapture } from "./AnnotationCapture.ts";
import type { BeforeUnloadPrompt, JavaScriptDialogPresentation } from "./BrowserJavaScriptDialogs.ts";
import { createControlSessions } from "./ControlSession.ts";
import { dispatchGuestDirectInput, scrollAtPointViaCdp, scrollOffsetsAtPointViaCdp } from "./GuestDirectKeyInput.ts";
import { createGuestInput } from "./Input.ts";
import { createAutomationDomHelpers, type SessionLookup } from "./automation/AutomationDomHelpers.ts";
import { createInPageRunner } from "./automation/AutomationPageWitness.ts";
import { deadlineClock } from "./automation/AutomationPort.ts";
import { createAutomationPorts, parseThreadKey, type AgentTabRendererReadyResult } from "./automation/AutomationPorts.ts";
import type { AgentEgressOptions } from "./automation/egressGuard.ts";
import { syntheticPopupTabState } from "./automation/AutomationPopupBridge.ts";
import {
  collectChildFrameAxNodes,
  collectSafeInProcessFrameIds,
  collectSafeInProcessFrameUrls,
  createOopifRouter,
  hasOutOfProcessFrames,
  type FlattenedDebugger,
} from "./automation/OopifRouting.ts";
import { createManagedPopupRegistry } from "./PopupLifecycle.ts";
import { isSensitiveSubframeUrl } from "./CaptureRedaction.ts";
import { SNAPSHOT_STYLES, type AxNode, type DomSnapshot, type FrameTreeNode } from "./automation/ObservationDraftBuilder.ts";
import { rootScrollOf, snapshotInCssPixels, snapshotScaleOf } from "./automation/snapshotGeometry.ts";
import {
  attempt,
  CapturePageTimeoutError,
  PreviewAutomationDevToolsOpenError,
  PreviewCaptureRedactionError,
  PreviewMainWindowClosedError,
  PreviewOperationError,
  PreviewTabNotFoundError,
  PreviewWebContentsNotFoundError,
  PreviewWebviewNotInitializedError,
} from "./ManagerErrors.ts";
import type {
  DesktopPreviewAgentTabRequest,
  DesktopPreviewDownloadRecord,
  DesktopPreviewFindInput,
  DesktopPreviewFindResult,
  DesktopPreviewTabDefaults,
  DesktopPreviewTabPoster,
  PreviewForwardedShortcut,
} from "./previewContracts.ts";
import type { PreviewArtifactPort, PreviewPort } from "./previewPort.ts";
import { createRecording, type Recording } from "./Recording.ts";
import { createScreencast, IDLE_POSTER_DEADLINE_MS } from "./Screencast.ts";
import { createLiveFrameCapture } from "./LiveFrameCapture.ts";
import { createTabLife, createTabStore, type OpenLinkListener, type StateListener } from "./TabLife.ts";

/** Preserve observe's empty-cookie fallback while telling metadata consumers when it is incomplete. */
export async function readObservationCookies(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  urlOrUrls: string | ReadonlyArray<string>,
) {
  const list = typeof urlOrUrls === "string" ? [urlOrUrls] : [...urlOrUrls];
  const deduped = [...new Set(list.filter((u): u is string => typeof u === "string" && u.length > 0))];
  const response = await send("Network.getCookies", { urls: deduped.length > 0 ? deduped : list }).catch(() => null);
  const raw = (response as { cookies?: Array<{ name: string; value: string; httpOnly?: unknown }> } | null)?.cookies;
  return {
    cookies: (raw ?? []).map((cookie) => ({
      name: cookie.name,
      value: cookie.value,
      ...(typeof cookie.httpOnly === "boolean" ? { httpOnly: cookie.httpOnly } : {}),
    })),
    cookiesComplete: Array.isArray(raw) && raw.every((cookie) => typeof cookie?.name === "string" && typeof cookie?.value === "string"),
  };
}

/** The metadata path must not interpret missing snapshot or AX data as an empty page. */
export function hasCompleteMetadataSources(snapshot: unknown, ax: unknown, frames: unknown, metrics: unknown): boolean {
  const page = snapshot as { documents?: Array<{ nodes?: { nodeType?: unknown; nodeName?: unknown; attributes?: unknown; parentIndex?: unknown }; layout?: { nodeIndex?: unknown } }>; strings?: unknown } | null;
  const metricList = (metrics as { metrics?: Array<{ name?: unknown; value?: unknown }> } | null)?.metrics;
  const nodeMetric = Array.isArray(metricList) ? metricList.find((metric) => metric?.name === "Nodes")?.value : undefined;
  const frame = (frames as { frameTree?: { frame?: { id?: unknown } } } | null)?.frameTree?.frame;
  return Array.isArray(page?.strings) && page.strings.every((value) => typeof value === "string") && Array.isArray(page.documents) && page.documents.length > 0 && page.documents.every((doc) => Array.isArray(doc?.nodes?.nodeType) && Array.isArray(doc.nodes.nodeName) && Array.isArray(doc.nodes.attributes) && Array.isArray(doc.nodes.parentIndex) && Array.isArray(doc.layout?.nodeIndex)) && Array.isArray((ax as { nodes?: unknown } | null)?.nodes) && typeof frame?.id === "string" && typeof nodeMetric === "number" && Number.isFinite(nodeMetric);
}
import type { BackgroundThrottlingController } from "../window/backgroundThrottling.ts";

export type { PreviewNavStatus, PreviewTabState } from "./TabLife.ts";
export * from "./ManagerErrors.ts";

export type PreviewManager = ReturnType<typeof createPreviewManager>;

/** How long full accessibility mode stays on after an observe, so the next observe reuses the tree. */
/** How long a tab's AX tree stays warm between observe calls before disabling Accessibility (reduces SPA thrash). */
const ACCESSIBILITY_WARM_MS = 30_000;

export const createPreviewManager = (
  port: PreviewPort,
  options?: {
    readonly artifacts?: PreviewArtifactPort;
    readonly backgroundThrottling?: BackgroundThrottlingController;
    readonly popupPreload?: string;
    readonly onPersonDialog?: (presentation: JavaScriptDialogPresentation) => void;
    /** #5783: the person's Leave/Cancel answer to a person-owned tab's beforeunload. */
    readonly onBeforeUnload?: BeforeUnloadPrompt;
    readonly onGuestPromptReset?: (webContentsId: number) => void;
    readonly egress?: AgentEgressOptions;
    /** Browser 4.1: registered browser partitions (agent profile readback) and the download records. */
    readonly browserPartitions?: { readonly partitionOf: (session: unknown) => string | undefined; readonly has: (partition: string) => boolean };
    readonly downloads?: () => ReadonlyArray<DesktopPreviewDownloadRecord>;
    /** #7090: hidden-window bootstrap and renderer readiness gate for agent tab opens. */
    readonly agentTabHost?: {
      ensureReady(input: { readonly requestId: string; readonly deadlineAt?: number }): Promise<AgentTabRendererReadyResult>;
      hasReadyRenderer(): boolean;
    };
  },
) => {
  const egress: AgentEgressOptions = { dnsCheck: true, failClosedOnDnsError: true, ...options?.egress };
  let currentMainWindow: Electron.BrowserWindow | undefined;
  const store = createTabStore(port);
  const AGENT_RENDERING_GRACE_MS = 2_000;
  const agentRenderingActiveTabs = new Set<string>();
  const agentRenderingGraceTimers = new Map<string, unknown>();
  const agentThrottlingHolds = new Map<string, () => void>();
  const acquireAgentThrottlingHold = (reason: string): (() => void) => {
    try {
      return options?.backgroundThrottling?.acquire(reason) ?? (() => undefined);
    } catch {
      return () => undefined;
    }
  };
  const publishAgentActive = (tabId: string, active: boolean): void => {
    const current = store.get().get(tabId);
    if (!current || (current.agentActive === true) === active) return;
    const next = { ...current, agentActive: active, updatedAt: store.nowIso() };
    store.set(tabId, next);
    store.emitIfCurrent(tabId, next);
  };
  const clearAgentActivity = (tabId: string, emitFalse = false): void => {
    const timer = agentRenderingGraceTimers.get(tabId);
    if (timer !== undefined) {
      port.clearTimeout(timer);
      agentRenderingGraceTimers.delete(tabId);
    }
    const releaseHold = agentThrottlingHolds.get(tabId);
    if (releaseHold) {
      agentThrottlingHolds.delete(tabId);
      releaseHold();
    }
    agentRenderingActiveTabs.delete(tabId);
    if (emitFalse) publishAgentActive(tabId, false);
  };
  const handleAgentActivityChange = (tabId: string, active: boolean): void => {
    if (active) {
      const pendingTimer = agentRenderingGraceTimers.get(tabId);
      if (pendingTimer !== undefined) {
        port.clearTimeout(pendingTimer);
        agentRenderingGraceTimers.delete(tabId);
      }
      if (!agentThrottlingHolds.has(tabId)) {
        agentThrottlingHolds.set(tabId, acquireAgentThrottlingHold("agent-input"));
      }
      agentRenderingActiveTabs.add(tabId);
      publishAgentActive(tabId, true);
      return;
    }
    const releaseHold = agentThrottlingHolds.get(tabId);
    if (releaseHold) {
      agentThrottlingHolds.delete(tabId);
      releaseHold();
    }
    if (!agentRenderingActiveTabs.has(tabId)) return;
    const existingTimer = agentRenderingGraceTimers.get(tabId);
    if (existingTimer !== undefined) port.clearTimeout(existingTimer);
    agentRenderingGraceTimers.set(
      tabId,
      port.setTimeout(() => {
        agentRenderingGraceTimers.delete(tabId);
        if (agentThrottlingHolds.has(tabId)) return;
        agentRenderingActiveTabs.delete(tabId);
        publishAgentActive(tabId, false);
      }, AGENT_RENDERING_GRACE_MS),
    );
  };
  // One answer to "must this guest keep running while hidden": an agent owns the tab or is driving it right now, or
  // its page shows a dialog. Such a guest is never throttled, frozen or closed for idleness (the closures run after
  // automation, input and tabs exist).
  const mustStayAwake = (tabId: string): boolean =>
    automation.isAgentTab(tabId) || input.isAgentInjectingInput(tabId) || tabs.hasOpenDialog(tabId);
  const control = createControlSessions({ port, store, mustStayAwake });
  let recording: Recording | undefined;
  const input = createGuestInput({
    port,
    store,
    onRecordingInput: (tabId, wc, raw) => recording?.handleGuestInput(tabId, wc, raw),
    resolvePopup: (tabId) => tabs.getPopup(tabId),
    wakeForAgentInput: async (_tabId, wc) => {
      try { if (typeof wc.setBackgroundThrottling === "function") wc.setBackgroundThrottling(false); } catch { /* destroyed guest */ }
      // Throws when the page stays frozen: the input then fails instead of being reported as sent.
      await control.wake(wc);
    },
  });
  const screencast = createScreencast({
    port,
    store,
    control,
    artifacts: options?.artifacts,
    mainWindow: () => currentMainWindow,
    ...(options?.backgroundThrottling !== undefined
      ? { backgroundThrottling: options.backgroundThrottling }
      : {}),
    requireWebContents: (tabId) => tabs.requireWebContents(tabId),
    isClosing: (tabId) => tabs.isClosing(tabId),
    resolvePopup: (tabId) => tabs.getPopup(tabId),
    mustStayAwake,
  });
  const liveFrames = createLiveFrameCapture({
    port,
    screencast,
    control,
    requireWebContents: (tabId) => tabs.requireWebContents(tabId),
    resolvePopup: (tabId) => tabs.getPopup(tabId),
  });
  const oopifRouter = createOopifRouter();
  const MAX_RECENT_POPUP_DOWNLOAD_OWNERS = 32;
  const recentPopupWebContentsByOpener = new Map<string, Set<number>>();
  const recordPopupWebContents = (openerTabId: string, webContentsId: number): void => {
    let set = recentPopupWebContentsByOpener.get(openerTabId);
    if (!set) {
      set = new Set<number>();
      recentPopupWebContentsByOpener.set(openerTabId, set);
    }
    set.add(webContentsId);
    while (set.size > MAX_RECENT_POPUP_DOWNLOAD_OWNERS) {
      const oldest = set.values().next().value;
      if (oldest === undefined) break;
      set.delete(oldest);
    }
  };
  const tabs = createTabLife({
    port,
    store,
    control,
    input,
    screencast,
    mainWindow: () => currentMainWindow,
    popupPreload: options?.popupPreload,
    popupRegistry: createManagedPopupRegistry({
      onRegister: (record) => recordPopupWebContents(record.openerTabId, record.webContents.id),
      onUnregister: (popupTabId) => oopifRouter.clearTab(popupTabId),
    }),
    isAgentTab: (tabId) => automation.isAgentTab(tabId),
    isClaimedPersonTab: (tabId) => automation.isClaimedPersonTab(tabId), isPrivatePopup: (popupTabId) => automation.isPrivatePopup(popupTabId),
    isAgentActive: (tabId) => agentRenderingActiveTabs.has(tabId),
    mustStayAwake,
    // An agent tab the agent has left may hibernate like any idle tab; its next step wakes it (AutomationAgentTabSleep.ts).
    keepFromIdleClose: (tabId) => automation.keepAgentTabAwake(tabId) || input.isAgentInjectingInput(tabId) || tabs.hasOpenDialog(tabId),
    onIdleClose: (tabId) => automation.noteAgentTabSleeping(tabId),
    authorizedLoopbackOrigin: (tabId) => automation.authorizedLoopbackOrigin(tabId),
    isExplicitAgentLoopbackNav: (tabId, url) => automation.isExplicitAgentLoopbackNav(tabId, url),
    egress,
    ...(options?.onPersonDialog ? { onPersonDialog: options.onPersonDialog } : {}),
    ...(options?.onBeforeUnload ? { onBeforeUnload: options.onBeforeUnload } : {}),
    ...(options?.onGuestPromptReset ? { onGuestPromptReset: options.onGuestPromptReset } : {}),
  });
  const annotation = createAnnotationCapture({
    port,
    store,
    control,
    screencast,
    requireWebContents: (tabId) => tabs.requireWebContents(tabId),
    isClosing: (tabId) => tabs.isClosing(tabId),
  });
  const findResultListeners = new Set<(event: DesktopPreviewFindResult) => void>();
  const findAttachments = new Map<string, { readonly webContentsId: number; readonly dispose: () => void }>();
  const detachFindListener = (tabId: string): void => {
    const existing = findAttachments.get(tabId);
    if (!existing) return;
    findAttachments.delete(tabId);
    existing.dispose();
  };
  const attachFindListener = (tabId: string, wc: Electron.WebContents): void => {
    detachFindListener(tabId);
    const webContentsId = wc.id;
    const onFoundInPage = (_event: Electron.Event, result: Electron.Result): void => {
      if (store.get().get(tabId)?.webContentsId !== webContentsId) return;
      const payload: DesktopPreviewFindResult = {
        tabId,
        activeMatchOrdinal: result.activeMatchOrdinal,
        matches: result.matches,
      };
      for (const listener of [...findResultListeners]) {
        try {
          listener(payload);
        } catch (cause) {
          port.log(`Desktop preview event listener failed. eventKind=find-result tabId=${tabId} cause=${String(cause)}`);
        }
      }
    };
    wc.on("found-in-page", onFoundInPage);
    findAttachments.set(tabId, {
      webContentsId,
      dispose: () => {
        try {
          wc.off("found-in-page", onFoundInPage);
        } catch {
          // Ignore errors when detaching listeners from an already destroyed WebContents.
        }
      },
    });
  };
  const unsubscribeFindCleanup = store.subscribe((changedTabId, state) => {
    const attached = findAttachments.get(changedTabId);
    if (attached && state.webContentsId !== attached.webContentsId) {
      detachFindListener(changedTabId);
    }
  });
  const registerWebview = async (tabId: string, webContentsId: number): Promise<void> => {
    detachFindListener(tabId);
    await tabs.registerWebview(tabId, webContentsId);
    if (store.get().get(tabId)?.webContentsId !== webContentsId) return;
    const wc = port.fromId(webContentsId);
    if (wc && !wc.isDestroyed()) attachFindListener(tabId, wc);
  };
  const findInPage = async (input: DesktopPreviewFindInput): Promise<void> => {
    const wc = tabs.requireWebContents(input.tabId);
    // Electron FindInPageOptions: findNext=true starts a new search session; findNext=false steps.
    attempt({ operation: "findInPage", tabId: input.tabId, webContentsId: wc.id }, () => {
      wc.findInPage(input.text, { forward: input.forward, findNext: input.newSession });
    });
  };
  const stopFindInPage = async (tabId: string): Promise<void> => {
    const tab = store.get().get(tabId);
    if (!tab || tab.webContentsId == null) return;
    const wc = port.fromId(tab.webContentsId);
    if (!wc || wc.isDestroyed()) return;
    attempt({ operation: "stopFindInPage", tabId, webContentsId: wc.id }, () => {
      wc.stopFindInPage("clearSelection");
    });
  };
  // The automation port (P3-B; P3-S's host channel calls automation.portFor(threadKey)). Agent tabs open in the
  // renderer's Browser tab, which hears about them through subscribeAgentTabRequests (ipc.ts forwards them).
  const agentTabListeners = new Set<(request: DesktopPreviewAgentTabRequest) => void>();
  const lifecycleEnabled = new WeakSet<object>();
  /** Pages with more DOM nodes than this are not snapshotted for observe() (main-process memory and time). */
  const MAX_OBSERVE_NODES = 250_000;
  /** The tab's live guest and its control session (supports managed popups too), or why there is none. */
  const sessionFor = async (tabId: string) => {
    const webContentsId = store.get().get(tabId)?.webContentsId;
    const wc =
      webContentsId != null
        ? port.fromId(webContentsId)
        : tabs.getPopup(tabId)?.webContents;
    if (!wc || wc.isDestroyed()) return null;
    if (wc.isDevToolsOpened()) return "devtools_open" as const;
    try {
      return { wc, session: await control.ensureControlSession(wc) };
    } catch (error) {
      if (wc.isDestroyed()) return null;
      // Only DevTools is reported as DevTools; another debugger or a failed attach is "unavailable".
      return error instanceof PreviewAutomationDevToolsOpenError || wc.isDevToolsOpened() ? ("devtools_open" as const) : ("unavailable" as const);
    }
  };
  /** A relayed deadline as the renderer reads it (P3-S): {} without one, null once it has passed (nothing is sent). */
  const rendererDeadline = (deadlineAt: number | undefined): { expiresInMs: number; deadlineAtMs: number } | Record<string, never> | null => {
    if (deadlineAt === undefined) return {};
    const left = Math.floor(deadlineAt - deadlineClock());
    return left > 0 ? { expiresInMs: left, deadlineAtMs: Date.now() + left } : null;
  };
  const emitAgentTab = (request: DesktopPreviewAgentTabRequest): void => {
    for (const listener of [...agentTabListeners]) listener(request);
  };
  const domSession: SessionLookup = async (tabId, frameId) => {
    // A person's tab outlives the agent's hold on it: a helper still running then sends nothing more, except to let go.
    const held = automation.holder(tabId);
    const found = await sessionFor(tabId);
    if (found === null || typeof found === "string") return found;
    const flattened = found.session.debugger as unknown as FlattenedDebugger;
    const whileHeld = <T>(send: () => Promise<T>): Promise<T> => (held() ? send() : Promise.reject(new Error("The agent no longer holds this tab.")));
    return {
      isDestroyed: () => found.wc.isDestroyed(),
      isDevToolsOpened: () => found.wc.isDevToolsOpened(),
      send: (method, params) => whileHeld(() => oopifRouter.sendForFrame(tabId, flattened, method, params, frameId)),
      sendMain: (method, params) => whileHeld(() => found.session.debugger.sendCommand(method, params)),
      letGo: {
        send: (method, params) => oopifRouter.sendForFrame(tabId, flattened, method, params, frameId),
        sendMain: (method, params) => found.session.debugger.sendCommand(method, params),
      },
      onMessage: (listener) => flattened.on("message", listener),
      offMessage: (listener) => flattened.off("message", listener),
      runAsAgentInput: (opts, fn) => input.withAgentInputInjection(tabId, fn, opts),
    };
  };
  const domHelpers = createAutomationDomHelpers(domSession);
  const inPage = createInPageRunner(domSession);
  // getFullAXTree turns full accessibility mode on until Accessibility.disable; back-to-back observes keep it warm.
  const axWarm = new Map<string, ReturnType<typeof setTimeout>>();
  const automation = createAutomationPorts({
    egress,
    onAgentActivityChange: handleAgentActivityChange,
    tabs: {
      state: (tabId) => {
        const stored = store.get().get(tabId);
        if (stored) return stored;
        const popup = tabs.getPopup(tabId);
        return popup ? syntheticPopupTabState(popup, input.isHumanControlling(tabId) ? "human" : "agent") : null;
      },
      listPopups: tabs.listPopups,
      listLiveTabs: () => [...store.get().keys()],
      wakeGuest: async (tabId) => {
        const wc = tabs.requireWebContents(tabId);
        wc.setBackgroundThrottling?.(false);
        await control.wake(wc);
      },
      giveDialogsBack: tabs.giveDialogsBack, restoreForPerson: tabs.restoreForPerson,
      ...(options?.browserPartitions ? {
        guestPartition: (tabId: string) => {
          const webContentsId = store.get().get(tabId)?.webContentsId;
          const wc = webContentsId != null ? port.fromId(webContentsId) : undefined;
          return wc && !wc.isDestroyed() ? (options.browserPartitions?.partitionOf(wc.session) ?? null) : null;
        },
        hasPartition: (partition: string) => options.browserPartitions?.has(partition) === true,
      } : {}),
      ...(options?.downloads ? {
        downloadsFor: (tabId: string) => {
          const ids = new Set<number>();
          const webContentsId = store.get().get(tabId)?.webContentsId;
          if (webContentsId != null) ids.add(webContentsId);
          const ownPopup = tabs.getPopup(tabId);
          if (ownPopup) ids.add(ownPopup.webContents.id);
          for (const childPopup of tabs.listPopups(tabId)) {
            ids.add(childPopup.webContents.id);
          }
          const recentPopups = recentPopupWebContentsByOpener.get(tabId);
          if (recentPopups) {
            for (const id of recentPopups) ids.add(id);
          }
          if (ids.size === 0) return [];
          return (options.downloads?.() ?? []).filter((record) => record.webContentsId !== null && ids.has(record.webContentsId));
        },
      } : {}),
      getPopup: tabs.getPopup,
      adoptPopup: tabs.adoptPopup,
      zoomControl: (runtimeTabId) => {
        const id = store.get().get(runtimeTabId)?.webContentsId;
        const wc = id == null ? null : port.fromId(id);
        return wc && !wc.isDestroyed() ? { getZoomFactor: () => wc.getZoomFactor(), setZoomFactor: (f) => wc.setZoomFactor(f) } : null;
      },
      subscribe: (listener) => {
        const unsubStore = store.subscribe(listener);
        const unsubPopup = input.subscribePopupController((popupTabId, controller) => {
          const popup = tabs.getPopup(popupTabId);
          const state = popup ? syntheticPopupTabState(popup, controller === "human" ? "human" : "none") : null;
          if (state) listener(popupTabId, state);
        });
        return () => {
          unsubPopup();
          unsubStore();
        };
      },
      noteRemoteInput: (tabId, echo) => input.noteRemoteInput(tabId, echo),
      withAgentInputInjection: async (tabId, run, opts) => {
        const releaseHold = acquireAgentThrottlingHold("agent-input");
        try {
          return await input.withAgentInputInjection(tabId, run, opts);
        } finally {
          releaseHold();
        }
      },
      isIncidentalHumanInput: (tabId) => input.isIncidentalHumanInput(tabId),
      isExplicitHumanTakeover: (tabId) => input.isExplicitHumanTakeover(tabId),
      dispatchDirectInput: async (tabId, method, params, admit) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return false;
        return dispatchGuestDirectInput(
          found.wc,
          (cdpMethod, cdpParams) => found.session.debugger.sendCommand(cdpMethod, cdpParams),
          method,
          params,
          admit,
          (frameMethod, frameParams, frameId) =>
            oopifRouter.sendForFrame(tabId, found.session.debugger as unknown as FlattenedDebugger, frameMethod, frameParams, frameId),
        );
      },
      answerJavaScriptDialog: (tabId, answer) => tabs.answerJavaScriptDialog(tabId, answer),
      hasOpenDialog: (tabId) => tabs.hasOpenDialog(tabId),
      waitForDialogOpen: (tabId) => tabs.waitForDialogOpen(tabId),
      waitForDialogClosed: (tabId) => tabs.waitForDialogClosed(tabId),
      observedDialog: (tabId) => tabs.observedDialog(tabId),
      recentAlerts: (tabId) => tabs.recentAlerts(tabId),
      readCookies: async (tabId) => {
        const webContentsId = store.get().get(tabId)?.webContentsId;
        const wc = webContentsId != null ? port.fromId(webContentsId) : tabs.getPopup(tabId)?.webContents;
        if (!wc || wc.isDestroyed()) return [];
        const url = wc.getURL();
        if (!/^https?:\/\//i.test(url)) return [];
        try {
          const list = await wc.session.cookies.get({ url });
          return list.map((cookie) => ({
            name: cookie.name,
            value: cookie.value,
            ...(typeof cookie.httpOnly === "boolean" ? { httpOnly: cookie.httpOnly } : {}),
          }));
        } catch {
          return [];
        }
      },
      scrollByAt: async (tabId, scrollInput) => {
        const held = automation.holder(tabId);
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        try {
          const flattened = found.session.debugger as unknown as FlattenedDebugger;
          const offset = await oopifRouter.frameOffset(tabId, flattened, scrollInput.frameId);
          if (!held()) return "unavailable";
          await scrollAtPointViaCdp(
            (cdpMethod, cdpParams) => oopifRouter.sendForFrame(tabId, flattened, cdpMethod, cdpParams, scrollInput.frameId),
            {
              x: scrollInput.x - offset.x,
              y: scrollInput.y - offset.y,
              deltaX: scrollInput.deltaX,
              deltaY: scrollInput.deltaY,
            },
          );
          return "ok";
        } catch {
          return found.wc.isDestroyed() ? null : "unavailable";
        }
      },
      scrollOffsetsAt: async (tabId, point) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        try {
          const flattened = found.session.debugger as unknown as FlattenedDebugger;
          const offset = await oopifRouter.frameOffset(tabId, flattened, point.frameId);
          const offsets = await scrollOffsetsAtPointViaCdp(
            (cdpMethod, cdpParams) => oopifRouter.sendForFrame(tabId, flattened, cdpMethod, cdpParams, point.frameId),
            { x: point.x - offset.x, y: point.y - offset.y },
          );
          return offsets ?? "unavailable";
        } catch {
          return found.wc.isDestroyed() ? null : "unavailable";
        }
      },
      navigate: tabs.navigate, goBack: tabs.goBack, goForward: tabs.goForward, reload: tabs.reloadAndWait,
      captureRedactedPng: async (tabId, options) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        try {
          return await screencast.captureRedactedPng(tabId, options);
        } catch (error) {
          if (error instanceof PreviewCaptureRedactionError) {
            const devToolsOpened = !found.wc.isDestroyed() && found.wc.isDevToolsOpened();
            const causeName =
              error.cause instanceof Error
                ? error.cause.name
                : typeof error.cause === "object" &&
                    error.cause !== null &&
                    "_tag" in error.cause &&
                    typeof error.cause._tag === "string"
                  ? error.cause._tag
                  : "none";
            port.log(
              `Preview automation screenshot redaction refused. tabId=${tabId} reason=${error.reason}${error.subreason ? ` subreason=${error.subreason}` : ""} cause=${causeName}`,
            );
            if (error.reason === "no-control-session" && devToolsOpened) return "devtools_open";
            if (error.subreason === "top-frame-navigated" || error.subreason === "subframe-navigated") {
              return "transient_frame_navigation";
            }
            return "redaction_refused";
          }
          if (error instanceof PreviewAutomationDevToolsOpenError || (!found.wc.isDestroyed() && found.wc.isDevToolsOpened())) {
            return "devtools_open";
          }
          if (
            error instanceof PreviewTabNotFoundError ||
            error instanceof PreviewWebContentsNotFoundError ||
            error instanceof PreviewWebviewNotInitializedError ||
            found.wc.isDestroyed()
          ) {
            return null;
          }
          const isTimeout =
            error instanceof CapturePageTimeoutError ||
            (error instanceof PreviewOperationError && error.cause instanceof CapturePageTimeoutError);
          const errorTag =
            typeof error === "object" && error !== null && "_tag" in error && typeof error._tag === "string"
              ? error._tag
              : error instanceof Error
                ? error.name
                : "Error";
          const operation = error instanceof PreviewOperationError ? error.operation : "captureRedactedPng";
          port.log(`Preview automation screenshot failed. tabId=${tabId} error=${errorTag} operation=${operation} timeout=${isTimeout}`);
          if (isTimeout) return "capture_timeout";
          if (error instanceof PreviewMainWindowClosedError || error instanceof PreviewOperationError) {
            return "capture_surface_unavailable";
          }
          return "unavailable";
        }
      },
      // The paired person's own live frame: no control session needed, nothing masked, so never "private".
      captureLiveJpeg: async (tabId, options) => {
        try {
          return (await liveFrames.captureLiveJpeg(tabId, options)) ?? "image_too_large";
        } catch (error) {
          if (error instanceof PreviewTabNotFoundError || error instanceof PreviewWebContentsNotFoundError || error instanceof PreviewWebviewNotInitializedError) {
            return null;
          }
          const timeout = error instanceof CapturePageTimeoutError || (error instanceof PreviewOperationError && error.cause instanceof CapturePageTimeoutError);
          port.log(`Preview live frame capture failed. tabId=${tabId} error=${error instanceof Error ? error.name : "Error"} timeout=${timeout}`);
          if (timeout) return "capture_timeout";
          if (error instanceof PreviewMainWindowClosedError || error instanceof PreviewOperationError) return "capture_surface_unavailable";
          return "unavailable";
        }
      },
      ...domHelpers,
      runInPage: inPage.runInPage,
      // The lease and observe() ride the tab's shared ControlSession (one debugger per guest); DevTools is a refusal.
      cdp: async (tabId) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        const { wc, session } = found;
        const debuggerOf = session.debugger;
        // Lifecycle events for leases, once per attached session (a reattach after DevTools or a recovery is a new
        // BrowserControlSession on the same wc.debugger, so it is enabled again: review P2 on cd3434d). Content-free
        // after projection; nothing else on the session reads them, so they stay on for its life.
        if (!lifecycleEnabled.has(session)) {
          lifecycleEnabled.add(session);
          void debuggerOf.sendCommand("Page.setLifecycleEventsEnabled", { enabled: true }).catch(() => undefined);
        }
        const flattened = debuggerOf as unknown as FlattenedDebugger;
        return {
          devtoolsOpen: () => wc.isDestroyed() || wc.isDevToolsOpened(),
          send: (method, params, frameId) => oopifRouter.sendForFrame(tabId, flattened, method, params, frameId),
          onEvent: (listener) => {
            const onMessage = (_event: Electron.Event, method: string, params: unknown, sessionId?: string) => {
              // An iframe's own target reports its loads and dialogs as Page events too: they are not the tab's.
              if (!sessionId || !method.startsWith("Page.")) listener(method, params);
            };
            debuggerOf.on("message", onMessage);
            return () => debuggerOf.off("message", onMessage);
          },
          onDetach: (listener) => {
            const onDetach = () => listener();
            debuggerOf.on("detach", onDetach);
            return () => debuggerOf.off("detach", onDetach);
          },
        };
      },
      // observe(): Chromium's own snapshots, no page script (ObservationDraftBuilder.ts); cookies for masking only.
      observeSources: async (tabId) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        const { wc, session } = found;
        const send = (method: string, params: Record<string, unknown> = {}) => session.debugger.sendCommand(method, params);
        clearTimeout(axWarm.get(tabId));
        axWarm.delete(tabId);
        try {
          // A page too large to snapshot is refused before any snapshot work (review P2 on 1058fc1).
          await send("Performance.enable");
          const metrics = (await send("Performance.getMetrics").finally(() => send("Performance.disable").catch(() => undefined))) as {
            metrics?: Array<{ name: string; value: number }>;
          };
          const nodeCount = metrics.metrics?.find((metric) => metric.name === "Nodes")?.value ?? 0;
          if (nodeCount > MAX_OBSERVE_NODES) return "unavailable";
          const topUrl = wc.getURL();
          const [rawSnapshot, ax, frames, topCookies, layoutMetrics] = await Promise.all([
            send("DOMSnapshot.captureSnapshot", {
              computedStyles: [...SNAPSHOT_STYLES],
              includePaintOrder: true,
              includeDOMRects: true,
            }),
            // Password glyph runs collapse to the fixed 8-bullet mask before the tree reaches the observation (Part 4-2 2.7).
            send("Accessibility.getFullAXTree").then(redactAxTreePasswords),
            send("Page.getFrameTree"),
            readObservationCookies(send, topUrl),
            send("Page.getLayoutMetrics").catch(() => null),
          ]);
          const scale = snapshotScaleOf(layoutMetrics);
          const snapshot = snapshotInCssPixels(rawSnapshot as DomSnapshot, scale);
          const cssVp = (layoutMetrics as {
            cssLayoutViewport?: { clientWidth?: unknown; clientHeight?: unknown };
            layoutViewport?: { clientWidth?: unknown; clientHeight?: unknown };
          } | null);
          const vpObj = cssVp?.cssLayoutViewport ?? cssVp?.layoutViewport;
          const viewport =
            typeof vpObj?.clientWidth === "number" &&
            typeof vpObj?.clientHeight === "number" &&
            vpObj.clientWidth > 0 &&
            vpObj.clientHeight > 0
              ? { width: vpObj.clientWidth, height: vpObj.clientHeight }
              : undefined;
          const frameTree = (frames as { frameTree?: FrameTreeNode } | null)?.frameTree;
          const rootFrameId = frameTree?.frame?.id;
          const mainAxNodes: AxNode[] = (((ax as { nodes?: ReadonlyArray<AxNode> } | null)?.nodes) ?? []).map((node) =>
            rootFrameId ? { ...node, frameId: rootFrameId } : node,
          );
          const extraFrameUrls = collectSafeInProcessFrameUrls(snapshot, frameTree).filter((u) => u !== topUrl);
          const [childAxNodes, extraCookies] = await Promise.all([
            collectChildFrameAxNodes(send, snapshot, frameTree),
            extraFrameUrls.length > 0 ? readObservationCookies(send, extraFrameUrls) : Promise.resolve(null),
          ]);
          const mergedCookies = extraCookies ? [...topCookies.cookies, ...extraCookies.cookies] : topCookies.cookies;
          const cookiesComplete = topCookies.cookiesComplete && (extraCookies ? extraCookies.cookiesComplete : true);
          oopifRouter.setInProcessFrames(tabId, collectSafeInProcessFrameIds(snapshot, frameTree));
          const hasOopifs = frameTree !== undefined && hasOutOfProcessFrames(snapshot, frameTree);
          if (!hasOopifs) oopifRouter.setTabRoutes(tabId, []);
          const flattened = session.debugger as unknown as FlattenedDebugger;
          return {
            snapshot,
            ax: [...mainAxNodes, ...childAxNodes],
            frameTree,
            title: wc.getTitle(),
            cookies: mergedCookies,
            cookiesComplete,
            metadataSourcesComplete: hasCompleteMetadataSources(snapshot, ax, frames, metrics),
            ...(viewport !== undefined ? { viewport } : {}),
            ...(hasOopifs && frameTree ? { stitchOopifs: oopifRouter.createOopifStitcher(tabId, flattened, frameTree, { scroll: rootScrollOf(snapshot), scale }) } : {}),
          } as Awaited<ReturnType<Parameters<typeof createAutomationPorts>[0]["tabs"]["observeSources"]>>;
        } catch {
          return wc.isDestroyed() ? null : "unavailable";
        } finally {
          // getFullAXTree leaves full accessibility mode on for the page until disabled (review P2 on 1058fc1); the
          // disable waits out a short warm window so an observe burst does not rebuild the tree on every call.
          const timer = setTimeout(() => {
            axWarm.delete(tabId);
            if (!wc.isDestroyed()) void send("Accessibility.disable").catch(() => undefined);
          }, ACCESSIBILITY_WARM_MS);
          timer.unref?.();
          axWarm.set(tabId, timer);
        }
      },
    },
    renderer: {
      ...(options?.agentTabHost
        ? (() => {
            const host = options.agentTabHost;
            return { ensureReady: (input: { readonly requestId: string; readonly deadlineAt?: number }) => host.ensureReady(input) };
          })()
        : {}),
      // false: the deadline had passed, nothing went to the renderer (the port answers refused expired).
      // "unavailable": no live renderer can receive the open request (the port answers refused unavailable).
      open: ({ deadlineAt, ...request }) => {
        const deadline = rendererDeadline(deadlineAt);
        if (deadline === null) return false;
        if (options?.agentTabHost && !options.agentTabHost.hasReadyRenderer()) return "unavailable";
        if (agentTabListeners.size === 0) return "unavailable";
        emitAgentTab({ action: "open", ...request, ...deadline });
        return true;
      },
      close: ({ deadlineAt, ...request }) => {
        const deadline = rendererDeadline(deadlineAt);
        if (deadline === null) return false;
        emitAgentTab({ action: "close", ...request, ...deadline });
        return true;
      },
      wake: ({ deadlineAt, ...request }) => {
        const deadline = rendererDeadline(deadlineAt);
        if (deadline === null) return false;
        emitAgentTab({ action: "wake", ...request, ...deadline });
        return true;
      },
    },
  });
  recording = createRecording({
    port,
    store,
    control,
    screencast,
    artifacts: options?.artifacts,
    requireWebContents: (tabId) => tabs.requireWebContents(tabId),
    isClosing: (tabId) => tabs.isClosing(tabId),
    withTabLifecycleLock: tabs.withTabLifecycleLock,
    getFilledSecrets: (tabId) => automation.posterSecretGuard(tabId).filledSecrets,
    subscribeFilledSecrets: (listener) => automation.onFilledSecretsChanged(listener),
  });
  const recordings = recording;

  const setMainWindow = (window: Electron.BrowserWindow): void => {
    // Cleanup can outlive the replacement window.
    if (window.isDestroyed()) return;
    currentMainWindow = window;
    screencast.windowOpened(window);
    window.once("closed", () => {
      if (currentMainWindow !== window) return;
      currentMainWindow = undefined;
      screencast.windowClosed(recordings.stopAllRecordings, window);
    });
  };

  const closeTab = async (tabId: string): Promise<void> => {
    clearAgentActivity(tabId);
    oopifRouter.clearTab(tabId);
    recentPopupWebContentsByOpener.delete(tabId);
    annotation.tabClosed(tabId);
    detachFindListener(tabId);
    await tabs.closeTab(tabId);
    automation.tabClosed(tabId); // a hibernated agent tab has no guest to close
    await recordings.tabClosed(tabId);
  };

  const destroy = async (): Promise<void> => {
    for (const tabId of new Set([...agentRenderingActiveTabs, ...agentRenderingGraceTimers.keys(), ...agentThrottlingHolds.keys()])) {
      clearAgentActivity(tabId);
    }
    tabs.disposeReservations();
    annotation.destroy();
    unsubscribeFindCleanup();
    for (const tabId of [...findAttachments.keys()]) detachFindListener(tabId);
    findResultListeners.clear();
    recentPopupWebContentsByOpener.clear();
    automation.destroy();
    agentTabListeners.clear();
    await recordings.stopAllRecordings().catch(() => undefined);
    for (const tabId of [...store.get().keys()]) await closeTab(tabId);
    oopifRouter.clearAll();
    store.clearListeners();
    tabs.clearOpenLinkListeners();
    recordings.clearListeners();
  };

  /** True while an agent, and no person, controls the guest. Contents that are neither a tab nor a popup count as agent-controlled. */
  const isAgentControlledWebContents = (webContentsId: number): boolean => {
    const tabId = store.tabIdForWebContents(webContentsId);
    const popup = tabId === null ? tabs.listPopups().find((entry) => entry.webContents.id === webContentsId) : undefined;
    if (popup && automation.isPrivatePopup(popup.tabId)) return false;
    const owners = tabId !== null ? [tabId] : popup ? [popup.tabId, popup.openerTabId] : null;
    if (owners === null) return true;
    const controllerOf = (id: string) => store.get().get(id)?.controller;
    if (owners.some((id) => input.isHumanControlling(id) || input.isExplicitHumanTakeover(id) || controllerOf(id) === "human")) return false;
    return owners.some((id) => automation.isAgentTab(id) || controllerOf(id) === "agent");
  };
  /** Whether an agent controls a tab or popup that shows this origin; with no origin, any tab or popup. */
  const isAgentControlledOrigin = (origin: string | null): boolean => {
    const guests = [...store.get().values()].flatMap((tab) => (tab.webContentsId === null ? [] : [port.fromId(tab.webContentsId)]));
    return [...guests, ...tabs.listPopups().map((popup) => popup.webContents)].some(
      (wc) => wc && !wc.isDestroyed() && isAgentControlledWebContents(wc.id) && (origin === null || URL.parse(wc.getURL())?.origin === origin),
    );
  };
  return {
    setMainWindow,
    /** The page that may drive the manager (ipc.ts refuses every other sender). */
    mainWindowContents: (): Electron.WebContents | undefined =>
      currentMainWindow === undefined || currentMainWindow.isDestroyed()
        ? undefined
        : currentMainWindow.webContents,
    setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>): void =>
      input.setForwardedShortcuts(shortcuts),
    createTab: (tabId: string, defaults?: DesktopPreviewTabDefaults) => tabs.createTab(tabId, defaults),
    closeTab,
    reserveIdleTabClose: tabs.reserveIdleTabClose,
    beginIdleTabCleanup: tabs.beginIdleTabCleanup,
    requestIdleTabCloseCancel: tabs.requestIdleTabCloseCancel,
    finishIdleTabClose: async (tabId: string, id: string, version: number) => {
      const finished = await tabs.finishIdleTabClose(tabId, id, version);
      if (finished) {
        oopifRouter.clearTab(tabId);
        detachFindListener(tabId);
        await recordings.tabClosed(tabId);
      }
      return finished;
    },
    cancelIdleTabClose: tabs.cancelIdleTabClose,
    /**
     * The hibernation poster of a tab inside its begun idle close (P4-E): a small redacted JPEG data URL, or null.
     * Fail closed: null without an active matching reservation, for a non-http(s) page, a sign-in/payment host, open
     * DevTools or no control session, for any page where the shared secret ruleset hid something or a frame could not
     * be checked (CaptureRedaction.sensitive), and when the reservation ended or the page navigated meanwhile.
     */
    captureIdleTabPoster: async (tabId: string, id: string, version: number): Promise<DesktopPreviewTabPoster | null> => {
      const guest = tabs.activeIdleCloseGuest(tabId, id, version);
      const wc = guest === null ? undefined : port.fromId(guest);
      if (!wc || wc.isDestroyed()) return null;
      const url = wc.getURL();
      if (!/^https?:\/\//i.test(url) || isSensitiveSubframeUrl(url)) {
        port.log(`Preview idle poster skipped. tabId=${tabId} reason=page`);
        return null;
      }
      if (wc.isDevToolsOpened()) return null;
      const guard = automation.posterSecretGuard(tabId);
      if (guard.fenced) {
        port.log(`Preview idle poster skipped. tabId=${tabId} reason=secret-fence`);
        return null;
      }
      let deadline: unknown;
      try {
        await control.ensureControlSession(wc);
        // Bounded: the renderer's idle close waits on this inside its reservation. A capture still running past the
        // deadline ends when finish destroys the guest; its frame capture session is released in its own finally.
        const poster = await Promise.race([
          screencast.captureIdlePoster(tabId, guard.filledSecrets),
          new Promise<"deadline">((resolve) => { deadline = port.setTimeout(() => resolve("deadline"), IDLE_POSTER_DEADLINE_MS); }),
        ]);
        if (poster === "deadline") {
          port.log(`Preview idle poster skipped. tabId=${tabId} reason=deadline`);
          return null;
        }
        if (!poster) {
          port.log(`Preview idle poster skipped. tabId=${tabId} reason=sensitive-or-unencodable`);
          return null;
        }
        if (tabs.activeIdleCloseGuest(tabId, id, version) !== guest || wc.isDestroyed() || wc.getURL() !== url) return null;
        return {
          dataUrl: `data:image/jpeg;base64,${Buffer.from(poster.jpeg).toString("base64")}`,
          width: poster.width,
          height: poster.height,
        };
      } catch (error) {
        const errorTag = error instanceof Error ? error.name : "Error";
        port.log(`Preview idle poster failed. tabId=${tabId} error=${errorTag}`);
        return null;
      } finally {
        if (deadline !== undefined) port.clearTimeout(deadline);
      }
    },
    registerWebview,
    prepareWebview: tabs.prepareWebview,
    navigate: tabs.navigate,
    goBack: tabs.goBack,
    goForward: tabs.goForward,
    refresh: tabs.refresh,
    stopLoading: tabs.stopLoading,
    zoomIn: tabs.zoomIn,
    zoomOut: tabs.zoomOut,
    resetZoom: tabs.resetZoom,
    setZoomFactor: tabs.setZoomFactor,
    hardReload: tabs.hardReload,
    setAudioMuted: tabs.setAudioMuted,
    setColorScheme: tabs.setColorScheme,
    setExplicitHumanTakeover: async (tabId: string, active: boolean): Promise<void> => {
      input.setExplicitHumanTakeover(tabId, active);
    },
    isAgentOrBackgroundWebContents: (webContentsId: number): boolean => {
      const tabId = store.tabIdForWebContents(webContentsId);
      if (tabId !== null) {
        if (input.isExplicitHumanTakeover(tabId)) return false;
        const controller = store.get().get(tabId)?.controller;
        if (controller === "human") return false;
        if (automation.isAgentTab(tabId) || controller === "agent") return true;
      }
      const popup = tabs.listPopups().find((entry) => entry.webContents.id === webContentsId);
      if (popup) {
        if (automation.isPrivatePopup(popup.tabId)) return false;
        if (popup.hidden) return true;
        const opener = popup.openerTabId;
        if (input.isHumanControlling(popup.tabId) || input.isExplicitHumanTakeover(opener) || store.get().get(opener)?.controller === "human") return false;
        if (automation.isAgentTab(popup.tabId) || automation.isAgentTab(opener) || store.get().get(opener)?.controller === "agent") return true;
      }
      return false;
    },
    isAgentControlledWebContents,
    isAgentControlledOrigin,
    agentDownloadThreadId: (webContentsId: number): string | null => {
      const tabId = store.tabIdForWebContents(webContentsId);
      if (tabId !== null) {
        const key = automation.agentThreadKey(tabId);
        return key !== null ? (parseThreadKey(key)?.threadId ?? null) : null;
      }
      const popup = tabs.listPopups().find((entry) => entry.webContents.id === webContentsId);
      if (popup && !automation.isPrivatePopup(popup.tabId)) {
        const key = automation.agentThreadKey(popup.tabId) ?? automation.agentThreadKey(popup.openerTabId);
        return key !== null ? (parseThreadKey(key)?.threadId ?? null) : null;
      }
      return null;
    },
    listPopups: tabs.listPopups,
    getPopup: tabs.getPopup,
    adoptPopup: tabs.adoptPopup,
    openDevTools: tabs.openDevTools,
    findInPage,
    stopFindInPage,
    subscribeFindResults: (listener: (event: DesktopPreviewFindResult) => void): (() => void) => {
      findResultListeners.add(listener);
      return () => {
        findResultListeners.delete(listener);
      };
    },
    subscribeStateChanges: (listener: StateListener): (() => void) => store.subscribe(listener),
    subscribeOpenLinks: (listener: OpenLinkListener): (() => void) => tabs.subscribeOpenLinks(listener),
    /** Agent tab open/close requests for the renderer (ipc.ts forwards them on PREVIEW_AGENT_TAB_CHANNEL). */
    subscribeAgentTabRequests: (listener: (request: DesktopPreviewAgentTabRequest) => void): (() => void) => {
      agentTabListeners.add(listener);
      return () => {
        agentTabListeners.delete(listener);
      };
    },
    /** The automation port factory: portFor(threadKey) for P3-S's authenticated host channel. */
    automation,
    captureScreenshot: screencast.captureScreenshot,
    revealArtifact: screencast.revealArtifact,
    copyArtifactToClipboard: screencast.copyArtifactToClipboard,
    startRecording: recordings.startRecording,
    stopRecording: recordings.stopRecording,
    saveRecording: recordings.saveRecording,
    subscribeRecordingInputs: recordings.subscribeRecordingInputs,
    subscribeRecordingPrivate: recordings.subscribeRecordingPrivate,
    startPick: annotation.startPick,
    cancelPick: annotation.cancelPick,
    setAnnotationTheme: annotation.setAnnotationTheme,
    setAnnotationSendEnabled: annotation.setAnnotationSendEnabled,
    captureElementAnnotation: annotation.captureElementAnnotation,
    isPicking: annotation.isPicking,
    subscribeAnnotationCaptured: annotation.subscribeCaptured,
    subscribePickState: annotation.subscribePickState,
    /** Test access to the live debugger session of a guest. */
    controlSession: (webContentsId: number) => control.get(webContentsId),
    /** Test access to the frame-capture sessions. */
    screencast,
    /** Test access to the recordings. */
    recording: recordings,
    destroy,
  };
};
