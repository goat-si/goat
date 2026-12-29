import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { desktopHome } from "./app/desktopChannel.ts";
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
  MessageChannelMain,
  nativeImage,
  net,
  powerMonitor,
  screen,
  session,
  shell,
  systemPreferences,
  webContents,
} from "electron";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import { guardBackgroundPointer, isBackgroundWindow } from "./preview/backgroundPointerGuard.ts";
import {
  PREVIEW_AGENT_TAB_READY_CHANNEL,
  PREVIEW_PERMISSION_REQUEST_CHANNEL,
  PREVIEW_PERMISSION_SETTLED_CHANNEL,
  PREVIEW_PROMPT_REQUEST_CHANNEL,
  PREVIEW_PROMPT_SETTLED_CHANNEL,
} from "./preview/channels.ts";
import { registerAppWindowPermissionsInstaller } from "./security/appWindowPermissions.ts";
import type { DocViewerContentsLike, DocViewerSessionLike } from "./security/docViewerIsolation.ts";
import { performForceQuitAndRelaunch } from "./updates/forceQuitRelaunch.ts";
import { registerUpdateReadinessSources } from "./updates/updateReadinessGate.ts";
import { isPermissionGuideOpen } from "./permissions/showPermissionGuide.ts";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { createWindowPrivateBytesReader } from "./runtime/lowMemoryWatchdog.ts";
import type { InstallChoice, InstallQuestion } from "./updates/desktopUpdatesHelpers.ts";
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
  readonly createHiddenWindow: () => BrowserWindow | null;
  readonly isSubsystemsInstalled: () => boolean;
  readonly applicationUrl: string;
  readonly isDevelopment: boolean;
  readonly activateTrayWindow: () => void;
  readonly checkMacAccessibilityAccess: () => boolean;
  readonly livePermissionDockContents: () => Electron.WebContents[];
  readonly livePromptContents: () => Electron.WebContents[];
  readonly reclaimRenderersOnPressure: (severity: "warning" | "critical") => Promise<number>;
  readonly getAvailableEditors: () => Promise<unknown>;
  readonly dataDir: string;
  /** The managed popups' preload (preview/popupPreload.cts), beside the guests' own. */
  readonly popupPreload: string;
}

/** Whether the window that holds this guest (or this popup's own window) is behind another one. */
const guestWindowInBackground = (contents: Electron.WebContents): boolean =>
  isBackgroundWindow(BrowserWindow.fromWebContents(contents.hostWebContents ?? contents));

