// The desktop browser manager: composes TabLife, Input, ControlSession, Screencast and Recording (lane P3-B plan D2,
// 2a and 2b). Lifted from GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain TypeScript:
// setMainWindow :1458-1489 (the frame-capture half in Screencast.ts, stopAllRecordings on close :1478-1486 in
// Recording.ts; no picture-in-picture), destroy :3292-3307, the returned operations :3309-3360 (the slice-1, 2a and
// 2b subset of the v1 PreviewManager service :3362-3473, incl. startRecording / stopRecording / saveRecording /
// subscribeRecordingInputs). GOAT 2: subscribeRecordingPrivate, and a closed tab's recording ends with the tab.
import { createControlSessions } from "./ControlSession.ts";
import { createGuestInput } from "./Input.ts";
import { createAutomationPorts } from "./automation/AutomationPorts.ts";
import { PreviewAutomationDevToolsOpenError } from "./ManagerErrors.ts";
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
  const lifecycleEnabled = new WeakSet<Electron.Debugger>();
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
      // The lease rides the tab's shared ControlSession (one debugger per guest); DevTools holding it is a refusal.
      cdp: async (tabId) => {
        const webContentsId = store.get().get(tabId)?.webContentsId;
        if (webContentsId == null) return null;
        const wc = port.fromId(webContentsId);
        if (!wc || wc.isDestroyed()) return null;
        if (wc.isDevToolsOpened()) return "devtools_open";
        let session: Awaited<ReturnType<typeof control.ensureControlSession>>;
        try {
          session = await control.ensureControlSession(wc);
        } catch (error) {
          if (wc.isDestroyed()) return null;
          // Only DevTools is reported as DevTools; another debugger or a failed attach is "unavailable".
          return error instanceof PreviewAutomationDevToolsOpenError || wc.isDevToolsOpened() ? "devtools_open" : "unavailable";
        }
        const debuggerOf = session.debugger;
        // Lifecycle events for leases, once per debugger session (content-free after projection; nothing else on the
        // session reads them, so they stay on for its life). Failures leave them off.
        if (!lifecycleEnabled.has(debuggerOf)) {
          lifecycleEnabled.add(debuggerOf);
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
