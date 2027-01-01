// P15: builds the thread popout windows that window/threadPopoutWindow.ts keeps. A popout is a small app window on the
// app's own page at /popout/thread/<id>: the main window's preload and sandboxed web preferences without <webview> (the
// built-in browser stays in the main window), the main window's window-open refusal, a navigation guard that keeps it
// on its own page (another app page opens in the main window, anything else in the browser), its title from the page
// (the thread's), and a reload after a renderer crash. Loaded with the subsystems (mainSubsystems.ts): popouts open on
// a renderer's request, never at boot.
import { BrowserWindow, Menu, nativeTheme, screen } from "electron";
import { desktopText } from "../i18n/desktopText.ts";
import { attachAppWindowLifecycle } from "./appWindowLifecycle.ts";
import type { MainWindowZoomDirection } from "./DesktopApplicationMenu.ts";
import {
  getInitialWindowBackgroundColor,
  isDarkWindowBackground,
  readWindowBackground,
} from "./DesktopWindowAppearance.ts";
import { installAppWindowContextMenu } from "./guestContextMenu.ts";
import { createKeepOnTop, KEEP_ON_TOP_MENU_ID } from "./keepOnTop.ts";
import { resolvePopoutWindowChromeOptions, sanitizeDisplayWorkAreas } from "./linuxChromePolicy.ts";
import { mainWindowWebPreferences } from "./mainWindowWebPreferences.ts";
import { createRendererRecovery } from "./rendererLoadPolicy.ts";
import {
  createSubframeNavigationGuard,
  isAllowedSubframeNavigation,
} from "./subframeNavigationPolicy.ts";
import {
  createThreadPopoutManager,
  THREAD_POPOUT_MIN_SIZE,
  threadPopoutBounds,
  threadPopoutNavigation,
  threadPopoutUrl,
  type ThreadPopoutManager,
  type ThreadPopoutRef,
  type ThreadPopoutRequest,
} from "./threadPopoutWindow.ts";

/**
 * What main.ts knows about its own windows: the preload, the kept background colour, safe mode, the window icon, whether
 * an update is quitting the app, and how a window zooms (#5630: a popout gets the main window's lifecycle hooks).
 */
export interface ThreadPopoutWindowOptions {
  readonly preload: string;
  readonly windowBackgroundFile: string;
  readonly safeMode: boolean;
  readonly icon?: string | undefined;
  readonly isQuittingForUpdate: () => boolean;
  readonly zoom: (direction: MainWindowZoomDirection, win: BrowserWindow) => void;
  /** Attaches the shared idle memory reclaimer so popout windows reclaim memory when hidden or under pressure. */
  readonly idleReclaim?: { attach(win: BrowserWindow): void };
}

export interface ThreadPopoutInstallDeps extends ThreadPopoutWindowOptions {
  readonly applicationUrl: string;
  readonly isAppUrl: (url: string | undefined) => boolean;
  readonly isAllowedSubframeUrl?: (url: string | undefined) => boolean;
  readonly openExternalIfSafe: (url: unknown) => Promise<boolean>;
  /** Opens a page of the app in the main window (mainIpcHandlers openAppLink). */
  readonly openAppUrl: (url: string) => void;
  readonly log: (line: string) => void;
  readonly mainWindow: () => BrowserWindow | undefined;
  /** The app's SecretCaptureGuard. */
  readonly secretCapture: { register(win: BrowserWindow): void };
  /** Starts the page through window/appWindowLoader.ts, so host endpoint changes reach the popout like any app window. */
  readonly load: (win: BrowserWindow, url: string) => void;
  /** A popout closed (apps/web threadPopoutOutbox.ts takes over its outbox in the main window). */
  readonly onClosed: (ref: ThreadPopoutRef) => void;
}

type KeepOnTop = ReturnType<typeof createKeepOnTop<BrowserWindow>>;
export type ThreadPopouts = ThreadPopoutManager<BrowserWindow> & { readonly keepOnTop: KeepOnTop };

