import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { homedir, hostname } from "node:os";
import { join } from "node:path";
import {
  app,
  BrowserWindow,
  clipboard,
  ClipboardItem,
  dialog,
  globalShortcut,
  ipcMain,
  nativeImage,
  powerMonitor,
  session,
  shell,
  systemPreferences,
  webContents,
} from "electron";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import {
  PREVIEW_PERMISSION_REQUEST_CHANNEL,
  PREVIEW_PERMISSION_SETTLED_CHANNEL,
  PREVIEW_PROMPT_REQUEST_CHANNEL,
  PREVIEW_PROMPT_SETTLED_CHANNEL,
} from "./preview/channels.ts";
import type { InstallChoice } from "./updates/DesktopUpdates.ts";
import { createBackgroundThrottlingController } from "./window/backgroundThrottling.ts";

type Subsystems = typeof import("./mainSubsystems.ts");
type BackgroundThrottling = ReturnType<typeof createBackgroundThrottlingController>;
type PreviewManager = ReturnType<Subsystems["createPreviewManager"]>;

export interface DesktopSubsystemInstallDeps {
  readonly log: (line: string) => void;
  readonly backgroundThrottling: BackgroundThrottling;
  readonly hostEnv: NodeJS.ProcessEnv;
  readonly powerGuard: DesktopPowerGuard;
  readonly supervisor: HostSupervisor;
  readonly mainWindow: () => BrowserWindow | undefined;
  readonly getPromptBridge: () => ReturnType<Subsystems["createBrowserPromptBridge"]>;
  readonly getBrowserSessions: () => { partitionOfSession(session: unknown): string | undefined; listPartitions(): readonly string[] } | undefined;
  readonly getBrowserDownloads: () => ReturnType<Subsystems["createBrowserDownloadManager"]> | undefined;
  readonly syncTrayComputerUseFromSafety: (() => void) | undefined;
  readonly isDevChannel: boolean;
  readonly channel: { readonly bundleId: string; readonly updateFeedBaseUrl: string | null };
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  readonly liveAppWindows: () => BrowserWindow[];
  readonly isAppUrl: (url: string | undefined) => boolean;
  readonly activateTrayWindow: () => void;
  readonly checkMacAccessibilityAccess: () => boolean;
  readonly livePermissionDockContents: () => Electron.WebContents[];
  readonly livePromptContents: () => Electron.WebContents[];
}

