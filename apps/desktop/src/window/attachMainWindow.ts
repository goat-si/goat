import { screen, type BrowserWindow } from "electron";
import * as DesktopAppSettings from "../settings/DesktopAppSettings.ts";
import {
  MIN_MAIN_WINDOW_HEIGHT,
  MIN_MAIN_WINDOW_WIDTH,
  normalBoundsOnWindowDisplay,
} from "./mainWindowPlacement.ts";
import { createMainWindowNavigationGuard } from "./rendererNavigation.ts";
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

export function reveal(win: BrowserWindow, reconcile: (win: BrowserWindow) => void): void {
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
  // Keep normal background throttling enabled unless an explicit recording/screencast hold is active.
  reconcile(win);
}

export function createInitialWindowReveal(
  win: BrowserWindow,
  maximized: boolean | undefined,
  takeBackgroundLaunch: () => boolean,
  reconcile: (win: BrowserWindow) => void,
): () => void {
  let shown = false;
  return () => {
    if (shown || win.isDestroyed()) return;
    shown = true;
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
    /** Part 4-2 2.9c: follows a browser tab's HTML fullscreen so a GOAT deep link can leave it (window/fullscreenExit.ts). */
    readonly trackGuestFullscreen?: (guest: Electron.WebContents) => void;
  },
): void {
  const { log, browserSessions, guestPreload, installGuestContextMenu, previewManager } = deps;
  // v1 DesktopWindow.ts:465-490: only our browser partition may attach, and the guest always runs the app's own
  // preload, whatever the element asked for.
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
  // v1 DesktopWindow.ts:585-588.
  win.webContents.on("did-attach-webview", (_event, contents) => {
    // A document viewer guest is not a browser tab: no context menu, no preview manager.
    if (deps.docViewer?.()?.claim(win.webContents.id, contents) === true) return;
    deps.trackGuestFullscreen?.(contents);
    installGuestContextMenu(win, contents, log);
    void previewManager.prepareWebview(contents);
  });
}

const windowExternalOpeners = new WeakMap<BrowserWindow, (url: unknown) => Promise<boolean>>();

/** Returns the allowlisted external URL opener registered for `win` by attachMainWindowNavigation, if any. */
export function getWindowExternalOpener(win: BrowserWindow): ((url: unknown) => Promise<boolean>) | undefined {
  return windowExternalOpeners.get(win);
}

export function attachMainWindowNavigation(
  win: BrowserWindow,
  deps: {
    readonly isAppUrl: (url: string | undefined) => boolean;
    readonly openExternalIfSafe: (url: unknown) => Promise<boolean>;
    readonly log: (line: string) => void;
  },
): void {
  const { isAppUrl, openExternalIfSafe, log } = deps;
  windowExternalOpeners.set(win, openExternalIfSafe);
  win.on("page-title-updated", (event) => event.preventDefault());
  win.webContents.setWindowOpenHandler((details) => {
    const topUrl = typeof win.webContents.getURL === "function" ? win.webContents.getURL() : undefined;
    const isTopOrigin = topUrl === undefined || topUrl === "" || isAppUrl(topUrl);
    const hasUserDisposition =
      details.disposition === undefined ||
      details.disposition === "foreground-tab" ||
      details.disposition === "background-tab" ||
      details.disposition === "new-window" ||
      details.disposition === "default";
    if (isTopOrigin && hasUserDisposition) {
      void openExternalIfSafe(details.url);
    } else {
      log("stopped untrusted window.open outside app origin; nothing was opened");
    }
    return { action: "deny" };
  });
  const guard = createMainWindowNavigationGuard({ isAppUrl, openExternal: openExternalIfSafe, log });
  win.webContents.on("will-navigate", guard("navigate"));
  win.webContents.on("will-redirect", guard("redirect"));
}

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
  },
): void {
  const { windowStateFile, log, displayBounds } = deps;
  // v1 persists main window bounds (debounced, flushed on close) and restores them on display changes.
  let persistTimer: ReturnType<typeof setTimeout> | null = null;
  const persistBounds = () => {
    if (persistTimer !== null) clearTimeout(persistTimer);
    persistTimer = null;
    if (win.isDestroyed() || win.isFullScreen() || win.isMinimized()) return;
    const maximized = win.isMaximized();
    const bounds = maximized
      ? normalBoundsOnWindowDisplay(win.getNormalBounds(), win.getBounds(), displayBounds())
      : win.getBounds();
    try {
      DesktopAppSettings.writeMainWindowState(windowStateFile, {
        mainWindowBounds: {
          x: Math.round(bounds.x),
          y: Math.round(bounds.y),
          width: Math.max(MIN_MAIN_WINDOW_WIDTH, Math.round(bounds.width)),
          height: Math.max(MIN_MAIN_WINDOW_HEIGHT, Math.round(bounds.height)),
        },
        mainWindowMaximized: maximized,
      });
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
