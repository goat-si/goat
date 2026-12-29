import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname } from "node:path";
import { app, BrowserWindow, dialog, nativeImage, Notification, screen, shell, type IpcMain } from "electron";
import { DesktopPowerGuard, isPowerSaveBlockMode, validatePowerSaveKey } from "./app/DesktopPowerGuard.ts";
import { handleSecretCapture, SecretCaptureGuard } from "./app/SecretCaptureGuard.ts";
import {
  buildOAuthCallbackAppUrl,
  classifyIncomingDeepLink,
  describeIncomingDeepLink,
  validateOpenFilePath,
  type DesktopRendererDeepLink,
} from "./app/deepLinks.ts";
import { desktopUiStringsVersion, setDesktopUiStrings } from "./i18n/desktopText.ts";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import type { NotificationIpcMain } from "./notifications/desktopNotificationIpc.ts";
import type { BrowserPermissionResponseDecision } from "./preview/BrowserPermissions.ts";
import type { HostState } from "./hostSupervisor.ts";
import type { ThreadPopouts, ThreadPopoutWindowOptions } from "./window/threadPopouts.ts";
import { isGoatDeepLinkSchemeUrl } from "./window/fullscreenExit.ts";
import { parseZoomDirection } from "./window/appWindowLifecycle.ts";

type Subsystems = typeof import("./mainSubsystems.ts");

export interface MainIpcBindings {
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  readonly log: (line: string) => void;
  readonly refreshApplicationMenu: () => void | undefined;
  readonly syncTrayComputerUseFromSafety: () => void;
  readonly desktopTray: () => { refresh(): void } | undefined;
  readonly updateTitles: (state: HostState) => void;
  readonly supervisor: () => { readonly state: HostState };
  readonly permissionDock: () => ReturnType<Subsystems["createBrowserPermissionDockBridge"]>;
  readonly promptBridge: () => ReturnType<Subsystems["createBrowserPromptBridge"]>;
  readonly isHiddenBackgroundWindow?: (win: Electron.BrowserWindow) => boolean;
  readonly localPreviewProtocol: () => ReturnType<Subsystems["createLocalPreviewProtocol"]>;
  readonly externalLauncher: () => ReturnType<Subsystems["createExternalLauncher"]>;
  readonly lazy: () => Subsystems;
  readonly powerGuard: () => DesktopPowerGuard;
  readonly openExternalIfSafe: (url: unknown) => Promise<boolean>;
  readonly liveAppWindows: () => Electron.BrowserWindow[];
  readonly isAppUrl: (url: string | undefined) => boolean;
  readonly isAllowedSubframeUrl: (url: string | undefined) => boolean;
  readonly mainWindow: () => Electron.BrowserWindow | undefined;
  readonly createWindow: () => Electron.BrowserWindow;
  readonly windowLoader: () => {
    setPendingUrl(url: string): void;
    isLoaded(win: Electron.BrowserWindow): boolean;
    load(win: Electron.BrowserWindow, url?: string): void;
  };
  /** P15: how main builds its windows, for the thread popouts (window/threadPopouts.ts). */
  readonly threadPopoutWindow: ThreadPopoutWindowOptions;
  readonly revealReturn: (win: Electron.BrowserWindow) => void;
  readonly reveal: (win: Electron.BrowserWindow) => void;
  /** Part 4-2 2.9c: leaves every tab's and the window page's HTML fullscreen; OS fullscreen stays (window/fullscreenExit.ts). */
  readonly exitFullscreen: (win: Electron.BrowserWindow | undefined) => void;
  readonly subsystemsInstalled: () => boolean;
  readonly applicationUrl: string;
  readonly appUserModelId: string;
  /** The app icon file for Linux notifications, when the package has one. */
  readonly notificationIcon: string | undefined;
}

