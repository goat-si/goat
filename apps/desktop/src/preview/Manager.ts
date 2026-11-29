// The desktop browser manager: composes TabLife, Input and ControlSession (lane P3-B plan D2; Screencast and
// Recording join in slice 2). Lifted from GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to
// plain TypeScript: setMainWindow :1458-1489 (without the frame-capture throttling and the picture-in-picture /
// recording cleanup on close, both slice 2), destroy :3292-3307, the returned operations :3309-3360 (the slice-1
// subset of the v1 PreviewManager service :3362-3473).
import { createControlSessions } from "./ControlSession.ts";
import { createGuestInput } from "./Input.ts";
import type { DesktopPreviewTabDefaults, PreviewForwardedShortcut } from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";
import { createTabLife, createTabStore, type OpenLinkListener, type StateListener } from "./TabLife.ts";

export type { PreviewNavStatus, PreviewTabState } from "./TabLife.ts";
export * from "./ManagerErrors.ts";

export type PreviewManager = ReturnType<typeof createPreviewManager>;

export const createPreviewManager = (port: PreviewPort) => {
  let currentMainWindow: Electron.BrowserWindow | undefined;
  const store = createTabStore(port);
  const control = createControlSessions({ port, store });
  const input = createGuestInput({ port, store });
  const tabs = createTabLife({ port, store, control, input, mainWindow: () => currentMainWindow });

  const setMainWindow = (window: Electron.BrowserWindow): void => {
    // Cleanup can outlive the replacement window.
    if (window.isDestroyed()) return;
    currentMainWindow = window;
    window.once("closed", () => {
      if (currentMainWindow !== window) return;
      currentMainWindow = undefined;
    });
  };

  const destroy = async (): Promise<void> => {
    for (const tabId of [...store.get().keys()]) await tabs.closeTab(tabId);
    store.clearListeners();
    tabs.clearOpenLinkListeners();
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
    closeTab: tabs.closeTab,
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
    /** Test access to the live debugger session of a guest. */
    controlSession: (webContentsId: number) => control.get(webContentsId),
    destroy,
  };
};
