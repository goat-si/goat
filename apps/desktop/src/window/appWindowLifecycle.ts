// The hooks every app window needs, the main window and each thread popout alike (#5630: popouts had none of them):
// macOS trackpad scroll-end forwarding (the timeline's auto-follow), an update quit that no page's beforeunload may
// hold, wheel and pinch zoom on the window it happened in (GOAT 1 DesktopWindow.ts zooms the originating window), and
// on macOS the traffic lights kept centred in the zoomed top bar. No Electron runtime import, so it is tested with fakes.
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
  /** A wheel or pinch zoom in this window. */
  readonly onZoom: (direction: MainWindowZoomDirection) => void;
  /** Centre the traffic lights when the app page loads (a popout; the main window does it in its own load handler). */
  readonly syncButtonsOnLoad: boolean;
  /**
   * Returns false while a window has active translucent native vibrancy so did-change-theme-color
   * does not repaint an opaque backing over the vibrancy layer. Defaults to syncing.
   */
  readonly shouldSyncBackgroundColor?: () => boolean;
}

/** The built-in browser's pages in every app window (a page leaves with its window or its tab). */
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
    // Full screen skips the sync (its traffic lights are hidden): a zoom made meanwhile shows when it ends (GOAT 1
    // DesktopWindow.ts re-syncs on leave-full-screen; AppKit can also reset the buttons when full screen ends).
    // The page hears every change (preload getWindowFullscreenState / onWindowFullscreenStateChange) and, while
    // the traffic lights are hidden, gives their space back to its top-left controls; a reload asks again on load.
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

/**
 * Zooms `win` half a step (v1 DesktopWindow.zoomWindow). Chromium keeps one zoom level per origin, so every app window
 * on the app's page scales with it: on macOS each one's traffic lights follow its own top bar.
 */
export function zoomAppWindow(
  direction: MainWindowZoomDirection,
  win: Electron.BrowserWindow | undefined,
  appWindows: () => Iterable<Electron.BrowserWindow>,
  platform: NodeJS.Platform,
): void {
  if (win === undefined || win.isDestroyed()) return;
  const contents = win.webContents;
  // Electron gives a window's zoom to the pages inside it; each browser tab keeps its own (preview/TabLife.ts zoomFactor).
  const kept: Array<readonly [Electron.WebContents, number]> = [];
  for (const page of browserPages) {
    if (page.isDestroyed()) browserPages.delete(page);
    else kept.push([page, page.getZoomFactor()]);
  }
  contents.setZoomLevel(direction === "reset" ? 0 : contents.getZoomLevel() + (direction === "in" ? 0.5 : -0.5));
  for (const [page, factor] of kept) page.setZoomFactor(factor);
  if (platform !== "darwin") return;
  for (const each of appWindows()) syncMacosWindowButtons(each);
}

/** A zoom direction a page sent, or null for anything else. */
export function parseZoomDirection(value: unknown): MainWindowZoomDirection | null {
  return value === "in" || value === "out" || value === "reset" ? value : null;
}

/**
 * View > Zoom In, Zoom Out and Actual Size (and their accelerators, for a keydown no page took): the window's page answers
 * first, since focus may be in its right panel's Browser or Artifact tab, and sends ZOOM_WINDOW back when it is not
 * (panelZoomPreload.ts). A window without a live app page zooms at once.
 */
export function requestAppZoom(
  direction: MainWindowZoomDirection,
  win: Electron.BrowserWindow | undefined,
  appWindows: () => Iterable<Electron.BrowserWindow>,
  platform: NodeJS.Platform,
  isAppUrl: (url: string | undefined) => boolean,
): void {
  if (win === undefined || win.isDestroyed()) return;
  const contents = win.webContents;
  if (contents.isCrashed() || !isAppUrl(contents.getURL())) zoomAppWindow(direction, win, appWindows, platform);
  else contents.send(IPC_CHANNELS.ZOOM_REQUEST, direction);
}