export function createMainIpcHandlers(b: MainIpcBindings) {
  const secretCaptureGuard = new SecretCaptureGuard();
  const setSecretCapture = (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    const trusted = b.trustedInvoke(event);
    const win = trusted ? BrowserWindow.fromWebContents(event.sender) : null;
    return handleSecretCapture(secretCaptureGuard, trusted, win, payload, process.platform);
  };
  // Loaded on first use so the clipboard module stays out of the boot chunk.
  const voiceStealthClipboardWrite = async (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    const mod = await import("./voice/stealthPasteboard.ts");
    const request = mod.parseStealthClipboardWritePayload(payload);
    if (request === null) throw new Error("Invalid stealth clipboard payload.");
    return mod.copyDictationWithElectron(request);
  };
  const onUiStrings = (event: Electron.IpcMainEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) return;
    const before = desktopUiStringsVersion();
    if (!setDesktopUiStrings(payload) || desktopUiStringsVersion() === before) return;
    b.refreshApplicationMenu();
    b.syncTrayComputerUseFromSafety();
    b.desktopTray()?.refresh();
    b.updateTitles(b.supervisor().state);
  };

  const permissionDockReadyContents = new Set<Electron.WebContents>();
  const livePermissionDockContents = (): Electron.WebContents[] => {
    const live: Electron.WebContents[] = [];
    for (const contents of permissionDockReadyContents) {
      if (contents.isDestroyed()) {
        permissionDockReadyContents.delete(contents);
        continue;
      }
      if (b.isAppUrl(contents.getURL())) live.push(contents);
    }
    return live;
  };
  const promptReadyContents = new Set<Electron.WebContents>();
  const livePromptContents = (): Electron.WebContents[] => {
    const live: Electron.WebContents[] = [];
    for (const contents of promptReadyContents) {
      if (contents.isDestroyed()) {
        promptReadyContents.delete(contents);
        continue;
      }
      if (b.isAppUrl(contents.getURL())) live.push(contents);
    }
    return live;
  };
  const isActivePayload = (p: unknown): boolean =>
    typeof p === "object" && p !== null && !Array.isArray(p) && (p as Record<string, unknown>)["active"] === true;
  const onPermissionDockReady = (event: Electron.IpcMainEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) return;
    trackRendererLifecycle(event.sender);
    if (isActivePayload(payload)) permissionDockReadyContents.add(event.sender);
    else if (permissionDockReadyContents.delete(event.sender) && livePermissionDockContents().length === 0) b.permissionDock().cancelPending();
  };
  const onPromptReady = (event: Electron.IpcMainEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) return;
    trackRendererLifecycle(event.sender);
    if (isActivePayload(payload)) promptReadyContents.add(event.sender);
    else if (promptReadyContents.delete(event.sender) && livePromptContents().length === 0) b.promptBridge().cancelPending("no-listener");
  };
  const VALID_PERMISSION_RESPONSE_DECISIONS: ReadonlySet<string> = new Set([
    "allow-once",
    "allow-origin",
    "block",
    "dismiss",
  ]);
  const createLocalFileUrl = async (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
      throw new Error("Invalid local file preview payload.");
    }
    const record = payload as Record<string, unknown>;
    const filePath = record["filePath"];
    if (typeof filePath !== "string" || filePath.trim().length === 0) {
      throw new Error("Invalid filePath.");
    }
    const workspaceRoot = record["workspaceRoot"];
    if (workspaceRoot !== undefined && workspaceRoot !== null && typeof workspaceRoot !== "string") {
      throw new Error("Invalid workspaceRoot.");
    }
    const { url } = await b.localPreviewProtocol().registerFile({
      filePath,
      ...(workspaceRoot !== undefined ? { workspaceRoot } : {}),
    });
    return { url };
  };
  const respondPermission = (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
      throw new Error("Invalid permission response payload.");
    }
    const record = payload as Record<string, unknown>;
    const requestId = record["requestId"];
    const decision = record["decision"];
    if (typeof requestId !== "string" || requestId.trim().length === 0) {
      throw new Error("Invalid requestId.");
    }
    if (typeof decision !== "string" || !VALID_PERMISSION_RESPONSE_DECISIONS.has(decision)) {
      throw new Error("Invalid permission decision.");
    }
    return b.permissionDock().respond(requestId, decision as BrowserPermissionResponseDecision);
  };
  const listPermissions = (event: Electron.IpcMainInvokeEvent) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    return b.permissionDock().listPending();
  };
  // A notification click brings the window forward (v1 desktopBridge.revealWindow, ipc/methods/window.ts:399-414 @
  // 916b5ccc1b2: only the asking window).
  const revealWindowIpc = (event: Electron.IpcMainInvokeEvent) => {
    if (!b.trustedInvoke(event)) return;
    const win = BrowserWindow.fromWebContents(event.sender);
    if (win && !win.isDestroyed()) b.revealReturn(win);
  };

  // P15 thread popouts (window/threadPopoutWindow.ts): built on the first request, from the subsystems chunk.
  let threadPopouts: ThreadPopouts | undefined;
  const popouts = (): ThreadPopouts =>
    (threadPopouts ??= b.lazy().installThreadPopouts({
      ...b.threadPopoutWindow,
      applicationUrl: b.applicationUrl,
      isAppUrl: b.isAppUrl,
      isAllowedSubframeUrl: b.isAllowedSubframeUrl,
      openExternalIfSafe: b.openExternalIfSafe,
      openAppUrl: (url) => {
        openAppLink(url);
      },
      log: b.log,
      mainWindow: b.mainWindow,
      secretCapture: secretCaptureGuard,
      load: (win, url) => b.windowLoader().load(win, url),
      onClosed: (ref) => {
        const contents = b.mainWindow()?.webContents;
        if (contents !== undefined && !contents.isDestroyed() && b.isAppUrl(contents.getURL())) contents.send(IPC_CHANNELS.THREAD_POPOUT_CLOSED, ref);
      },
    }));
  /** Opens a thread in its own window, or focuses the one it has; past the cap the renderer is told so. */
  const openThreadPopout = (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    const request = b.lazy().parseThreadPopoutRequest(payload);
    if (request === null) throw new Error("Invalid thread popout request.");
    return popouts().open(request);
  };
  /** Closes a thread's popout; with dock, shows the thread in the main window (also for a thread with no popout), and with
   * keepOpen the popout stays (a tab clicked in it opens over there). */
  const closeThreadPopout = (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    const ref = b.lazy().parseThreadPopoutRef(payload);
    if (ref === null) throw new Error("Invalid thread popout request.");
    const { keepOpen, link } = b.lazy().parsePopoutDock(payload, ref);
    const closed = !keepOpen && (threadPopouts?.close(ref) ?? false);
    if (link) {
      deliverDeepLink(link);
      const main = b.mainWindow();
      if (main !== undefined && !main.isDestroyed()) b.reveal(main);
    }
    return { closed };
  };
  const listThreadPopouts = (event: Electron.IpcMainInvokeEvent) =>
    b.trustedInvoke(event) ? (threadPopouts?.list() ?? []) : [];
  const installThreadPopoutIpc = (ipcMain: IpcMain) => {
    ipcMain.handle(IPC_CHANNELS.THREAD_POPOUT_OPEN, (event, payload) => openThreadPopout(event, payload));
    ipcMain.handle(IPC_CHANNELS.THREAD_POPOUT_CLOSE, (event, payload) => closeThreadPopout(event, payload));
    ipcMain.handle(IPC_CHANNELS.THREAD_POPOUT_LIST, (event) => listThreadPopouts(event));
    // The page left a View menu zoom to its window (window/panelZoomPreload.ts).
    ipcMain.on(IPC_CHANNELS.ZOOM_WINDOW, (event, value: unknown) => {
      const direction = parseZoomDirection(value);
      const win = direction !== null && b.trustedInvoke(event) ? BrowserWindow.fromWebContents(event.sender) : null;
      if (direction !== null && win !== null) b.threadPopoutWindow.zoom(direction, win);
    });
  };
  // The dock / taskbar badge (v1 ipc/methods/notificationBadge.ts:10-47: same payload checks, a PNG overlay on Windows,
  // the badge count elsewhere). GOAT 2 shows the inbox count (PRD part6/health.md 알림 "배지 숫자 = 인박스 숫자"), so it is
  // not cleared while a window has focus as v1's unseen-notification count was.
  const BADGE_IMAGE = /^data:image\/png;base64,[a-z0-9+/]+={0,2}$/i;
  let lastBadgeCount: number | null = null;
  let lastBadgePng: string | null = null;
  let badgeAppliedWindows = new WeakSet<Electron.BrowserWindow>();
  const setNotificationBadge = (event: Electron.IpcMainInvokeEvent, badge: unknown) => {
    if (!b.trustedInvoke(event)) return;
    const { count, image } = (typeof badge === "object" && badge !== null ? badge : {}) as { count?: unknown; image?: unknown };
    if (typeof count !== "number" || !Number.isInteger(count) || count < 0 || count > 2_147_483_647) return;
    const png = typeof image === "string" && image.length <= 16_384 && BADGE_IMAGE.test(image) ? image : null;
    try {
      if (process.platform === "win32") {
        const unchanged = lastBadgeCount === count && lastBadgePng === png;
        const targets = unchanged
          ? b.liveAppWindows().filter((win) => !badgeAppliedWindows.has(win))
          : b.liveAppWindows();
        if (targets.length === 0) return;
        const overlay = count > 0 && png ? nativeImage.createFromDataURL(png) : null;
        const effective = overlay?.isEmpty() ? null : overlay;
        const description = count > 0 ? `${count} waiting on you` : "";
        if (!unchanged) {
          lastBadgeCount = count;
          lastBadgePng = png;
          badgeAppliedWindows = new WeakSet<Electron.BrowserWindow>();
        }
        for (const win of targets) {
          win.setOverlayIcon(effective, description);
          badgeAppliedWindows.add(win);
        }
      } else {
        if (lastBadgeCount === count) return;
        app.setBadgeCount(count);
        lastBadgeCount = count;
      }
    } catch (error) {
      b.log(`notification badge not set: ${String(error)}`);
    }
  };

  // External editor / Finder launcher, folder picker, file drag, powerSaveBlocker, and deep-link/open-file bridges.
  const MAX_QUEUED_EVENTS = 32;
  const pendingDeepLinks: DesktopRendererDeepLink[] = [];
  const pendingOpenFiles: string[] = [];
  const deepLinkReadyContents = new WeakSet<Electron.WebContents>();
  const openFileReadyContents = new WeakSet<Electron.WebContents>();
  const trackedLifecycleContents = new WeakSet<Electron.WebContents>();

  function trackRendererLifecycle(contents: Electron.WebContents): void {
    if (trackedLifecycleContents.has(contents)) return;
    trackedLifecycleContents.add(contents);
    const ownerId = contents.id;
    const reset = () => {
      deepLinkReadyContents.delete(contents);
      openFileReadyContents.delete(contents);
      if (permissionDockReadyContents.delete(contents) && livePermissionDockContents().length === 0) {
        b.permissionDock().cancelPending();
      }
      if (promptReadyContents.delete(contents) && livePromptContents().length === 0) {
        b.promptBridge().cancelPending("no-listener");
      }
      b.powerGuard().releaseOwner(ownerId);
    };
    contents.on("did-navigate", reset);
    contents.on("render-process-gone", reset);
    contents.once("destroyed", reset);
  }

  function flushPendingDeepLinks(contents: Electron.WebContents): void {
    if (contents.isDestroyed() || !b.isAppUrl(contents.getURL()) || !deepLinkReadyContents.has(contents)) return;
    for (const link of pendingDeepLinks.splice(0)) {
      contents.send(IPC_CHANNELS.DEEP_LINK, link);
    }
  }

  function flushPendingOpenFiles(contents: Electron.WebContents): void {
    if (contents.isDestroyed() || !b.isAppUrl(contents.getURL()) || !openFileReadyContents.has(contents)) return;
    for (const filePath of pendingOpenFiles.splice(0)) {
      contents.send(IPC_CHANNELS.OPEN_FILE, filePath);
    }
  }

  const onDeepLinkReady = (event: Electron.IpcMainEvent) => {
    if (!b.trustedInvoke(event)) return;
    trackRendererLifecycle(event.sender);
    deepLinkReadyContents.add(event.sender);
    flushPendingDeepLinks(event.sender);
  };

  const onOpenFileReady = (event: Electron.IpcMainEvent) => {
    if (!b.trustedInvoke(event)) return;
    trackRendererLifecycle(event.sender);
    openFileReadyContents.add(event.sender);
    flushPendingOpenFiles(event.sender);
  };

  const getAvailableEditors = async (event: Electron.IpcMainInvokeEvent) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    return b.externalLauncher().getAvailableEditors();
  };

  let authFlowActivation: ReturnType<Subsystems["createAuthFlowActivationTracker"]> | undefined;
  const openExternalIpc = async (event: Electron.IpcMainInvokeEvent, url: unknown): Promise<boolean> => {
    if (!b.trustedInvoke(event)) return false;
    const senderFrameUrl = event.senderFrame?.url;
    const opened = await b.openExternalIfSafe(url);
    if (opened && b.subsystemsInstalled() && b.lazy().isVerifiedOAuthStartUrl(url)) {
      authFlowActivation ??= b.lazy().createAuthFlowActivationTracker();
      authFlowActivation.markActivated(senderFrameUrl);
    }
    return opened;
  };

  const openInEditor = async (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
      throw new Error("Invalid open-in-editor payload.");
    }
    const record = payload as Record<string, unknown>;
    const rawPath = typeof record["path"] === "string" ? record["path"] : record["cwd"];
    if (typeof rawPath !== "string") throw new Error("Missing target path.");
    const editor = record["editor"];
    if (!b.lazy().isEditorId(editor)) throw new Error(`Unknown editor: ${String(editor)}`);
    const line = record["line"];
    if (line !== undefined && (typeof line !== "number" || !Number.isInteger(line) || line < 1)) {
      throw new Error("Invalid line number.");
    }
    const col = record["col"];
    if (col !== undefined && (typeof col !== "number" || !Number.isInteger(col) || col < 1)) {
      throw new Error("Invalid column number.");
    }
    const projectRoot = record["projectRoot"];
    if (projectRoot !== undefined && typeof projectRoot !== "string") {
      throw new Error("Invalid projectRoot.");
    }
    const reveal = record["reveal"];
    if (reveal !== undefined && typeof reveal !== "boolean") {
      throw new Error("Invalid reveal flag.");
    }
    const userGesture = record["userGesture"];
    if (userGesture !== undefined && typeof userGesture !== "boolean") {
      throw new Error("Invalid userGesture flag.");
    }
    await b.externalLauncher().openInEditor({
      path: rawPath,
      editor,
      ...(line !== undefined ? { line } : {}),
      ...(col !== undefined ? { col } : {}),
      ...(projectRoot !== undefined ? { projectRoot } : {}),
      ...(reveal !== undefined ? { reveal } : {}),
      ...(userGesture !== undefined ? { userGesture } : {}),
    });
  };

  const revealInFinderIpc = async (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
    const rawPath =
      typeof payload === "string"
        ? payload
        : typeof payload === "object" && payload !== null && !Array.isArray(payload)
          ? (payload as Record<string, unknown>)["path"]
          : undefined;
    if (typeof rawPath !== "string") throw new Error("Missing target path.");
    await b.externalLauncher().revealInFinder(rawPath);
  };

  let pickFolderInFlight = false;
  const pickFolder = async (event: Electron.IpcMainInvokeEvent, options: unknown) => {
    const multiple = typeof options === "object" && options !== null &&
      "multiple" in options && options.multiple === true;
    if (!b.trustedInvoke(event) || pickFolderInFlight) return multiple ? [] : null;
    pickFolderInFlight = true;
    try {
      let defaultPath: string | undefined;
      if (typeof options === "object" && options !== null && !Array.isArray(options)) {
        const initial = (options as Record<string, unknown>)["initialPath"];
        if (typeof initial === "string" && initial.trim().length > 0) {
          try {
            const expanded = b.lazy().validateAbsoluteLocalPath(
              b.lazy().expandHomePath(b.lazy().validateTargetPath(initial), homedir()),
              process.platform,
            );
            if (existsSync(expanded)) defaultPath = expanded;
            else if (existsSync(dirname(expanded))) defaultPath = dirname(expanded);
          } catch {
            defaultPath = undefined;
          }
        }
      }
      const owner = BrowserWindow.fromWebContents(event.sender) ?? b.mainWindow();
      const dialogOptions: Electron.OpenDialogOptions = {
        properties: multiple ? ["openDirectory", "createDirectory", "multiSelections"] : ["openDirectory", "createDirectory"],
        ...(defaultPath !== undefined ? { defaultPath } : {}),
      };
      const result = await (owner && !owner.isDestroyed()
        ? dialog.showOpenDialog(owner, dialogOptions)
        : dialog.showOpenDialog(dialogOptions));
      if (multiple) return result.canceled ? [] : result.filePaths;
      return result.canceled ? null : (result.filePaths[0] ?? null);
    } finally {
      pickFolderInFlight = false;
    }
  };

  const startFileDrag = async (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) return false;
    const sender = event.sender;
    const frame = sender.mainFrame;
    const rawPath =
      typeof payload === "string"
        ? payload
        : typeof payload === "object" && payload !== null && !Array.isArray(payload)
          ? (payload as Record<string, unknown>)["path"]
          : undefined;
    const { executeFileDrag, FALLBACK_DRAG_ICON_DATA_URL } = b.lazy();
    return executeFileDrag(rawPath, {
      platform: process.platform,
      getFileIcon: (filePath) => app.getFileIcon(filePath, { size: "normal" }),
      fallbackIcon: () => nativeImage.createFromDataURL(FALLBACK_DRAG_ICON_DATA_URL),
      isSenderStillValid: () => {
        try {
          return !sender.isDestroyed() && sender.mainFrame === frame && b.trustedInvoke(event);
        } catch {
          return false;
        }
      },
      startDrag: (item) => sender.startDrag(item),
    });
  };

  const setPowerSaveBlock = (event: Electron.IpcMainInvokeEvent, payload: unknown) => {
    if (!b.trustedInvoke(event)) return;
    if (typeof payload !== "object" || payload === null || Array.isArray(payload)) return;
    const record = payload as Record<string, unknown>;
    const key = validatePowerSaveKey(record["key"]);
    if (key === null) return;
    const mode = record["mode"];
    if (mode !== null && !isPowerSaveBlockMode(mode)) return;
    trackRendererLifecycle(event.sender);
    b.powerGuard().set(key, mode, event.sender.id);
  };

  const shouldRevealExisting = (win: Electron.BrowserWindow | undefined): win is Electron.BrowserWindow =>
    win !== undefined && !win.isDestroyed() && (win.isVisible() || win.isMinimized() || b.isHiddenBackgroundWindow?.(win) === true);

  /** A thread or settings link for the main window's page; queued until that page listens (a cold start included). */
  function deliverDeepLink(link: DesktopRendererDeepLink): void {
    const existingWin = b.mainWindow();
    const win = existingWin ?? (b.subsystemsInstalled() ? b.createWindow() : undefined);
    // Only reveal an already-created window that has painted (or a hidden background window); a fresh cold-start window reveals on ready-to-show.
    if (shouldRevealExisting(existingWin)) b.reveal(existingWin);
    if (win !== undefined && !win.isDestroyed() && b.isAppUrl(win.webContents.getURL()) && deepLinkReadyContents.has(win.webContents)) {
      win.webContents.send(IPC_CHANNELS.DEEP_LINK, link);
      return;
    }
    if (pendingDeepLinks.length >= MAX_QUEUED_EVENTS) pendingDeepLinks.shift();
    pendingDeepLinks.push(link);
  }

  function deliverOpenFile(rawPath: string): boolean {
    const validPath = validateOpenFilePath(rawPath, process.platform);
    if (validPath === null) return false;
    const existingWin = b.mainWindow();
    const win = existingWin ?? (b.subsystemsInstalled() ? b.createWindow() : undefined);
    if (shouldRevealExisting(existingWin)) b.reveal(existingWin);
    if (win !== undefined && !win.isDestroyed() && b.isAppUrl(win.webContents.getURL()) && openFileReadyContents.has(win.webContents)) {
      win.webContents.send(IPC_CHANNELS.OPEN_FILE, validPath);
      return true;
    }
    if (pendingOpenFiles.length >= MAX_QUEUED_EVENTS) pendingOpenFiles.shift();
    pendingOpenFiles.push(validPath);
    return true;
  }

  /** v1 DesktopClerk resumeProviderAuth pattern: a link to the app's own origin opens in the main window. */
  function openAppLink(url: string | undefined): boolean {
    if (url === undefined || !b.isAppUrl(url)) return false;
    // Part 4-2 2.9c: an accepted app link is never shown behind a page in HTML fullscreen.
    b.exitFullscreen(b.mainWindow());
    const win = b.mainWindow();
    if (win === undefined || !b.windowLoader().isLoaded(win)) {
      b.windowLoader().setPendingUrl(url);
      if (win === undefined && b.subsystemsInstalled()) b.createWindow();
      return true;
    }
    void win.loadURL(url).catch(() => undefined);
    b.reveal(win);
    return true;
  }

  function openIncomingUrl(url: string | undefined): boolean {
    // Part 4-2 2.9c: every GOAT link leaves HTML fullscreen first, goat:// too (GOAT 1's, which this app never takes);
    // the popout dock path (closeThreadPopout) delivers its link without it.
    if (isGoatDeepLinkSchemeUrl(url)) b.exitFullscreen(b.mainWindow());
    const classified = classifyIncomingDeepLink(url, b.applicationUrl);
    // #5665: every received link is logged (scheme, host and decision only), so "nothing happened" can be diagnosed.
    const line = describeIncomingDeepLink(url, classified, b.applicationUrl);
    if (line !== null) b.log(line);
    if (classified === null) return false;
    if (classified.kind === "focus") {
      const win = b.mainWindow();
      if (win && !win.isDestroyed()) b.revealReturn(win);
      else if (b.subsystemsInstalled()) b.createWindow();
      return true;
    }
    if (classified.kind === "thread") {
      // P15: a link to a thread that is popped out brings its popout forward.
      const openKey =
        classified.machineId === undefined ? classified.threadId : b.lazy().threadOpenKey({ threadId: classified.threadId, machineId: classified.machineId });
      if (threadPopouts?.focusThread(openKey, b.exitFullscreen) === true) return true;
      deliverDeepLink(classified);
      return true;
    }
    if (classified.kind === "settings") {
      // #5621: Settings opens in the main window's page, also when the link started the app.
      deliverDeepLink(classified);
      return true;
    }
    if (classified.kind === "oauth_callback") {
      const act = authFlowActivation?.consumeActivation();
      if (!act?.active || !b.subsystemsInstalled()) { b.log("oauth refused: missing_user_activation"); return false; }
      const win = b.mainWindow();
      const live = win !== undefined && !win.isDestroyed() && !win.webContents.isDestroyed() && b.windowLoader().isLoaded(win);
      const gate = b.lazy().evaluateAuthCallbackGate({
        callbackUrl: classified.url,
        applicationUrl: b.applicationUrl,
        senderFrameUrl: live ? win.webContents.mainFrame?.url : act.armedSenderUrl,
        isMainFrame: true,
        hasUserActivation: act.active,
      });
      if (!gate.allowed) { b.log(`oauth refused: ${gate.reason}`); return false; }
      const targetUrl = buildOAuthCallbackAppUrl(classified, b.applicationUrl);
      return targetUrl !== null && openAppLink(targetUrl);
    }
    return false;
  }

  /**
   * Builds the lazily loaded subsystems in the order main.ts built them at load before SB-02. Runs once, in whenReady,
   * before the tray, the menu and the first window: the updater, snapshot, passkey and browser installers register their
   * IPC handlers here, so they exist before any renderer can call them.
   */

  // The dock/taskbar badge and the N-2 main-process notification service (retained OS notifications, dismissed across
  // devices, clicks replayed after a reload).
  const installNotificationIpc = (ipcMain: IpcMain) => {
    ipcMain.handle(IPC_CHANNELS.SET_NOTIFICATION_BADGE, (event, badge) => setNotificationBadge(event, badge));
    // The service loads in its own chunk (the boot chunk has a byte budget); the handlers wait for it.
    const listeners = new Map<string, (event: never, payload?: unknown) => unknown>();
    const collect: NotificationIpcMain = { handle: (channel, l) => listeners.set(channel, l), on: (channel, l) => listeners.set(channel, l) };
    const loaded = import("./notifications/desktopNotificationIpc.ts").then(({ installDesktopNotificationIpc, electronNotificationOptions }) =>
      installDesktopNotificationIpc(collect, {
        platform: process.platform,
        trusted: (event) => b.trustedInvoke(event),
        create: (r) => new Notification(electronNotificationOptions(r, process.platform, b.notificationIcon)),
        liveAppWindows: () => b.liveAppWindows(),
        isAppUrl: (url) => b.isAppUrl(url),
        reveal: (win) => b.reveal(win),
        focusThreadWindow: (threadId) => threadPopouts?.focusThread(threadId) ?? false,
        log: (line) => b.log(line),
        supported: () => Notification.isSupported(),
        appUserModelId: b.appUserModelId,
        openExternal: (url) => shell.openExternal(url),
        macAddon: { isPackaged: app.isPackaged, resourcesPath: process.resourcesPath },
      }),
    );
    for (const channel of [IPC_CHANNELS.NOTIFICATION_SHOW, IPC_CHANNELS.NOTIFICATION_CLOSE, IPC_CHANNELS.NOTIFICATION_DISMISS, IPC_CHANNELS.NOTIFICATION_STATUS, IPC_CHANNELS.OPEN_NOTIFICATION_SETTINGS]) {
      ipcMain.handle(channel, async (event, payload) => {
        if (!b.trustedInvoke(event)) return undefined;
        await loaded;
        return listeners.get(channel)?.(event as never, payload);
      });
    }
    ipcMain.on(IPC_CHANNELS.NOTIFICATION_CLICK_READY, (event) => {
      if (!b.trustedInvoke(event)) return;
      void loaded.then(() => listeners.get(IPC_CHANNELS.NOTIFICATION_CLICK_READY)?.(event as never));
    });
    return loaded;
  };

  const installStageModeTilingIpc = (ipcMain: IpcMain) => {
    let controller: ReturnType<Subsystems["createStageModeTilingController"]> | null = null;
    const ensureController = () => {
      if (!b.subsystemsInstalled()) return null;
      if (controller === null) {
        controller = b.lazy().createStageModeTilingController({
          getWorkAreaForBounds: (bounds) => screen.getDisplayMatching(bounds).workArea,
          getAllWorkAreas: () => screen.getAllDisplays().map((d) => d.workArea),
        });
      }
      return controller;
    };
    ipcMain.handle(IPC_CHANNELS.STAGE_MODE_TILE, (event, payload) => {
      if (!b.trustedInvoke(event)) return { active: false, preset: null, applied: false, reason: "no_window" as const };
      const ctrl = ensureController();
      if (!ctrl) return { active: false, preset: null, applied: false, reason: "no_window" as const };
      const parsed = b.lazy().parseStageModeTilingRequest(payload);
      if (!parsed) return { active: false, preset: null, applied: false, reason: "invalid_preset" as const };
      const win = BrowserWindow.fromWebContents(event.sender);
      return ctrl.apply(win, parsed.preset);
    });
    ipcMain.handle(IPC_CHANNELS.STAGE_MODE_GET_STATE, (event) => {
      if (!b.trustedInvoke(event)) return { active: false, preset: null, applied: false, reason: "no_window" as const };
      const ctrl = ensureController();
      if (!ctrl) return { active: false, preset: null, applied: false, reason: "no_window" as const };
      const win = BrowserWindow.fromWebContents(event.sender);
      return ctrl.getState(win);
    });
  };

  const installWindowIpc = (ipcMain: Electron.IpcMain): void => {
    installNotificationIpc(ipcMain);
    installStageModeTilingIpc(ipcMain);
    installThreadPopoutIpc(ipcMain);
  };

  return {
    setSecretCapture,
    voiceStealthClipboardWrite,
    installWindowIpc,
    openThreadPopout,
    closeThreadPopout,
    isThreadPopout: (win: Electron.BrowserWindow) => threadPopouts?.isPopout(win) ?? false,
    threadPopoutWindows: (): Electron.BrowserWindow[] => threadPopouts?.windows() ?? [],
    closeThreadPopouts: () => threadPopouts?.closeAll(),
    keepOnTop: { state: () => threadPopouts?.keepOnTop.state() ?? { checked: false, enabled: false }, toggle: () => threadPopouts?.keepOnTop.toggle() },
    threadPopoutsMainWindowChanged: () => threadPopouts?.mainWindowChanged(),
    /** The app window in front, a thread popout or else the main window: the View menu's reload, devtools and zoom act on it. */
    frontAppWindow: (): Electron.BrowserWindow | undefined => {
      const focused = BrowserWindow.getFocusedWindow();
      return focused !== null && !focused.isDestroyed() && threadPopouts?.isPopout(focused) === true ? focused : b.mainWindow();
    },
    onUiStrings,
    onPermissionDockReady,
    onPromptReady,
    createLocalFileUrl,
    respondPermission,
    listPermissions,
    revealWindowIpc,
    setNotificationBadge,
    onDeepLinkReady,
    onOpenFileReady,
    getAvailableEditors,
    openExternalIpc,
    openInEditor,
    revealInFinderIpc,
    pickFolder,
    startFileDrag,
    setPowerSaveBlock,
    livePermissionDockContents,
    livePromptContents,
    deliverDeepLink,
    deliverOpenFile,
    openIncomingUrl,
    openAppLink,
    queueOpenFileBeforeReady(rawPath: string) {
      const validPath = validateOpenFilePath(rawPath, process.platform);
      if (validPath === null) return false;
      if (pendingOpenFiles.length >= MAX_QUEUED_EVENTS) pendingOpenFiles.shift();
      pendingOpenFiles.push(validPath);
      return true;
    },
    maxQueuedEvents: MAX_QUEUED_EVENTS,
  };
}