export function installThreadPopouts(deps: ThreadPopoutInstallDeps): ThreadPopouts {
  const keepOnTop = createKeepOnTop<BrowserWindow>({
    frontPopout: () => {
      const focused = BrowserWindow.getFocusedWindow();
      return focused !== null && manager.isPopout(focused) ? focused : undefined;
    },
    menuItem: () => Menu.getApplicationMenu()?.getMenuItemById(KEEP_ON_TOP_MENU_ID) ?? null,
  });
  const manager = createThreadPopoutManager<BrowserWindow>({
    createWindow: (request, index) => {
      const win = createThreadPopoutWindow(deps, request, index, keepOnTop);
      keepOnTop.watch(win);
      return win;
    },
    mainContents: () => {
      const main = deps.mainWindow();
      return main !== undefined && !main.isDestroyed() ? main.webContents : undefined;
    },
    secretCapture: deps.secretCapture,
    ...(deps.idleReclaim ? { idleReclaim: deps.idleReclaim } : {}),
    onClosed: deps.onClosed,
    log: deps.log,
  });
  return { ...manager, keepOnTop };
}

function displayWorkAreas(log: (line: string) => void): Electron.Rectangle[] {
  try {
    return sanitizeDisplayWorkAreas(screen.getAllDisplays());
  } catch (error) {
    log("thread popout: failed to read displays, using defaults: " + String(error));
    return [];
  }
}

function attachPopoutWindowCloseShortcut(
  win: BrowserWindow,
  contents: Electron.WebContents,
  surface: ThreadPopoutRequest["surface"],
): void {
  // DesktopApplicationMenu omits CmdOrCtrl+W so the main window owns tab/panel close; standalone popout windows
  // have no right-panel tab strip, so Cmd+W (macOS, all surfaces) and Ctrl+W (non-macOS, except terminal where
  // Ctrl+W is readline backward-kill-word) close the popout window directly.
  contents.on("before-input-event", (event, input) => {
    if (input.type !== "keyDown" || input.isAutoRepeat || input.alt || input.shift) return;
    if (input.isComposing === true || input.key === "Process" || input.key === "Dead") return;
    const lower = input.key.toLowerCase();
    const isW = lower === "w" || (input.code === "KeyW" && !/^[a-z]$/.test(lower));
    if (!isW) return;
    const shouldClose =
      process.platform === "darwin"
        ? input.meta && !input.control
        : surface !== "terminal" && input.control && !input.meta;
    if (!shouldClose) return;
    event.preventDefault();
    if (!win.isDestroyed()) win.close();
  });
}

