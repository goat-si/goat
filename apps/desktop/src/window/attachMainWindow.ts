import { autoStagedWindows } from "./autoStagedWindows.ts";
import { screen, type BrowserWindow } from "electron";
import * as DesktopAppSettings from "../settings/DesktopAppSettings.ts";
import {
  MIN_MAIN_WINDOW_HEIGHT,
  MIN_MAIN_WINDOW_WIDTH,
  normalBoundsOnWindowDisplay,
} from "./mainWindowPlacement.ts";
import { MAIN_WINDOW_BOUNDS_PERSIST_DEBOUNCE_MS } from "./rendererLoadPolicy.ts";
import { DOC_VIEWER_PARTITION } from "../security/docViewerScheme.ts";
import { isAllowedGuestAttachUrl } from "../preview/guestUrlPolicy.ts";

type Subsystems = typeof import("../mainSubsystems.ts");

export function displayBounds(log: (line: string) => void): Electron.Rectangle[] {
  try {
    const displays = screen.getAllDisplays();
    if (process.platform !== "win32") return displays.map((display) => display.bounds);
    const primary = screen.getPrimaryDisplay();
    return [primary, ...displays.filter((display) => display.id !== primary.id)].map(
      ({ workArea, bounds }) => workArea.width > 0 && workArea.height > 0 ? workArea : bounds,
    );
  } catch (error) {
    log(`failed to read connected displays; using defaults: ${String(error)}`);
    return [];
  }
}

export function createHiddenWindowTracker() {
  const hidden = new WeakMap<BrowserWindow, boolean>(), away = new WeakSet<BrowserWindow>();
  let nextHidden = false;
  return {
    createHidden: (create: () => BrowserWindow): BrowserWindow => {
      nextHidden = true;
      try {
        return create();
      } finally {
        nextHidden = false;
      }
    },
    takeNextHidden: (): boolean => {
      const value = nextHidden;
      nextHidden = false;
      return value;
    },
    track: (win: BrowserWindow, savedMaximized: boolean): void => {
      hidden.set(win, savedMaximized);
      win.once("show", () => hidden.delete(win));
    },
    isHidden: (win: BrowserWindow): boolean => hidden.has(win),
    /** A closed window that waits for its apps. A link brings it back, and its bounds are still saved. */
    noteAway: (win: BrowserWindow): void => { away.add(win); },
    isToReveal: (win: BrowserWindow): boolean => hidden.has(win) || away.has(win),
    clear: (win: BrowserWindow): void => {
      hidden.delete(win);
    },
    applyMaximizeBeforeReveal: (win: BrowserWindow): void => {
      const max = hidden.get(win);
      hidden.delete(win);
      if (max && !win.isDestroyed() && !win.isMaximized()) win.maximize();
    },
  };
}

export function attachMainWindowLifecycle(
  win: BrowserWindow,
  deps: {
    readonly stayHidden: boolean;
    readonly liveWindowCount: () => number;
    readonly log: (line: string) => void;
    readonly onClosed: () => void;
    readonly closeWhenStored: Subsystems["closeWhenStored"];
    readonly hasWaited: () => boolean;
    /** The person closed the window. It is gone for them, and ends a moment later. */
    readonly onAway: () => void;
    readonly onShown: () => void;
  },
): void {
  const winId = win.id;
  const contentsId = win.webContents.id;
  const logWin = (event: string) =>
    deps.log(`main window ${event}: id=${winId} contentsId=${contentsId} hidden=${deps.stayHidden} liveWindows=${deps.liveWindowCount()}`);
  logWin("created");
  win.webContents.once("destroyed", () => logWin("webContents destroyed"));
  deps.closeWhenStored(win, deps);
  win.on("show", deps.onShown);
  win.once("closed", () => {
    deps.onAway();
    deps.onClosed();
    logWin("closed");
  });
}

export function reveal(win: BrowserWindow, reconcile: (win: BrowserWindow) => void): void {
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
  reconcile(win);
}

export function createInitialWindowReveal(
  win: BrowserWindow,
  maximized: boolean | undefined,
  takeBackgroundLaunch: () => boolean,
  reconcile: (win: BrowserWindow) => void,
  stayHidden = false,
): () => void {
  let shown = false;
  return () => {
    if (shown || win.isDestroyed()) return;
    shown = true;
    // Hidden background automation window (#7090): stay invisible and never steal focus on any OS.
    if (stayHidden) {
      reconcile(win);
      return;
    }
    // A swap helper can relaunch the first window after an automatic update without stealing focus.
    if (takeBackgroundLaunch()) {
      win.showInactive();
      if (maximized) win.maximize();
      reconcile(win);
      return;
    }
    if (maximized) win.maximize();
    reveal(win, reconcile);
  };
}