export function buildEarlyDesktopSubsystems(m: Subsystems, deps: DesktopSubsystemInstallDeps) {
  const {
    connectRelayWebSocket,
    createCuaSafetyBridge,
    createExternalLauncher,
    createHostRunningWorkAdapter,
    createPreviewManager,
    createScreenRelay,
    DesktopShellEnvironment,
    MacPasskeyExecutor,
    normalizeScreenRecordingAccessStatus,
    packagedGuideAvailable,
    PasskeyBridgeServer,
    readMacActiveWindowContext,
  } = m;
  const {
    log,
    backgroundThrottling,
    hostEnv,
    powerGuard,
    supervisor,
    mainWindow,
    getPromptBridge,
    getBrowserSessions,
    getBrowserDownloads,
    syncTrayComputerUseFromSafety,
    isDevChannel: IS_DEV_CHANNEL,
    channel: CHANNEL,
    trustedInvoke,
    liveAppWindows,
    isAppUrl,
    activateTrayWindow,
    checkMacAccessibilityAccess,
  } = deps;
  const previewManager = createPreviewManager(
    {
      fromId: (id) => webContents.fromId(id),
      platform: process.platform,
      now: () => Date.now(),
      setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
      clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
      log,
      imageFromBuffer: (buffer) => nativeImage.createFromBuffer(Buffer.from(buffer)),
    },
    {
      backgroundThrottling,
      onGuestPromptReset: (webContentsId) => getPromptBridge().cancelForWebContents(webContentsId),
      // Browser 4.1: agent profile tabs read their guest's partition back; download waits read the agent tab's records.
      browserPartitions: {
        partitionOf: (guestSession) => getBrowserSessions()?.partitionOfSession(guestSession),
        has: (partition) => getBrowserSessions()?.listPartitions().includes(partition) === true,
      },
      downloads: () => getBrowserDownloads()?.listDownloads() ?? [],
      onPersonDialog: ({ webContentsId, tabId, dialog: info, answer }) => {
        if (info.type === "prompt") {
          // B-P0-2: Route user-owned window.prompt() to the renderer input dialog bridge;
          // fails closed ({ accept: false }) when cancelled or when no renderer prompt listener is active.
          void getPromptBridge()
            .requestPrompt({
              webContentsId,
              ...(tabId !== undefined ? { tabId } : {}),
              origin: info.origin,
              message: info.message,
              defaultPromptText: info.defaultPromptText,
            })
            .then((res) => answer(res.accepted ? { accept: true, promptText: res.value ?? "" } : { accept: false }))
            .catch(() => answer({ accept: false }));
          return;
        }
        const win = mainWindow();
        const parent = win && !win.isDestroyed() ? win : undefined;
        const isConfirm = info.type === "confirm" || info.type === "beforeunload";
        const buttons = isConfirm ? [desktopText("ok"), desktopText("cancel")] : [desktopText("ok")];
        const opts = {
          type: (isConfirm ? "question" : "info") as "question" | "info",
          buttons,
          defaultId: 0,
          cancelId: isConfirm ? 1 : 0,
          message: info.origin || desktopText("hudBrowser"),
          ...(info.message ? { detail: info.message } : {}),
        };
        void (parent ? dialog.showMessageBox(parent, opts) : dialog.showMessageBox(opts))
          .then((res) => answer({ accept: res.response === 0, promptText: info.defaultPromptText }))
          .catch(() => answer({ accept: false }));
      },
      // Screenshots: <userData>/browser-artifacts.
      artifacts: {
        directory: join(app.getPath("userData"), "browser-artifacts"),
        makeDirectory: async (directory) => {
          await mkdir(directory, { recursive: true });
        },
        // Recordings pass flag "wx" (v1 Manager.ts:3157): an existing file is never replaced.
        writeFile: (filePath, data, options) => writeFile(filePath, data, options?.flag === undefined ? undefined : { flag: options.flag }),
        randomUUID: () => randomUUID(),
        showItemInFolder: (filePath) => shell.showItemInFolder(filePath),
        loadImage: (filePath) => nativeImage.createFromPath(filePath),
        // v1 Manager.ts:3200-3204.
        writeClipboardPng: (png) =>
          clipboard.write([new ClipboardItem({ "image/png": new Blob([png as Uint8Array<ArrayBuffer>], { type: "image/png" }) })]),
      },
    },
  );
  // Lane P3-S: the desktop half of the host's tab relay (screen/ScreenRelay.ts). Main attaches to the host with the relay
  // credential from host.json and serves screen cells' tab requests through the automation port above.
  const screenRelay = createScreenRelay({
    guide: { showPermissionGuide: m.showPermissionGuide, closePermissionGuide: m.closePermissionGuide },
    permissionGuideAvailable: packagedGuideAvailable(process.platform, app.isPackaged),
    automation: previewManager.automation,
    connect: connectRelayWebSocket,
    machine: hostname(),
    log,
  });
  const shellEnvironment = new DesktopShellEnvironment(process.env, {
    platform: process.platform,
    homeDirectory: homedir(),
    cacheFile: join(app.getPath("userData"), "shell-environment-cache.json"),
    log,
  });
  const externalLauncher = createExternalLauncher({
    platform: process.platform,
    getEnv: () => hostEnv,
    homeDirectory: homedir(),
    showItemInFolder: (filePath) => shell.showItemInFolder(filePath),
    openPath: (filePath) => shell.openPath(filePath),
  });
  const cuaSafetyBridge = createCuaSafetyBridge({
    powerMonitor,
    globalShortcut,
    powerGuard,
    attachPowerMonitor: false,
    platform: process.platform,
    env: process.env,
    onActivityChange: () => syncTrayComputerUseFromSafety?.(),
    onEscapeCapabilityChange: () => syncTrayComputerUseFromSafety?.(),
    log,
  });
  const passkeyExecutor = new MacPasskeyExecutor({
    platform: process.platform,
    packaged: app.isPackaged,
    execPath: process.execPath,
    resourcesPath: process.resourcesPath,
    env: process.env,
    log,
  });
  const passkeyBridgeServer = new PasskeyBridgeServer({
    executor: passkeyExecutor,
    ...(process.platform === "darwin" ? { runtimeDir: join(app.getPath("userData"), "pk") } : {}),
    log,
  });
  const runningWorkAdapterRef = createHostRunningWorkAdapter({ source: supervisor });
  const appUpdateTargets = () => liveAppWindows()
    .filter((win) => isAppUrl(win.webContents.getURL()))
    .map((win) => win.webContents);
  const updater = {
    rendererRestart: {
      prepare: async () => (await import("./updates/updateRendererDrafts.ts")).prepareRendererRestart(appUpdateTargets()),
      cancel: async () => (await import("./updates/updateRendererDrafts.ts")).cancelRendererRestart(appUpdateTargets()),
    },
    appVersion: app.getVersion(),
    isPackaged: app.isPackaged,
    isDevChannel: IS_DEV_CHANNEL,
    bundleId: CHANNEL.bundleId,
    packagedFeedBaseUrl: CHANNEL.updateFeedBaseUrl,
    userDataDir: app.getPath("userData"),
    execPath: process.execPath,
    appPath: app.getAppPath(),
    resourcesPath: process.resourcesPath,
    platform: process.platform,
    arch: process.arch,
    runningUnderARM64Translation: app.runningUnderARM64Translation,
    env: process.env,
    runningWork: runningWorkAdapterRef,
    // An automatic update quits only after this computer has been idle a while (updatePresence.ts).
    presence: { awaySeconds: () => powerMonitor.getSystemIdleTime() },
    ipcMain,
    isTrustedInvoke: trustedInvoke,
    getBroadcastTargets: appUpdateTargets,
    askInstall: async (): Promise<InstallChoice> => {
      const win = mainWindow();
      const options: Electron.MessageBoxOptions = {
        type: "question",
        message: desktopText("installUpdatePrompt"),
        detail:
          desktopText("installUpdateDetail"),
        buttons: [desktopText("restartNow"), desktopText("installAfterWork"), desktopText("later")],
        defaultId: 1,
        cancelId: 2,
      };
      const { response } = await (win && !win.isDestroyed()
        ? dialog.showMessageBox(win, options)
        : dialog.showMessageBox(options));
      return response === 0 ? "now" : response === 1 ? "when-work-finishes" : "later";
    },
    openVerifiedArtifact: (filePath: string) => shell.openPath(filePath),
    openUpdateLog: async (logPath: string) => {
      shell.showItemInFolder(logPath);
      return true;
    },
    hasLiveWindow: () => liveAppWindows().some((win) => isAppUrl(win.webContents.getURL())),
    forceQuitAndRelaunch: () => {
      if (process.platform === "darwin" && app.isPackaged) {
        app.relaunch();
      } else if (process.platform !== "win32") {
        app.relaunch();
      }
      app.exit(0);
    },
    quitApp: () => app.quit(),
    // Windows & Unix: wait for the host this app started (or owns inside the app bundle).
    hostProcessId: () => (supervisor.state.mode === "owned" ? supervisor.state.pid : null),
    hostHandoff: {
      currentPid: () => supervisor.state.phase === "ready" ? supervisor.state.pid : null,
      compatible: async (stagedPath: string, targetVersion: string, expectedPid: number) => {
        const dataDir = hostEnv.GOAT2_DATA_DIR;
        if (!dataDir) return null;
        const { compatibleHostForStagedApp } = await import("./updates/stagedHostCompatibility.ts");
        return compatibleHostForStagedApp({ stagedPath, platform: process.platform, dataDir, expectedPid, targetVersion });
      },
      release: (identity: { pid: number; instance: string }) => supervisor.releaseForUpdate(identity),
      stopIfIdle: async (version: string) => {
        if (supervisor.state.mode === "owned") return supervisor.stopOwnedIfIdleForUpdate(version);
        if (supervisor.state.mode === "attached") return (await supervisor.attachedWorkStatus())?.busyThreads === 0;
        return supervisor.state.phase === "stopped";
      },
    },
    log,
  };
  const snapshot = {
    ipcMain,
    isTrustedInvoke: trustedInvoke,
    globalShortcut,
    settingsFilePath: join(app.getPath("userData"), "snapshot-settings.json"),
    getBroadcastTargets: () =>
      liveAppWindows()
        .filter((win) => isAppUrl(win.webContents.getURL()))
        .map((win) => win.webContents),
    revealMainWindow: () => activateTrayWindow(),
    checkAccessibilityAccess: checkMacAccessibilityAccess,
    readActiveWindowContext: ({ includeAccessibility }: { readonly includeAccessibility: boolean }) =>
      readMacActiveWindowContext(
        { includeAccessibility },
        {
          platform: process.platform,
          selfProcessId: process.pid,
          checkAccessibilityAccess: checkMacAccessibilityAccess,
        },
      ),
    log,
    deps: {
      platform: process.platform,
      checkScreenRecordingAccess: () =>
        normalizeScreenRecordingAccessStatus(systemPreferences.getMediaAccessStatus("screen")),
    },
  };
  const passkey = {
    ipcMain,
    bridge: passkeyBridgeServer,
    isTrustedInvoke: trustedInvoke,
    getBroadcastTargets: () =>
      liveAppWindows()
        .filter((win) => isAppUrl(win.webContents.getURL()))
        .map((win) => win.webContents),
    log,
  };
  return {
    previewManager,
    screenRelay,
    shellEnvironment,
    externalLauncher,
    cuaSafetyBridge,
    passkeyBridgeServer,
    runningWorkAdapter: runningWorkAdapterRef,
    updater,
    snapshot,
    passkey,
  };
}

