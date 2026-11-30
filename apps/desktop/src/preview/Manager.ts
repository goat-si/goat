// The desktop browser manager: composes TabLife, Input, ControlSession, Screencast and Recording (lane P3-B plan D2,
// 2a and 2b). Lifted from GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain TypeScript:
// setMainWindow :1458-1489 (the frame-capture half in Screencast.ts, stopAllRecordings on close :1478-1486 in
// Recording.ts; no picture-in-picture), destroy :3292-3307, the returned operations :3309-3360 (the slice-1, 2a and
// 2b subset of the v1 PreviewManager service :3362-3473, incl. startRecording / stopRecording / saveRecording /
// subscribeRecordingInputs). GOAT 2: subscribeRecordingPrivate, and a closed tab's recording ends with the tab.
import { createControlSessions } from "./ControlSession.ts";
import { createGuestInput } from "./Input.ts";
import { createAutomationPorts } from "./automation/AutomationPorts.ts";
import { SNAPSHOT_STYLES } from "./automation/ObservationDraftBuilder.ts";
import type { CaptureCoverage } from "./CaptureRedaction.ts";
import { PreviewAutomationDevToolsOpenError, PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import type { DesktopPreviewAgentTabRequest, DesktopPreviewTabDefaults, PreviewForwardedShortcut } from "./previewContracts.ts";
import type { PreviewArtifactPort, PreviewPort } from "./previewPort.ts";
import { createRecording, type Recording } from "./Recording.ts";
import { createScreencast } from "./Screencast.ts";
import { createTabLife, createTabStore, type OpenLinkListener, type StateListener } from "./TabLife.ts";

export type { PreviewNavStatus, PreviewTabState } from "./TabLife.ts";
export * from "./ManagerErrors.ts";

export type PreviewManager = ReturnType<typeof createPreviewManager>;

export const createPreviewManager = (
  port: PreviewPort,
  options?: { readonly artifacts?: PreviewArtifactPort },
) => {
  let currentMainWindow: Electron.BrowserWindow | undefined;
  const store = createTabStore(port);
  const control = createControlSessions({ port, store });
  let recording: Recording | undefined;
  const input = createGuestInput({
    port,
    store,
    onRecordingInput: (tabId, wc, raw) => recording?.handleGuestInput(tabId, wc, raw),
  });
  const screencast = createScreencast({
    port,
    store,
    control,
    artifacts: options?.artifacts,
    mainWindow: () => currentMainWindow,
    requireWebContents: (tabId) => tabs.requireWebContents(tabId),
    isClosing: (tabId) => tabs.isClosing(tabId),
  });
  const tabs = createTabLife({ port, store, control, input, screencast, mainWindow: () => currentMainWindow });
  // The automation port (P3-B; P3-S's host channel calls automation.portFor(threadKey)). Agent tabs open in the
  // renderer's Browser tab, which hears about them through subscribeAgentTabRequests (ipc.ts forwards them).
  const agentTabListeners = new Set<(request: DesktopPreviewAgentTabRequest) => void>();
  const lifecycleEnabled = new WeakSet<object>();
  /** Pages with more DOM nodes than this are not snapshotted for observe() (main-process memory and time). */
  const MAX_OBSERVE_NODES = 250_000;
  /** The tab's live guest and its control session, or why there is none. */
  const sessionFor = async (tabId: string) => {
    const webContentsId = store.get().get(tabId)?.webContentsId;
    if (webContentsId == null) return null;
    const wc = port.fromId(webContentsId);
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
  const emitAgentTab = (request: DesktopPreviewAgentTabRequest): void => {
    for (const listener of [...agentTabListeners]) listener(request);
  };
  const automation = createAutomationPorts({
    tabs: {
      state: (tabId) => store.get().get(tabId) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: (tabId, url) => tabs.navigate(tabId, url),
      goBack: async (tabId) => void (await tabs.goBack(tabId)),
      goForward: async (tabId) => void (await tabs.goForward(tabId)),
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
        return {
          devtoolsOpen: () => wc.isDestroyed() || wc.isDevToolsOpened(),
          send: (method, params) => debuggerOf.sendCommand(method, params),
          onEvent: (listener) => {
            const onMessage = (_event: Electron.Event, method: string, params: unknown) => listener(method, params);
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
      // Agent capture: the person's redacted screenshot path with the thread's dynamic secrets as an extra text mask.
      capture: async (tabId, learn) => {
        if (store.get().get(tabId)?.webContentsId == null) return null;
        // The tab's cookies, so the thread's masking memory knows them before any mask decision.
        const found = await sessionFor(tabId);
        let cookies: ReadonlyArray<{ name: string; value: string }> = [];
        if (found !== null && typeof found !== "string") {
          const read = (await found.session.debugger.sendCommand("Network.getCookies", { urls: [found.wc.getURL()] }).catch(() => ({ cookies: [] }))) as {
            cookies?: Array<{ name: string; value: string }>;
          };
          cookies = (read.cookies ?? []).map(({ name, value }) => ({ name, value }));
        }
        let coverage: CaptureCoverage | undefined;
        try {
          const artifact = await screencast.captureScreenshot(tabId, {
            prepareMask: (sensitiveValues) => learn(sensitiveValues, cookies),
            onCoverage: (value) => (coverage = value),
          });
          // Screencast reports coverage after both verifications and before it writes: always set here.
          if (!coverage) throw new Error("capture invariant: no coverage before the artifact was written");
          return { artifact: { path: artifact.path, mimeType: artifact.mimeType, sizeBytes: artifact.sizeBytes }, coverage };
        } catch (error) {
          return error instanceof PreviewCaptureRedactionError ? "redaction_refused" : store.get().get(tabId) ? "unavailable" : null;
        }
      },
      // observe(): Chromium's own snapshots, no page script (ObservationDraftBuilder.ts); cookies for masking only.
      observeSources: async (tabId) => {
        const found = await sessionFor(tabId);
        if (found === null || typeof found === "string") return found;
        const { wc, session } = found;
        const send = (method: string, params: Record<string, unknown> = {}) => session.debugger.sendCommand(method, params);
        try {
          // A page too large to snapshot is refused before any snapshot work (review P2 on 1058fc1).
          await send("Performance.enable");
          const metrics = (await send("Performance.getMetrics").finally(() => send("Performance.disable").catch(() => undefined))) as {
            metrics?: Array<{ name: string; value: number }>;
          };
          const nodeCount = metrics.metrics?.find((metric) => metric.name === "Nodes")?.value ?? 0;
          if (nodeCount > MAX_OBSERVE_NODES) return "unavailable";
          const [snapshot, ax, frames, cookies] = await Promise.all([
            send("DOMSnapshot.captureSnapshot", { computedStyles: [...SNAPSHOT_STYLES] }),
            send("Accessibility.getFullAXTree"),
            send("Page.getFrameTree"),
            send("Network.getCookies", { urls: [wc.getURL()] }).catch(() => ({ cookies: [] })),
          ]);
          return {
            snapshot,
            ax: (ax as { nodes?: unknown[] }).nodes ?? [],
            frameTree: (frames as { frameTree: unknown }).frameTree,
            title: wc.getTitle(),
            cookies: ((cookies as { cookies?: Array<{ name: string; value: string }> }).cookies ?? []).map(({ name, value }) => ({ name, value })),
          } as Awaited<ReturnType<Parameters<typeof createAutomationPorts>[0]["tabs"]["observeSources"]>>;
        } catch {
          return wc.isDestroyed() ? null : "unavailable";
        } finally {
          // getFullAXTree leaves full accessibility mode on for the page until disabled (review P2 on 1058fc1).
          void send("Accessibility.disable").catch(() => undefined);
        }
      },
    },
    renderer: {
      open: (request) => emitAgentTab({ action: "open", ...request }),
      close: (request) => emitAgentTab({ action: "close", ...request }),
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
      screencast.windowClosed(recordings.stopAllRecordings);
    });
  };

  const closeTab = async (tabId: string): Promise<void> => {
    await tabs.closeTab(tabId);
    await recordings.tabClosed(tabId);
  };

  const destroy = async (): Promise<void> => {
    automation.destroy();
    agentTabListeners.clear();
    await recordings.stopAllRecordings().catch(() => undefined);
    for (const tabId of [...store.get().keys()]) await closeTab(tabId);
    store.clearListeners();
    tabs.clearOpenLinkListeners();
    recordings.clearListeners();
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
    registerWebview: tabs.registerWebview,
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
    openDevTools: tabs.openDevTools,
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
    /** Test access to the live debugger session of a guest. */
    controlSession: (webContentsId: number) => control.get(webContentsId),
    /** Test access to the frame-capture sessions. */
    screencast,
    /** Test access to the recordings. */
    recording: recordings,
    destroy,
  };
};