function createThreadPopoutWindow(deps: ThreadPopoutInstallDeps, request: ThreadPopoutRequest, index: number, keepOnTop: KeepOnTop): BrowserWindow {
  const dark = nativeTheme.shouldUseDarkColors;
  const main = deps.mainWindow();
  const bounds = threadPopoutBounds({
    requested: request.bounds,
    index,
    anchor: main !== undefined && !main.isDestroyed() ? main.getBounds() : undefined,
    workAreas: displayWorkAreas(deps.log),
    surface: request.surface,
  });
  const backgroundColor = getInitialWindowBackgroundColor(
    dark,
    deps.safeMode ? null : readWindowBackground(deps.windowBackgroundFile),
  );
  const win = new BrowserWindow({
    ...bounds,
    minWidth: THREAD_POPOUT_MIN_SIZE.width,
    minHeight: THREAD_POPOUT_MIN_SIZE.height,
    show: false,
    autoHideMenuBar: true,
    ...(process.platform === "darwin" ? { disableAutoHideCursor: true } : {}),
    ...(deps.icon !== undefined ? { icon: deps.icon } : {}),
    backgroundColor,
    ...resolvePopoutWindowChromeOptions({
      platform: process.platform,
      env: process.env,
      shouldUseDarkColors: isDarkWindowBackground(backgroundColor) ?? dark,
    }),
    webPreferences: { ...mainWindowWebPreferences(deps.preload), webviewTag: false },
  });
  const contents = win.webContents;
  contents.setWindowOpenHandler(() => {
    deps.log("thread popout: stopped window.open");
    return { action: "deny" };
  });
  const ownUrl = threadPopoutUrl(deps.applicationUrl, request);
  const guard =
    (kind: "navigate" | "redirect") =>
    (event: { preventDefault(): void; readonly isMainFrame?: boolean; readonly url?: string }, url?: string) => {
      const targetUrl = typeof url === "string" ? url : (event.url ?? "");
      if (event.isMainFrame === false) {
        if (!deps.isAppUrl(targetUrl)) {
          event.preventDefault();
          deps.log("thread popout: stopped a subframe navigation away from its page; nothing was opened");
        }
        return;
      }
      const target = threadPopoutNavigation(targetUrl, ownUrl, deps.isAppUrl);
      if (target === "stay") return;
      event.preventDefault();
      if (kind === "redirect" || target === "refuse") deps.log("thread popout: stopped a " + kind + " away from its page; nothing was opened");
      else if (target === "main-window") deps.openAppUrl(targetUrl);
      else void deps.openExternalIfSafe(targetUrl);
    };
  const isAllowedSubframeUrl =
    deps.isAllowedSubframeUrl ??
    ((url: string) => isAllowedSubframeNavigation({ applicationUrl: deps.applicationUrl, navigationUrl: url }));
  contents.on("will-navigate", guard("navigate"));
  contents.on(
    "will-frame-navigate",
    createSubframeNavigationGuard({
      isAppUrl: deps.isAppUrl,
      isAllowedSubframeUrl,
      log: (m) => deps.log(`thread popout: ${m}`),
    }),
  );
  contents.on("will-redirect", guard("redirect"));
  attachPopoutWindowCloseShortcut(win, contents, request.surface);
  installAppWindowContextMenu(win, deps.log, {
    openExternal: deps.openExternalIfSafe,
    isAppUrl: deps.isAppUrl,
    // macOS has it in the Window menu; the others hide the menu bar.
    ...(process.platform === "darwin"
      ? {}
      : { windowItems: () => [{ label: desktopText("keepOnTop"), type: "checkbox" as const, checked: win.isAlwaysOnTop(), click: () => keepOnTop.toggle(win) }] }),
  });
  // #5630: trackpad scroll end, the update quit past beforeunload, wheel zoom and its traffic lights, as the main window.
  attachAppWindowLifecycle(win, {
    platform: process.platform,
    isAppUrl: deps.isAppUrl,
    isQuittingForUpdate: deps.isQuittingForUpdate,
    onZoom: (direction) => deps.zoom(direction, win),
    syncButtonsOnLoad: true,
  });
  const planRecovery = createRendererRecovery((line) => deps.log("thread popout: " + line));
  let recoveryTimer: ReturnType<typeof setTimeout> | undefined;
  win.once("closed", () => {
    if (recoveryTimer !== undefined) {
      clearTimeout(recoveryTimer);
      recoveryTimer = undefined;
    }
  });
  contents.on("render-process-gone", (_event, details) => {
    const reloadInMs = planRecovery(details, win.isDestroyed());
    if (reloadInMs === null) return;
    if (recoveryTimer !== undefined) clearTimeout(recoveryTimer);
    recoveryTimer = setTimeout(() => {
      recoveryTimer = undefined;
      if (!win.isDestroyed()) contents.reload();
    }, reloadInMs);
  });
  let revealed = false;
  const revealPopout = () => {
    if (revealed || win.isDestroyed()) return;
    revealed = true;
    win.show();
    win.focus();
  };
  win.once("ready-to-show", revealPopout);
  if (process.platform === "linux") {
    // Linux Wayland/X11 compositors can miss ready-to-show; match main.ts's did-finish-load fallback.
    contents.on("did-finish-load", () => {
      if (!win.isDestroyed() && deps.isAppUrl(contents.getURL())) revealPopout();
    });
  }
  deps.load(win, ownUrl);
  return win;
}