export function attachPreviewWebviews(
  win: BrowserWindow,
  deps: {
    readonly guestPreload: string;
    readonly log: (line: string) => void;
    readonly browserSessions: {
      isPartition(partition: string): boolean;
      getSessionByPartition(partition: string): unknown;
    };
    readonly installGuestContextMenu: Subsystems["installGuestContextMenu"];
    readonly previewManager: {
      setMainWindow(win: BrowserWindow): void;
      prepareWebview(contents: Electron.WebContents): void | Promise<void>;
    };
    /** The isolated document viewer (security/docViewerIsolation.ts); undefined until the subsystems are installed. */
    readonly docViewer?: () =>
      | {
          admit(ownerId: number, webPreferences: Record<string, unknown>, params: Record<string, unknown>): boolean;
          claim(ownerId: number, guest: Electron.WebContents): boolean;
        }
      | undefined;
    readonly trackGuestFullscreen?: (guest: Electron.WebContents) => void;
  },
): void {
  const { log, browserSessions, guestPreload, installGuestContextMenu, previewManager } = deps;
  // Browser guests must use a registered partition and the app's preload regardless of element attributes.
  previewManager.setMainWindow(win);
  win.webContents.on("will-attach-webview", (event, webPreferences, params) => {
    // The document viewer's guest never gets the browser's preload or preferences: its own gate locks them.
    if (params.partition === DOC_VIEWER_PARTITION) {
      const docViewer = deps.docViewer?.();
      if (
        docViewer === undefined ||
        !docViewer.admit(
          win.webContents.id,
          webPreferences as unknown as Record<string, unknown>,
          params as unknown as Record<string, unknown>,
        )
      ) {
        event.preventDefault();
      }
      return;
    }
    if (
      typeof params.partition !== "string" ||
      !browserSessions.isPartition(params.partition) ||
      browserSessions.getSessionByPartition(params.partition) === undefined
    ) {
      log(`refused <webview> with partition ${String(params.partition)}`);
      event.preventDefault();
      return;
    }
    if (!isAllowedGuestAttachUrl(params.src, { allowLocalPreview: true })) {
      log(`refused <webview> with disallowed src scheme`);
      event.preventDefault();
      return;
    }
    webPreferences.preload = guestPreload;
    webPreferences.backgroundThrottling = true;
    webPreferences.sandbox = true;
    webPreferences.nodeIntegration = false;
    webPreferences.nodeIntegrationInSubFrames = false;
    webPreferences.contextIsolation = true;
    webPreferences.webSecurity = true;
    webPreferences.allowRunningInsecureContent = false;
    webPreferences.disableHtmlFullscreenWindowResize = true;
    // A drop must never navigate the tab around the automation port's navigate() (review on c29c7e5).
    webPreferences.navigateOnDragDrop = false;
  });
  win.webContents.on("did-attach-webview", (_event, contents) => {
    // A document viewer guest is not a browser tab: no context menu, no preview manager.
    if (deps.docViewer?.()?.claim(win.webContents.id, contents) === true) return;
    deps.trackGuestFullscreen?.(contents);
    installGuestContextMenu(win, contents, log);
    void previewManager.prepareWebview(contents);
  });
}

export { attachMainWindowNavigation, getWindowExternalOpener } from "./subframeNavigationPolicy.ts";

export function attachMacSwipe(win: BrowserWindow): void {
  if (process.platform === "darwin") {
    // Mouse drivers can deliver Back/Forward as macOS swipe gestures instead of buttons.
    win.on("swipe", (_event, direction) => {
      const history = win.webContents.navigationHistory;
      if (direction === "left" && history.canGoBack()) history.goBack();
      else if (direction === "right" && history.canGoForward()) history.goForward();
    });
  }
}

export function attachMainWindowBounds(
  win: BrowserWindow,
  deps: {
    readonly windowStateFile: string;
    readonly log: (line: string) => void;
    readonly displayBounds: () => Electron.Rectangle[];
    /** Skips persisting bounds while a hidden background window has never been shown to the user. */
    readonly shouldPersist?: () => boolean;
  },
): void {
  const { windowStateFile, log, displayBounds, shouldPersist } = deps;
  let persistTimer: ReturnType<typeof setTimeout> | null = null;
  let lastPersistedKey: string | null = null;
  const persistBounds = () => {
    if (persistTimer !== null) clearTimeout(persistTimer);
    persistTimer = null;
    if (win.isDestroyed() || win.isFullScreen() || win.isMinimized() || shouldPersist?.() === false || autoStagedWindows.has(win)) return;
    const maximized = win.isMaximized();
    const bounds = maximized
      ? normalBoundsOnWindowDisplay(win.getNormalBounds(), win.getBounds(), displayBounds())
      : win.getBounds();
    const x = Math.round(bounds.x);
    const y = Math.round(bounds.y);
    const width = Math.max(MIN_MAIN_WINDOW_WIDTH, Math.round(bounds.width));
    const height = Math.max(MIN_MAIN_WINDOW_HEIGHT, Math.round(bounds.height));
    const key = `${x},${y},${width},${height},${maximized ? 1 : 0}`;
    if (key === lastPersistedKey) return;
    try {
      const ok = DesktopAppSettings.writeMainWindowState(windowStateFile, {
        mainWindowBounds: { x, y, width, height },
        mainWindowMaximized: maximized,
      });
      if (ok) lastPersistedKey = key;
    } catch (error) {
      log(`failed to save window bounds: ${String(error)}`);
    }
  };
  const scheduleBoundsPersist = () => {
    if (persistTimer !== null) clearTimeout(persistTimer);
    persistTimer = setTimeout(persistBounds, MAIN_WINDOW_BOUNDS_PERSIST_DEBOUNCE_MS);
  };
  win.on("resize", scheduleBoundsPersist);
  win.on("move", scheduleBoundsPersist);
  win.on("maximize", scheduleBoundsPersist);
  win.on("unmaximize", scheduleBoundsPersist);
  win.on("close", persistBounds);
}
