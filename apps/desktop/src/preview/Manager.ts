// The desktop browser manager: composes TabLife, Input, ControlSession, Screencast and Recording (lane P3-B plan D2,
// 2a and 2b). Lifted from GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain TypeScript:
// setMainWindow :1458-1489 (the frame-capture half in Screencast.ts, stopAllRecordings on close :1478-1486 in
// Recording.ts; no picture-in-picture), destroy :3292-3307, the returned operations :3309-3360 (the slice-1, 2a and
// 2b subset of the v1 PreviewManager service :3362-3473, incl. startRecording / stopRecording / saveRecording /
// subscribeRecordingInputs). GOAT 2: subscribeRecordingPrivate, and a closed tab's recording ends with the tab.
import { createControlSessions } from "./ControlSession.ts";
import { createGuestInput } from "./Input.ts";
import type { DesktopPreviewTabDefaults, PreviewForwardedShortcut } from "./previewContracts.ts";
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