export function buildEarlyDesktopSubsystems(m: Subsystems, deps: DesktopSubsystemInstallDeps) {
  const {
    connectRelayWebSocket,
    createAgentTabHost,
    createCuaSafetyBridge,
    withAutoStage,
    createExternalLauncher,
    createHostRunningWorkAdapter,
    createPreviewManager,
    createScreenRelay,
    createUpdateFetch,
    DesktopShellEnvironment,
    isRetryableDevelopmentRendererLoadFailure,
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
  registerAppWindowPermissionsInstaller((targetSession, options) =>
    m.installAppWindowPermissions(targetSession, { isAppUrl: options?.isAppUrl ?? isAppUrl }),
  );
  let screenRelayRef: ReturnType<Subsystems["createScreenRelay"]> | undefined;
  const agentTabHost = createAgentTabHost({
    liveAppWindows,
    isAppUrl,
    createHiddenWindow: deps.createHiddenWindow,
    isSubsystemsInstalled: deps.isSubsystemsInstalled,
    isRetryableLoadFailure: ({ errorCode, validatedUrl, isMainFrame }) =>
      deps.isDevelopment &&
      isRetryableDevelopmentRendererLoadFailure({
        applicationUrl: deps.applicationUrl,
        errorCode,
        isMainFrame,
        validatedUrl,
      }),
    acquireUnthrottleHold: (reason) => backgroundThrottling.acquire(reason),
    onAvailabilityChange: (available) => screenRelayRef?.setTabHostAvailable(available),
    log,
  });
  const trackedAgentTabContents = new WeakSet<Electron.WebContents>();
  ipcMain.on(PREVIEW_AGENT_TAB_READY_CHANNEL, (event, payload: unknown) => {
    if (!trustedInvoke(event)) return;
    const active =
      typeof payload === "object" &&
      payload !== null &&
      !Array.isArray(payload) &&
      (payload as Record<string, unknown>)["active"] === true;
    const sender = event.sender;
    if (!trackedAgentTabContents.has(sender)) {
      trackedAgentTabContents.add(sender);
      const gone = () => agentTabHost.onRendererGone(sender);
      sender.on("did-navigate", gone);
      sender.on("render-process-gone", gone);
      sender.once("destroyed", gone);
    }
    agentTabHost.onRendererReady(sender, active);
  });
  // Only a Linux run without Chromium's sandbox has a gate (docs/design/devlog/2026-12-24-linux-desktop-sandbox.md).
  const pageGate = m.createChromiumSandboxPageGate({
    log,
    mainWindow,
    notice: (webContentsId, message) => previewManager.recordPageNotice(webContentsId, message),
  });
  const previewManager = createPreviewManager(
    {
      fromId: (id) => webContents.fromId(id),
      platform: process.platform,
      windowInBackground: guestWindowInBackground,
      now: () => Date.now(),
      setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
      clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
      log,
      imageFromBuffer: (buffer) => nativeImage.createFromBuffer(Buffer.from(buffer)),
    },
    {
      backgroundThrottling,
      popupPreload: deps.popupPreload,
      agentTabHost,
      onGuestPromptReset: (webContentsId) => getPromptBridge().cancelForWebContents(webContentsId),
      onGuestRegistered: (webContentsId) => pageGate?.guestRegistered(webContentsId),
      // Browser 4.1: agent profile tabs read their guest's partition back; download waits read the agent tab's records.
      browserPartitions: {
        partitionOf: (guestSession) => getBrowserSessions()?.partitionOfSession(guestSession),
        has: (partition) => getBrowserSessions()?.listPartitions().includes(partition) === true,
      },
      downloads: () => [...(getBrowserDownloads()?.listDownloads() ?? []), ...(getBrowserDownloads()?.listRefusedDownloads() ?? [])],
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
      // #5783: a person-owned tab's beforeunload. Electron wants the answer before will-prevent-unload returns, so
      // the prompt is synchronous (Electron's documented pattern); Cancel is the default and the Esc answer, so a
      // stray Enter keeps unsaved work.
      onBeforeUnload: () => {
        const win = mainWindow();
        const parent = win && !win.isDestroyed() ? win : undefined;
        const opts = {
          type: "question" as const,
          buttons: [desktopText("beforeUnloadLeave"), desktopText("cancel")],
          defaultId: 1,
          cancelId: 1,
          noLink: true,
          message: desktopText("beforeUnloadTitle"),
          detail: desktopText("beforeUnloadDetail"),
        };
        return (parent ? dialog.showMessageBoxSync(parent, opts) : dialog.showMessageBoxSync(opts)) === 0;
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
    canHostTabs: () => agentTabHost.canHostTabs(),
    automation: previewManager.automation,
    connect: connectRelayWebSocket,
    machine: hostname(),
    log,
  });
  screenRelayRef = screenRelay;
  const shellEnvironment = new DesktopShellEnvironment(process.env, {
    platform: process.platform,
    homeDirectory: desktopHome(process.env, homedir()),
    cacheFile: join(app.getPath("userData"), "shell-environment-cache.json"),
    log,
  });
  const externalLauncher = createExternalLauncher({
    platform: process.platform,
    getEnv: () => hostEnv,
    homeDirectory: desktopHome(process.env, homedir()),
    showItemInFolder: (filePath) => shell.showItemInFolder(filePath),
    openPath: (filePath) => shell.openPath(filePath),
  });
  const cuaSafetyBridge = withAutoStage(createCuaSafetyBridge({
    powerMonitor,
    globalShortcut,
    powerGuard,
    attachPowerMonitor: false,
    platform: process.platform,
    env: process.env,
    onActivityChange: () => syncTrayComputerUseFromSafety?.(),
    onEscapeCapabilityChange: () => syncTrayComputerUseFromSafety?.(),
    log,
  }), {
    platform: process.platform,
    settingsFile: join(app.getPath("userData"), "auto-stage.json"),
    mainWindow,
    workAreaFor: (bounds) => screen.getDisplayMatching(bounds).workArea,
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
    relaunchDataDir: deps.dataDir,
    execPath: process.execPath,
    appPath: app.getAppPath(),
    resourcesPath: process.resourcesPath,
    platform: process.platform,
    arch: process.arch,
    runningUnderARM64Translation: app.runningUnderARM64Translation,
    env: process.env,
    // hostEnv, unlike process.env, also has the proxy variables of the person's login shell.
    fetch: createUpdateFetch({
      request: (options) => net.request(options),
      fromPartition: (partition, options) => session.fromPartition(partition, options),
      env: () => hostEnv,
      ready: () => shellEnvironment.firstAnswer(),
      log,
    }),
    runningWork: runningWorkAdapterRef,
    // An automatic update quits only after this computer has been idle a while (updatePresence.ts).
    presence: { awaySeconds: () => powerMonitor.getSystemIdleTime() },
    updateWindowDate: () => m.openWindowDate(m.readUpdateWindow(deps.dataDir), new Date()),
    ipcMain,
    isTrustedInvoke: trustedInvoke,
    getBroadcastTargets: appUpdateTargets,
    askInstall: async ({ uiOnlyAvailable }: InstallQuestion): Promise<InstallChoice> => {
      const win = mainWindow();
      const choices: ReadonlyArray<readonly [InstallChoice, string]> = [
        ["now", desktopText("updateStopWorkAndRestart")],
        ["when-work-finishes", desktopText("installAfterWork")],
        ...(uiOnlyAvailable ? [["ui-only", desktopText("updateAppOnly")] as const] : []),
        ["later", desktopText("cancel")],
      ];
      const options: Electron.MessageBoxOptions = {
        type: "question",
        message: desktopText("installUpdatePrompt"),
        detail: [desktopText("installUpdateDetail"), ...(uiOnlyAvailable ? [desktopText("updateAppOnlyDetail")] : [])].join("\n\n"),
        buttons: choices.map(([, label]) => label),
        defaultId: 1,
        cancelId: choices.length - 1,
      };
      const { response } = await (win && !win.isDestroyed()
        ? dialog.showMessageBox(win, options)
        : dialog.showMessageBox(options));
      return choices[response]?.[0] ?? "later";
    },
    openVerifiedArtifact: (filePath: string) => shell.openPath(filePath),
    openUpdateLog: async (logPath: string) => {
      shell.showItemInFolder(logPath);
      return true;
    },
    hasLiveWindow: () => liveAppWindows().some((win) => win.isVisible() && isAppUrl(win.webContents.getURL())),
    forceQuitAndRelaunch: () =>
      performForceQuitAndRelaunch({
        platform: process.platform,
        isPackaged: app.isPackaged,
        execPath: process.execPath,
        processId: process.pid,
        env: process.env,
        relaunchLogPath: join(app.getPath("userData"), "updates", "relaunch-helper.log"),
        ...(supervisor.state.mode === "owned"
          ? { stopOwnedHost: () => supervisor.stop().then(() => undefined, () => undefined) }
          : {}),
        relaunchApp: () => app.relaunch(),
        exitApp: (code) => app.exit(code),
        log,
      }),
    quitApp: () => app.quit(),
    quitLimit: m.createUpdateQuitLimit({ exitApp: () => app.exit(0), log }),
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
      stop: (version: string, force: boolean, unattended: boolean) => supervisor.stopForUpdate(version, force, unattended),
      resume: () => supervisor.resumeAfterUpdateStop(),
    },
    hostCore: {
      stale: () => {
        const { mode, stale, replaceQueued } = supervisor.state;
        return mode === "attached" && stale ? { ...stale, replaceQueued } : null;
      },
      restart: (force: boolean) => supervisor.restartStaleHost(force),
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
    agentTabHost,
    pageGate,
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
  pageGate: ReturnType<Subsystems["createChromiumSandboxPageGate"]>,
) {
  const {
    AGENT_DOWNLOADS_DIR_NAME,
    applyGlobalBrowserUserAgent,
    createBrowserDownloadManager,
    createBrowserPermissionDockBridge,
    createBrowserPromptBridge,
    createBrowserSessionManager,
    createLocalPreviewProtocol,
    createDocViewerIsolation,
    installBrowserClientHints,
    installBrowserPermissions,
    installDocViewerIpc,
    resolveAgentDownloadsDir,
  } = m;
  const {
    log,
    liveAppWindows,
    isAppUrl,
    trustedInvoke,
    livePermissionDockContents,
    livePromptContents,
    dataDir,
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
  registerUpdateReadinessSources({
    permissionGuideOpen: isPermissionGuideOpen,
    promptPendingCount: () => promptBridge.listPending().length,
    rendererBlocked: () => liveAppWindows().some((win) => !win.isDestroyed() && !win.webContents.isDestroyed() && win.webContents.isCrashed()),
  });
  // BD-205: Person-owned tabs keep Electron's native Save dialog; agent/background tabs save
  // headlessly into an isolated per-thread host directory (`<dataDir>/agent-downloads/<bucket>`) that
  // matches the Rust host's authorized `upload_roots`, avoiding OS Save sheets and personal ~/Downloads.
  const agentDownloadsBaseDir = join(dataDir, AGENT_DOWNLOADS_DIR_NAME);
  const browserDownloads = createBrowserDownloadManager({
    log,
    isAgentOrBackground: (wc) => previewManager.isAgentOrBackgroundWebContents(wc.id),
    agentDownloadsBaseDir,
    getAgentDownloadsDir: (wc) =>
      resolveAgentDownloadsDir(dataDir, previewManager.agentDownloadThreadId(wc.id)),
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
        isAgentControlledWebContents: previewManager.isAgentControlledWebContents,
        isAgentControlledOrigin: previewManager.isAgentControlledOrigin,
        log,
      });
      // BD-202: strip app & Electron/ tokens globally (incl. Workers) while keeping Google Sign-In exception.
      applyGlobalBrowserUserAgent({ app, defaultSession: session.defaultSession, chromeVersion: process.versions.chrome });
      // v1 BrowserSession.ts:845-870: client hints on page loads (Electron sends them on subresources only).
      installBrowserClientHints(browserSession);
      browserDownloads.installOnSession(browserSession);
      return { clearOriginDecisions: () => permissions.clearOriginDecisions(), ready: pageGate?.guardSession(browserSession) };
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
    onPersonNavigate: () => pageGate?.personNavigated(),
    log,
  };
  const forwardEvents: Parameters<Subsystems["installPreviewEventForwarding"]>[1] = (channel, ...args) => {
    for (const win of liveAppWindows()) {
      if (isAppUrl(win.webContents.getURL())) win.webContents.send(channel, ...args);
    }
  };
  const forwardExtras = { downloads: browserDownloads };
  const rpc = m.createMainMessagePortRpc({
    trustedInvoke,
    createChannel: () => new MessageChannelMain(),
    log,
  });
  const idleHeapReclaim = m.createMainIdleHeapReclaim({
    enabled: m.mainIdleHeapReclaimEnabled(process.env),
    log,
  });
  const desktopMemtrace = m.createDesktopMemtrace({
    enabled: m.desktopMemtraceEnabled(process.env),
    dataDir: deps.dataDir,
  });
  const crashRecorder = m.createDesktopCrashRecorder();
  // Electron's metrics carry private bytes on Windows only: elsewhere main and every app window read their own.
  const windowPrivateBytes = createWindowPrivateBytesReader<Electron.IpcMainEvent>({
    windows: () => liveAppWindows().map(({ webContents: contents }) => ({
      sender: contents,
      pid: contents.getOSProcessId(),
      send: (request) => contents.send(IPC_CHANNELS.RENDERER_MEMORY_PROBE, request),
    })),
    trusted: trustedInvoke,
  });
  const onRendererMemorySample = (event: Electron.IpcMainEvent, payload: unknown): void => windowPrivateBytes.answer(event, payload);
  ipcMain.on(IPC_CHANNELS.RENDERER_MEMORY_SAMPLE, onRendererMemorySample);
  const readOnBattery = (): boolean => {
    try { return typeof powerMonitor.isOnBatteryPower === "function" && powerMonitor.isOnBatteryPower(); } catch { return false; }
  };
  const watchdog = m.createLowMemoryWatchdog({
    enabled: m.lowMemoryWatchdogEnabled(process.env),
    initiallyOnBattery: readOnBattery(),
    readAppMetrics: () => app.getAppMetrics(),
    readPrivateBytes: (report) => Promise.allSettled([
      process.getProcessMemoryInfo().then((memory) => report(process.pid, memory.private * 1024)),
      windowPrivateBytes.read(report),
    ]),
    reclaimMainHeap: (reason) => idleHeapReclaim.reclaimUnderPressure(reason),
    reclaimRenderers: deps.reclaimRenderersOnPressure,
    publishEvent: (event, kind) => {
      desktopMemtrace.recordEvent(`${kind === "trigger" ? "watchdog" : "watchdog-level"}:${event.severity}`, event.reason);
      rpc.publish("memory:watchdog", event);
    },
    log,
  });
  rpc.registerMethod("memory.reclaimNow", () => idleHeapReclaim.reclaimNow("rpc"));
  rpc.registerMethod("memory.reclaimStats", () => idleHeapReclaim.stats());
  rpc.registerMethod("memory.watchdogStatus", () => watchdog.status());
  rpc.registerMethod("memory.watchdogCheck", () => watchdog.evaluateNow("rpc"));
  rpc.registerMethod("diagnostics.crashSummary", () => crashRecorder.summary());
  rpc.registerMethod("desktop.availableEditors", () => deps.getAvailableEditors());

  const BLUR_WATCHDOG_MIN_INTERVAL_MS = 10_000;
  let lastBlurWatchdogAt = Number.NEGATIVE_INFINITY;
  const onWindowBlur = (): void => {
    idleHeapReclaim.noteCandidate("window-blur");
    const nowMs = performance.now();
    if (nowMs - lastBlurWatchdogAt < BLUR_WATCHDOG_MIN_INTERVAL_MS) return;
    lastBlurWatchdogAt = nowMs;
    void watchdog.evaluateNow("window-blur");
  };
  const onWindowFocus = (): void => {
    idleHeapReclaim.noteActivity();
  };
  const onPowerSuspend = (): void => {
    watchdog.setPaused(true);
  };
  const onPowerResume = (): void => {
    watchdog.setPowerMode(readOnBattery() ? "battery" : "ac");
    watchdog.setPaused(false);
    void watchdog.evaluateNow("power-resume");
  };
  const onBatteryPower = (): void => {
    watchdog.setPowerMode("battery");
  };
  const onAcPower = (): void => {
    watchdog.setPowerMode("ac");
  };
  const onChildProcessGone = (_event: Electron.Event, details: Electron.Details): void => {
    const normalizedReason = (details.reason ?? "").trim().toLowerCase();
    const crashClass =
      normalizedReason === "clean-exit" || normalizedReason === "killed"
        ? null
        : (m.classifyProcessExit({ reason: details.reason, exitCode: details.exitCode }) ??
          m.classifyCrashText(`${details.reason ?? ""} ${details.serviceName ?? ""}`));
    crashRecorder.record(crashClass);
    if (crashClass !== null) {
      const category = m.crashCategoryOf(crashClass);
      desktopMemtrace.recordEvent("child-process-gone", `${details.type}:${category}:${crashClass}`);
      log(
        `child process gone: type=${details.type} reason=${details.reason} exit=${details.exitCode} crashClass=${crashClass} category=${category}`,
      );
    }
  };
  app.on("browser-window-blur", onWindowBlur);
  app.on("browser-window-focus", onWindowFocus);
  app.on("child-process-gone", onChildProcessGone);
  powerMonitor.on("suspend", onPowerSuspend);
  powerMonitor.on("resume", onPowerResume);
  powerMonitor.on("on-battery", onBatteryPower);
  powerMonitor.on("on-ac", onAcPower);

  const desktopRuntime = {
    rpc,
    idleHeapReclaim,
    watchdog,
    desktopMemtrace,
    crashRecorder,
    dispose() {
      app.removeListener("browser-window-blur", onWindowBlur);
      app.removeListener("browser-window-focus", onWindowFocus);
      app.removeListener("child-process-gone", onChildProcessGone);
      powerMonitor.removeListener("suspend", onPowerSuspend);
      powerMonitor.removeListener("resume", onPowerResume);
      powerMonitor.removeListener("on-battery", onBatteryPower);
      powerMonitor.removeListener("on-ac", onAcPower);
      ipcMain.removeListener(IPC_CHANNELS.RENDERER_MEMORY_SAMPLE, onRendererMemorySample);
      watchdog.dispose();
      desktopMemtrace.dispose();
      idleHeapReclaim.dispose();
      rpc.dispose();
    },
  };
  // The Files panel document viewer's memory-only session, shared with nothing (security/docViewerIsolation.ts).
  const docViewerIsolation = createDocViewerIsolation({
    fromPartition: (partition) => session.fromPartition(partition) as unknown as DocViewerSessionLike,
    fromId: (id) => (webContents.fromId(id) ?? undefined) as DocViewerContentsLike | undefined,
    onGuest: (guest) => {
      const contents = guest as unknown as Electron.WebContents;
      guardBackgroundPointer(contents, { platform: process.platform, inBackground: () => guestWindowInBackground(contents) });
    },
    log,
  });
  installDocViewerIpc({
    ipcMain,
    isolation: docViewerIsolation,
    trustedInvoke,
    // Main windows are built with <webview> (window/mainWindowWebPreferences.ts); thread popouts are not.
    canHostWebview: (sender) => liveAppWindows().some((win) => win.webContents === sender),
  });
  return {
    docViewerIsolation,
    localPreviewProtocol,
    permissionDock,
    promptBridge,
    browserDownloads,
    browserSessions,
    previewIpc,
    forwardEvents,
    forwardExtras,
    desktopRuntime,
  };
}