export function buildLateDesktopSubsystems(
  m: Subsystems,
  deps: DesktopSubsystemInstallDeps,
  previewManager: PreviewManager,
) {
  const {
    applyGlobalBrowserUserAgent,
    createBrowserDownloadManager,
    createBrowserPermissionDockBridge,
    createBrowserPromptBridge,
    createBrowserSessionManager,
    createLocalPreviewProtocol,
    installBrowserClientHints,
    installBrowserPermissions,
  } = m;
  const {
    log,
    liveAppWindows,
    isAppUrl,
    trustedInvoke,
    livePermissionDockContents,
    livePromptContents,
  } = deps;
  const localPreviewProtocol = createLocalPreviewProtocol();
  const permissionDock = createBrowserPermissionDockBridge({
    hasDockListener: () => livePermissionDockContents().length > 0,
    onRequest: (request) => {
      for (const contents of livePermissionDockContents()) {
        contents.send(PREVIEW_PERMISSION_REQUEST_CHANNEL, request);
      }
    },
    onSettled: (event) => {
      for (const contents of livePermissionDockContents()) {
        contents.send(PREVIEW_PERMISSION_SETTLED_CHANNEL, event);
      }
    },
  });
  const promptBridge = createBrowserPromptBridge({
    hasPromptListener: () => livePromptContents().length > 0,
    onRequest: (request) => {
      for (const contents of livePromptContents()) {
        contents.send(PREVIEW_PROMPT_REQUEST_CHANNEL, request);
      }
    },
    onSettled: (event) => {
      for (const contents of livePromptContents()) {
        contents.send(PREVIEW_PROMPT_SETTLED_CHANNEL, event);
      }
    },
  });
  // BD-205: Person-owned tabs keep Electron's native Save dialog; agent/background tabs save headlessly
  // to a sanitized unique path without deadlocking on an OS Save sheet.
  const browserDownloads = createBrowserDownloadManager({
    log,
    isAgentOrBackground: (wc) => previewManager.isAgentOrBackgroundWebContents(wc.id),
    getDownloadsDir: () => app.getPath("downloads"),
  });
  const browserSessions = createBrowserSessionManager<Electron.Session>({
    fromPartition: (partition) => session.fromPartition(partition),
    platform: process.platform,
    showMessageBox: (options, parentWindow) =>
      parentWindow instanceof BrowserWindow && !parentWindow.isDestroyed()
        ? dialog.showMessageBox(parentWindow, options)
        : dialog.showMessageBox(options),
    showErrorBox: (title, content) => dialog.showErrorBox(title, content),
    getHostWindow: (contents) => {
      const wc = contents as Electron.WebContents;
      if (wc.isDestroyed()) return undefined;
      const host = wc.hostWebContents ?? wc;
      if (host.isDestroyed()) return undefined;
      return BrowserWindow.fromWebContents(host) ?? undefined;
    },
    onSessionCreated: (browserSession) => {
      localPreviewProtocol.installOnSession(browserSession.protocol);
      const permissions = installBrowserPermissions(browserSession, {
        platform: process.platform,
        promptPermission: permissionDock.promptPermission,
        getMediaAccessStatus: (device) => systemPreferences.getMediaAccessStatus(device),
        askForMediaAccess: (device) => systemPreferences.askForMediaAccess(device),
        showMediaBlocked: async (requester, message, detail) => {
          const owner = BrowserWindow.fromWebContents(requester.hostWebContents ?? requester);
          const options = { type: "info" as const, buttons: [desktopText("ok")], message, detail };
          await (owner ? dialog.showMessageBox(owner, options) : dialog.showMessageBox(options));
        },
      });
      // BD-202: strip app & Electron/ tokens globally (incl. Workers) while keeping Google Sign-In exception.
      applyGlobalBrowserUserAgent({ app, defaultSession: session.defaultSession, chromeVersion: process.versions.chrome });
      // v1 BrowserSession.ts:845-870: client hints on page loads (Electron sends them on subresources only).
      installBrowserClientHints(browserSession);
      browserDownloads.installOnSession(browserSession);
      return { clearOriginDecisions: () => permissions.clearOriginDecisions() };
    },
    log,
  });
  // Lane P3-B / W2-H: the built-in browser's handlers answer only the manager's window, in its top frame, on the app's
  // origin (preview/ipc.ts); its state, open-link, and download events go to the app's own pages.
  const previewIpc = {
    ipcMain,
    manager: previewManager,
    sessions: browserSessions,
    downloads: browserDownloads,
    prompts: promptBridge,
    isTrustedAppFrame: trustedInvoke,
    log,
  };
  const forwardEvents: Parameters<Subsystems["installPreviewEventForwarding"]>[1] = (channel, ...args) => {
    for (const win of liveAppWindows()) {
      if (isAppUrl(win.webContents.getURL())) win.webContents.send(channel, ...args);
    }
  };
  const forwardExtras = { downloads: browserDownloads };
  return {
    localPreviewProtocol,
    permissionDock,
    promptBridge,
    browserDownloads,
    browserSessions,
    previewIpc,
    forwardEvents,
    forwardExtras,
  };
}

