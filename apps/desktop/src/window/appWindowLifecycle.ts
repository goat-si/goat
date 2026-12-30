import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { MainWindowZoomDirection } from "./DesktopApplicationMenu.ts";
import {
  isDarkWindowBackground,
  syncMacosWindowButtons,
  syncTitleBarOverlay,
} from "./DesktopWindowAppearance.ts";
import { applyNonMacMenuBarPolicy, syncWindowSurfaceAppearance } from "./linuxChromePolicy.ts";

export interface AppWindowLifecycleDeps {
  readonly platform: NodeJS.Platform;
  readonly isAppUrl: (url: string | undefined) => boolean;
  /** An update is quitting the app: a page's beforeunload must not keep it open. */
  readonly isQuittingForUpdate: () => boolean;
  readonly onZoom: (direction: MainWindowZoomDirection) => void;
  /** Centre the traffic lights when the app page loads (a popout; the main window does it in its own load handler). */
  readonly syncButtonsOnLoad: boolean;
  readonly shouldSyncBackgroundColor?: () => boolean;
}

/** The built-in browser's live pages in every app window. */
const browserPages = new Set<Electron.WebContents>();

export function attachAppWindowLifecycle(win: Electron.BrowserWindow, deps: AppWindowLifecycleDeps): void {
  const contents = win.webContents;
  applyNonMacMenuBarPolicy(win, deps.platform);
  contents.on("input-event", (_event, input) => {
    if (win.isDestroyed()) return;
    if (input.type === "gestureScrollEnd") contents.send(IPC_CHANNELS.TRACKPAD_SCROLL_END);
  });
  contents.on("will-prevent-unload", (event) => {
    if (deps.isQuittingForUpdate()) event.preventDefault();
  });
  contents.on("did-attach-webview", (_event, page) => {
    browserPages.add(page);
    page.once("destroyed", () => browserPages.delete(page));
  });
  contents.on("zoom-changed", (_event, direction) => {
    if (!win.isDestroyed()) deps.onZoom(direction);
  });
  let lastOverlayDark: boolean | null = null;
  contents.on("did-change-theme-color", (_event, raw) => {
    if (win.isDestroyed() || !deps.isAppUrl(contents.getURL())) return;
    // Sync the native backing backgroundColor across OSes without double-calling setTitleBarOverlay;
    // skip when native translucent vibrancy is active so opaque fills never paint over vibrancy.
    if (deps.shouldSyncBackgroundColor?.() !== false) {
      syncWindowSurfaceAppearance(
        {
          isDestroyed: () => win.isDestroyed(),
          setBackgroundColor: (color) => win.setBackgroundColor?.(color),
        },
        raw,
        deps.platform,
      );
    }
    if (deps.platform === "darwin") return;
    const dark = isDarkWindowBackground(raw);
    if (dark === null || dark === lastOverlayDark) return;
    if (syncTitleBarOverlay(win, dark, deps.platform)) {
      lastOverlayDark = dark;
    }
  });
  if (deps.syncButtonsOnLoad && deps.platform === "darwin") {
    contents.on("did-finish-load", () => {
      if (!win.isDestroyed() && deps.isAppUrl(contents.getURL())) syncMacosWindowButtons(win);
    });
  }
  if (deps.platform === "darwin") {
    // AppKit can reset the buttons on leaving fullscreen. Reposition them at the current zoom.
    // The page reclaims their space in fullscreen and needs the state again after reload.
    const sendFullscreen = (fullscreen: boolean) => {
      if (!win.isDestroyed()) contents.send(IPC_CHANNELS.WINDOW_FULLSCREEN, fullscreen);
    };
    win.on("enter-full-screen", () => sendFullscreen(true));
    win.on("leave-full-screen", () => {
      if (!win.isDestroyed()) syncMacosWindowButtons(win);
      sendFullscreen(false);
    });
    contents.on("did-finish-load", () => {
      if (!win.isDestroyed() && deps.isAppUrl(contents.getURL())) sendFullscreen(win.isFullScreen());
    });
  }
}

// Chromium shares zoom by origin, so every app window needs its buttons repositioned.
export function zoomAppWindow(
  direction: MainWindowZoomDirection,
  win: Electron.BrowserWindow | undefined,
  appWindows: () => Iterable<Electron.BrowserWindow>,
  platform: NodeJS.Platform,
): void {
  if (win === undefined || win.isDestroyed()) return;
  const contents = win.webContents;
  // Electron gives a window's zoom to the pages inside it; each browser tab keeps its own (preview/TabLife.ts zoomFactor).
  const kept = [...browserPages].map((page) => [page, page.getZoomFactor()] as const);
  contents.setZoomLevel(direction === "reset" ? 0 : contents.getZoomLevel() + (direction === "in" ? 0.5 : -0.5));
  for (const [page, factor] of kept) page.setZoomFactor(factor);
  if (platform !== "darwin") return;
  for (const each of appWindows()) syncMacosWindowButtons(each);
}

export function parseZoomDirection(value: unknown): MainWindowZoomDirection | null {
  return value === "in" || value === "out" || value === "reset" ? value : null;
}

// Let the focused Browser or Artifact panel handle zoom first. panelZoomPreload.ts
// sends ZOOM_WINDOW back if the page declines.
export function requestAppZoom(
  direction: MainWindowZoomDirection,
  win: Electron.BrowserWindow | undefined,
  appWindows: () => Iterable<Electron.BrowserWindow>,
  platform: NodeJS.Platform,
  isAppUrl: (url: string | undefined) => boolean,
): void {
  if (win === undefined || win.isDestroyed()) return;
  const contents = win.webContents;
  if (contents.isCrashed() || contents.isLoadingMainFrame() || !isAppUrl(contents.getURL())) zoomAppWindow(direction, win, appWindows, platform);
  else contents.send(IPC_CHANNELS.ZOOM_REQUEST, direction);
}
