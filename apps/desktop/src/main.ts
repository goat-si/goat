import { desktopText, desktopPluralId, setDesktopUiStrings, DESKTOP_TEXT_EN, localizeHostBlocked, type DesktopTextId } from "./i18n/desktopText.ts";
import { isSafeModeLaunch, withSafeAppearance } from "./window/appearanceSafeMode.ts";
import type { MacPermissionTarget } from "./permissions/MacPermissionHelper.ts";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { openExternalUrlSafe } from "./shell/openExternal.ts";
import { accessSync, constants as fsConstants, existsSync, lstatSync, mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  app,
  BrowserWindow,
  clipboard,
  ClipboardItem, crashReporter,
  dialog,
  globalShortcut,
  ipcMain,
  nativeImage,
  nativeTheme,
  Menu,
  Notification,
  Tray,
  powerSaveBlocker,
  powerMonitor,
  screen,
  session,
  shell,
  systemPreferences,
  webContents,
} from "electron";
import { HostSupervisor, type HostState } from "./hostSupervisor.ts";
import { startMainBench } from "./bench/mainBench.ts";
import { readHostRecord } from "./hostAttach.ts";
import { createTrayPicks, dispatchTrayAction } from "./tray/trayPicks.ts";
import { onTrayRendererGone } from "./tray/trayRendererGone.ts";
import type { parseTrayMenuPayload, TrayAction, TrayComputerUse } from "./tray/trayMenuPayload.ts";
import type { StopComputerUseOutcome } from "./tray/stopComputerUse.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";
import { applyHostMallocEnv } from "./backend/hostMallocEnv.ts";
import { hostLaunch } from "./backend/hostLaunch.ts";
import {
  classifyIncomingDeepLink, describeIncomingDeepLink,
  validateOpenFilePath,
  type DesktopThreadDeepLink,
} from "./app/deepLinks.ts";
import {
  DesktopPowerGuard,
  isPowerSaveBlockMode,
  validatePowerSaveKey,
} from "./app/DesktopPowerGuard.ts";
import { RotatingLogFile } from "./app/RotatingLogFile.ts";
import { checkDataDir, dataDirProblemLine, helpMenuActions, showStartupFailure, startCrashReports } from "./app/startupDiagnostics.ts";
import { applyDesktopDiskCacheCap } from "./app/localCrashDumps.ts";
import {
  getDesktopUrlForScheme,
  registerDesktopProtocol,
  registerDesktopSchemePrivilegesSync,
} from "./electron/ElectronProtocol.ts";
import { enforcePackagedCookieEncryptionPolicy } from "./electron/cookieEncryptionPolicy.ts";
import {
  desktopChannelIdentity,
  desktopHome,
  resolveDesktopBuildChannel,
  resolveDesktopDataDir,
  resolveDesktopHostPort,
} from "./app/desktopChannel.ts";
import * as DesktopAppSettings from "./settings/DesktopAppSettings.ts";
import { dropSshSessionEnvironment } from "./shell/sshSessionEnvironment.ts";
import type { MainWindowContentsCommand, MainWindowZoomDirection } from "./window/DesktopApplicationMenu.ts";
import {
  getWindowTitleBarOptions,
  readWindowBackground,
  rememberWindowBackground,
  syncMacosWindowButtons,
} from "./window/DesktopWindowAppearance.ts";
import { prepareMainWindowMaterial } from "./window/DesktopWindowMaterialPolicy.ts";
import {
  MIN_MAIN_WINDOW_HEIGHT,
  MIN_MAIN_WINDOW_WIDTH,
  normalBoundsOnWindowDisplay,
  resolveInitialMainWindowBounds,
} from "./window/mainWindowPlacement.ts";
import { isSameOriginRendererNavigation } from "./window/rendererNavigation.ts";
import { createBackgroundThrottlingController } from "./window/backgroundThrottling.ts";
import { mainWindowWebPreferences } from "./window/mainWindowWebPreferences.ts";
import type { IdleMemoryReclaim } from "./window/idleMemoryReclaimWindow.ts";
import { startMainCompileCache } from "./runtime/compileCacheBoot.ts";
import { PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL, PREVIEW_PERMISSION_DOCK_READY_CHANNEL, PREVIEW_PERMISSION_LIST_CHANNEL, PREVIEW_PERMISSION_RESPOND_CHANNEL, PREVIEW_PROMPT_READY_CHANNEL } from "./preview/mainChannels.ts";
import { LOCAL_PREVIEW_CUSTOM_SCHEME } from "./preview/localPreviewScheme.ts";
import { DOC_VIEWER_CUSTOM_SCHEME } from "./security/docViewerScheme.ts";
import { denyCameraInAppWindows } from "./security/appWindowPermissions.ts";
import { announceSavedDownloads } from "./window/savedDownloads.ts";
import { inspectorAllowed, installInspectorGuard, publishInspectorDecision, scrubNodeOptions } from "./inspectorGuard.ts";
import { backgroundRelaunch } from "./updates/updatePresence.ts";
import { openLaunchArguments, revealReturnedWindow } from "./app/oauthReturn.ts";
import { hostEndpointOf } from "./app/hostEndpoint.ts";
import { appOwnerId } from "./app/appOwnerId.ts";
import { readBuildInfo, versionLabelOf } from "./app/readBuildInfo.ts";
import { hostReady, windowTitle } from "./app/hostWindowTitle.ts";
import { createScreenRelayTargetLookup } from "./app/screenRelayTarget.ts";
import { attachMacSwipe, attachMainWindowBounds, attachMainWindowLifecycle, attachPreviewWebviews, createHiddenWindowTracker, displayBounds, reveal as revealWindow, createInitialWindowReveal } from "./window/attachMainWindow.ts";
import { createFullscreenExitController } from "./window/fullscreenExit.ts";
import { attachAppWindowLifecycle, requestAppZoom, zoomAppWindow } from "./window/appWindowLifecycle.ts";
import { createDevelopmentLoadController, createRendererRecovery } from "./window/rendererLoadPolicy.ts";
import { createTrustedInvoke } from "./window/appWindowTrust.ts";
import type { DesktopSubsystemInstallDeps } from "./mainSubsystemInstall.ts";
import { createMainQuit, sweepStaleMacCrashpadHandlers } from "./mainQuit.ts";
import { createMainIpcHandlers } from "./mainIpcHandlers.ts";
import { beginDesktopHostStart, configurePreReadyDesktopIdentity, desktopMenuActions, installDesktopTraySafe, logDesktopStartup, registerProtocolClients, setDesktopAboutPanel } from "./mainReady.ts";
import { registerDesktopSettingsIpc } from "./mainSettingsBridge.ts";
import { desktopAppUserModelId } from "./notifications/desktopPlatformIdentity.ts";
import { resolveShippedHostVersion } from "./app/shippedHostVersion.ts";
import { createAfterFirstPaint, FIRST_PAINT_CAP_MS } from "./app/afterFirstPaint.ts";
import { createAppWindowLoader } from "./window/appWindowLoader.ts";
import { installGpuCrashFallback, shouldDisableHardwareAcceleration } from "./runtime/gpuCrashFallback.ts";

// Lazy subsystems load from mainSubsystems.ts; whenReady awaits and installs them before any window or IPC call.
type Subsystems = typeof import("./mainSubsystems.ts");
let subsystemsInstalled = false;
let subsystemsAbandoned = false;
let lazy!: Subsystems;
let agentTabHost: ReturnType<Subsystems["createAgentTabHost"]> | undefined;
let previewManager!: ReturnType<Subsystems["createPreviewManager"]>;
let screenRelay!: ReturnType<Subsystems["createScreenRelay"]>;
let shellEnvironment!: InstanceType<Subsystems["DesktopShellEnvironment"]>;
let externalLauncher!: ReturnType<Subsystems["createExternalLauncher"]>;
let cuaSafetyBridge!: ReturnType<Subsystems["withAutoStage"]>;
let passkeyBridgeServer!: InstanceType<Subsystems["PasskeyBridgeServer"]>;
let desktopUpdaterBackend!: ReturnType<Subsystems["createDesktopUpdaterBackend"]>;
let macSnapShotIpc!: ReturnType<Subsystems["installMacSnapShotIpc"]>;
let desktopPasskeyController!: ReturnType<Subsystems["installDesktopPasskeyIpc"]>;
let localPreviewProtocol!: ReturnType<Subsystems["createLocalPreviewProtocol"]>;
let permissionDock!: ReturnType<Subsystems["createBrowserPermissionDockBridge"]>;
let promptBridge!: ReturnType<Subsystems["createBrowserPromptBridge"]>;
let browserDownloads!: ReturnType<Subsystems["createBrowserDownloadManager"]>;
let browserSessions!: ReturnType<typeof lazy.createBrowserSessionManager<Electron.Session>>;
let desktopRuntime: ReturnType<Subsystems["buildLateDesktopSubsystems"]>["desktopRuntime"] | undefined;
let docViewerIsolation: ReturnType<Subsystems["createDocViewerIsolation"]> | undefined;
let idleReclaim!: IdleMemoryReclaim<Electron.IpcMainEvent>;

const HERE = dirname(fileURLToPath(import.meta.url));
const PLATFORM = process.platform;
// macOS apps opened via SSH inherit SSH_* vars; strip before spawning children.
const droppedSshSessionNames = dropSshSessionEnvironment(process.env, PLATFORM);
const REPO_ROOT = resolve(HERE, "../../..");
let build = readBuildInfo(REPO_ROOT, app.getAppPath(), (described) => {
  build = described;
  versionLabel = versionLabelOf(described);
  log(`checkout described by git: ${versionLabel}`);
  updateTitles(supervisor.state);
  if (app.isReady()) setDesktopAboutPanel(DISPLAY_NAME, versionLabel);
});
const CHANNEL = desktopChannelIdentity(resolveDesktopBuildChannel(build.channel));
const DISPLAY_NAME = CHANNEL.displayName;
// Electron keeps runtimeAppName in the User-Agent token; parentheses break Turnstile.
const RUNTIME_APP_NAME = CHANNEL.runtimeAppName;
const IS_DEV_CHANNEL = CHANNEL.channel === "dev";
// Resolve DATA_DIR to an absolute path so host env, cwd, and host.json agree.
const { dataDir: DATA_DIR, problem: dataDirProblem } = checkDataDir(resolveDesktopDataDir(CHANNEL, process.env, homedir()), { app, dialog, clipboard }, DISPLAY_NAME);
const HOST_PORT = resolveDesktopHostPort(CHANNEL, process.env);
const logsDir = join(DATA_DIR, "logs");
// registerSchemesAsPrivileged must run before app ready.
registerDesktopSchemePrivilegesSync([LOCAL_PREVIEW_CUSTOM_SCHEME, DOC_VIEWER_CUSTOM_SCHEME]);
configurePreReadyDesktopIdentity(RUNTIME_APP_NAME, CHANNEL);
const userDataDir = join(DATA_DIR, "desktop"); app.setPath("userData", userDataDir); if (process.argv.includes("--goat2-disable-gpu")) app.disableHardwareAcceleration(); installGpuCrashFallback(app, join(DATA_DIR, "gpu-crash-fallback.json"), [...process.argv.slice(1), "--goat2-disable-gpu"]);
if (shouldDisableHardwareAcceleration(join(DATA_DIR, "gpu-crash-fallback.json"))) app.disableHardwareAcceleration();
applyDesktopDiskCacheCap(app.commandLine); let crashDumps: ReturnType<typeof startCrashReports> = { dir: null, summary: "" };
const compileCache = startMainCompileCache({ platform: PLATFORM, homeDir: desktopHome(process.env, homedir()), bundleId: CHANNEL.bundleId,
  userDataDir, version: app.getVersion(), commit: build.commit, env: process.env,
  resourcesDir: app.isPackaged ? process.resourcesPath : null, distDir: HERE, skip: dataDirProblem && "the data folder cannot be used" });
const subsystemsLoading: Promise<Subsystems> = import("./mainSubsystems.ts");
// Handled here until whenReady awaits it; a failed load is reported there.
subsystemsLoading.catch(() => undefined);
let versionLabel = versionLabelOf(build);
const startedInBackground = backgroundRelaunch(process.argv);
const hostExeName = PLATFORM === "win32" ? "goat2-host.exe" : "goat2-host";
const hostBinary = app.isPackaged
  ? join(process.resourcesPath, "bin", hostExeName)
  : (process.env.GOAT2_HOST_BIN ?? join(REPO_ROOT, "target", "debug", hostExeName));
// macOS: launch host via background "<App> Host.app" so its children don't inherit our Dock identity.
const hostStart = hostLaunch({
  platform: PLATFORM,
  packaged: app.isPackaged,
  hostBinary,
  execPath: process.execPath,
  isExecutable: (p) => { try { accessSync(p, fsConstants.X_OK); return true; } catch { return false; } },
});
const webRoot = app.isPackaged
  ? join(app.getAppPath(), "web")
  : (process.env.GOAT2_WEB_DIST ?? join(REPO_ROOT, "apps", "web", "dist"));
const scheme = CHANNEL.scheme;
const baseApplicationUrl =
  !app.isPackaged && process.env.GOAT2_WEB_URL ? process.env.GOAT2_WEB_URL : getDesktopUrlForScheme(scheme);
const applicationUrl = isSafeModeLaunch(process.argv) ? withSafeAppearance(baseApplicationUrl) : baseApplicationUrl;
const windowStateFile = join(userDataDir, "window-state.json");
const windowBackgroundFile = join(userDataDir, "window-background.json");
// Rotating log budget: desktop.log (1x) + host.log (4x) at 10 MiB each stays under the 100 MB logs cap.
const desktopLog = new RotatingLogFile(join(logsDir, "desktop.log"), { maxFiles: 1 });
const hostLog = new RotatingLogFile(join(logsDir, "host.log"), { maxFiles: 4 });
const log = (line: string) => desktopLog.write(`${new Date().toISOString()} ${line}\n`);
log(compileCache.summary);
if (droppedSshSessionNames.length > 0) log(`opened from an SSH session: removed ${droppedSshSessionNames.join(", ")} from this app's environment`);

{
  const inspectorOk = inspectorAllowed(process.env, build, app.isPackaged);
  installInspectorGuard(process, inspectorOk, log);
  publishInspectorDecision(process.env, inspectorOk);
  const scrubbed = scrubNodeOptions(process.env, inspectorOk, app.isPackaged), suffix = ": removed for the host and its helpers";
  if (scrubbed === "all") log("NODE_OPTIONS is not honoured by a packaged build" + suffix);
  else if (scrubbed === "inspector") log("NODE_OPTIONS asked for a Node inspector" + suffix + " (no inspector)");
}
enforcePackagedCookieEncryptionPolicy({ argv: process.argv, isPackaged: app.isPackaged, commandLine: app.commandLine, log, exit: (c) => app.exit(c) });

const appIcon = existsSync(join(HERE, "..", "icon.png")) ? join(HERE, "..", "icon.png") : undefined;
const GUEST_PRELOAD = join(HERE, "preview", "guestPreload.cjs");
const backgroundThrottling = createBackgroundThrottlingController({ log });
const screenRelayTarget = createScreenRelayTargetLookup(DATA_DIR);

const appWindows = new Set<BrowserWindow>();
const hiddenWindows = createHiddenWindowTracker();
const liveAppWindows = (): BrowserWindow[] => [...appWindows].filter((win) => !win.isDestroyed());
const allAppWindows = (): BrowserWindow[] => [...liveAppWindows(), ...mainIpc.threadPopoutWindows()];
const windowLoader = createAppWindowLoader<BrowserWindow>({
  windows: () => [...liveAppWindows(), ...mainIpc.threadPopoutWindows()],
  applicationUrl,
  isTrusted: (win) => !win.webContents.isDestroyed() && isAppUrl(win.webContents.getURL()),
  sendEndpoint: (win, endpoint) => win.webContents.send(IPC_CHANNELS.HOST_ENDPOINT_CHANGED, endpoint),
  log,
});

const hostEnv: NodeJS.ProcessEnv = {
  ...process.env,
  GOAT2_DATA_DIR: DATA_DIR,
  GOAT2_HOST_PORT: String(HOST_PORT),
  GOAT2_HOST_OWNER: "app",
  GOAT2_SHELL_ENV: "desktop",
  GOAT2_APP_OWNER_ID: dataDirProblem === null ? appOwnerId() : "",
};
delete hostEnv.GOAT2_HOST_TOKEN;
const bench = dataDirProblem === null ? startMainBench(process.env, hostEnv, log) : null;

const powerGuard = new DesktopPowerGuard({ powerSaveBlocker, log });
let syncTrayComputerUseFromSafety: (() => void) | undefined;

let expectedHostVersion: string | null = null;
const shippedHostVersionReady: Promise<void> = resolveShippedHostVersion({ build, hostBinary }).then((shipped) => {
  expectedHostVersion = shipped.version;
  log(`shipped host version: ${shipped.version ?? "unknown"} (${shipped.source})`);
});
let cliShimSynced = false;
const afterFirstPaint = createAfterFirstPaint({
  capMs: FIRST_PAINT_CAP_MS,
  now: () => performance.now(),
  setTimer: (callback, ms) => setTimeout(callback, ms),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  defer: (callback) => setImmediate(callback),
  log,
});
afterFirstPaint.run("compile-cache prune", () => compileCache.prune(log));
function syncCliShimsOnce(_readyState?: HostState): void {
  if (cliShimSynced || !subsystemsInstalled) return;
  cliShimSynced = true;
  afterFirstPaint.run("cli-shim sync", () => {
    void lazy.syncCliShimsAtStartup({
      packaged: app.isPackaged,
      platform: process.platform,
      channel: CHANNEL.channel,
      resourcesPath: process.resourcesPath,
      homeDir: desktopHome(process.env, homedir()),
      expectedVersion: expectedHostVersion,
      runningServiceHost: () => {
        const current = supervisor.state;
        return current.mode === "attached" && current.owner === "service";
      },
      log,
    }).catch((error: unknown) => log(`cli-shim: sync failed: ${String(error)}`));
  });
}

let runningWorkAdapterRef: ReturnType<Subsystems["createHostRunningWorkAdapter"]> | null = null;
const supervisor = new HostSupervisor({
  command: hostStart.command,
  args: hostStart.args,
  env: hostEnv,
  // Only the host gets the allocator settings; editors and other launchers read hostEnv as it is.
  prepareSpawnEnv: (env) => applyHostMallocEnv(env, PLATFORM),
  cwd: DATA_DIR,
  dataDir: DATA_DIR,
  get expectedVersion() {
    return expectedHostVersion;
  },
  autoReplaceOwnerId: hostEnv.GOAT2_APP_OWNER_ID ?? "",
  healthUrl: (announce) => `http://127.0.0.1:${announce.port ?? HOST_PORT}/health`,
  getPasskeyBridgeConnection: () => (subsystemsInstalled ? passkeyBridgeServer.getConnection() : null),
  output: hostLog,
  log,
  onHostStopped: (state) => log(`desktop-host-stopped: phase=${state.phase} exit=${state.lastExit ?? "none"}`),
  onState: (state) => {
    updateTitles(state);
    if (hostReady(state)) syncCliShimsOnce(state);
    windowLoader.publish(hostEndpointOf(state));
    if (subsystemsInstalled) {
      screenRelay.update(screenRelayTarget(state));
      cuaSafetyBridge.updateHost(
        hostReady(state) && state.token
          ? { port: state.announce?.port ?? HOST_PORT, token: state.token }
          : null,
      );
    }
    runningWorkAdapterRef?.notifyHostStateChange();
    if (subsystemsInstalled) desktopUpdaterBackend.hostChanged();
  },
});

function updateTitles(state: HostState): void {
  const title = windowTitle(state, { displayName: DISPLAY_NAME, versionLabel });
  for (const win of liveAppWindows()) { if (win.getTitle() !== title) win.setTitle(title); }
}

const isAppUrl = (url: string | undefined) =>
  url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url });
const isAllowedSubframeUrl = (url: string | undefined) =>
  subsystemsInstalled && lazy.isAllowedDesktopSubframeUrl(applicationUrl, url, hostEndpointOf(supervisor.state).wsUrl);

function openExternalIfSafe(url: unknown): Promise<boolean> {
  return openExternalUrlSafe(url, (safeUrl) => shell.openExternal(safeUrl), (reason) => log(`open-external failed: ${reason}`));
}

const mainWindow = (): BrowserWindow | undefined => liveAppWindows()[0];

type TrayRenderer = { isDestroyed(): boolean; send(channel: string, action: TrayAction): void };
const trayMenus = new Map<TrayRenderer, NonNullable<ReturnType<typeof parseTrayMenuPayload>>>();
let lastActiveTrayComputerUse: TrayComputerUse | null = null;
const trayPicks = createTrayPicks<TrayAction, TrayRenderer>(IPC_CHANNELS.TRAY_ACTION, (fallback) => {
  const fallbackMenu = fallback ? trayMenus.get(fallback) : undefined;
  if (fallbackMenu) {
    desktopTray?.update({
      ...fallbackMenu,
      computerUse: decorateTrayComputerUse(fallbackMenu.computerUse ?? null),
    });
    return;
  }
  const decorated = decorateTrayComputerUse(lastActiveTrayComputerUse);
  desktopTray?.update({
    needsYou: 0,
    running: 0,
    recentThreads: [],
    ...(decorated ? { computerUse: decorated } : {}),
  });
});
const trayRenderers = new WeakMap<Electron.WebContents, { isDestroyed(): boolean; send(channel: string, action: TrayAction): void }>();
let desktopTray: ReturnType<Subsystems["installDesktopTray"]> | undefined;
let refreshApplicationMenu: (() => void) | undefined;
function decorateTrayComputerUse(base: TrayComputerUse | null): TrayComputerUse | null {
  const snap = cuaSafetyBridge.snapshot();
  const safetyActive = snap.activity.active && !snap.activity.emergencyStopped;
  const effective =
    base && base.threadCount > 0
      ? base
      : safetyActive
        ? { threadCount: 1 }
        : null;
  if (!effective) return null;
  if (effective.statusText) return effective;
  if (!snap.globalEscapeSupported && snap.escapeCapability.diagnostic) {
    return {
      ...effective,
      statusText: snap.escapeCapability.reason === "wayland_global_escape_unsupported"
        ? desktopText("trayEscapeUnavailableWayland")
        : desktopText("trayStopHint"),
    };
  }
  return effective;
}
syncTrayComputerUseFromSafety = () => {
  const snap = cuaSafetyBridge.snapshot();
  if (!snap.activity.active || snap.activity.emergencyStopped) {
    if (liveAppWindows().length === 0) lastActiveTrayComputerUse = null;
  }
  desktopTray?.updateComputerUse(decorateTrayComputerUse(lastActiveTrayComputerUse));
};
ipcMain.on(IPC_CHANNELS.TRAY_MENU, (event, value: unknown) => {
  if (!trustedInvoke(event)) return;
  const menu = lazy.parseTrayMenuPayload(value);
  if (!menu) return;
  const win = BrowserWindow.fromWebContents(event.sender);
  if (!win || win.isDestroyed()) return;
  let renderer = trayRenderers.get(event.sender);
  if (!renderer) {
    renderer = { isDestroyed: () => win.isDestroyed() || win.webContents.isDestroyed(),
      send: (_channel, action) => win.webContents.send(IPC_CHANNELS.TRAY_ACTION, action) };
    const registered = renderer;
    trayRenderers.set(event.sender, renderer);
    const gone = () => { trayMenus.delete(registered); trayPicks.gone(registered); };
    onTrayRendererGone(event.sender, gone);
  }
  lastActiveTrayComputerUse =
    menu.computerUse && menu.computerUse.threadCount > 0 ? menu.computerUse : null;
  trayMenus.set(renderer, menu);
  trayPicks.listening(renderer);
  desktopTray?.update({
    ...menu,
    computerUse: decorateTrayComputerUse(menu.computerUse ?? null),
  });
});

async function stopAllComputerUseFromMain(): Promise<StopComputerUseOutcome> {
  const bridgeStopped = await cuaSafetyBridge.emergencyStop("Stopped from desktop tray");
  const outcome: StopComputerUseOutcome = bridgeStopped
    ? { ok: true }
    : await lazy.stopComputerUseOnHost({
        target: lazy.resolveHostEmergencyStopTarget(supervisor.state, () => readHostRecord(DATA_DIR)),
        log,
      });
  if (outcome.ok) {
    lastActiveTrayComputerUse = null;
    // Clear cached per-window menus so stale stop entries don't reappear as fallback.
    for (const [renderer, menu] of trayMenus) {
      if (menu.computerUse) trayMenus.set(renderer, { ...menu, computerUse: null });
    }
    if (liveAppWindows().length === 0) {
      desktopTray?.update({ needsYou: 0, running: 0, recentThreads: [], computerUse: null });
    } else {
      desktopTray?.updateComputerUse(null);
    }
  }
  return outcome;
}

function notifyTrayStopComputerUseFailed(action: TrayAction, reason: string): void {
  const title = desktopText("trayStopFailed");
  const body = desktopText("trayStopFailedDetail", { reason });
  activateTrayWindow();
  // Intentionally queue stop retry for the newly opened window (fail-safe direction when direct stop failed).
  trayPicks.pick(action);
  try {
    if (Notification.isSupported()) {
      const notice = new Notification({ title, body });
      notice.on("click", () => activateTrayWindow());
      notice.show();
      return;
    }
  } catch {
  }
  dialog.showErrorBox(title, body);
}

function activateTrayWindow(): void {
  const win = mainWindow() ?? createWindow();
  if (!win.isDestroyed()) reveal(win);
}
function pickTrayAction(action: TrayAction): void {
  if (action.kind === "stop-all-computer-use") {
    void lazy.handleTrayStopComputerUse({
      action,
      stopOnHost: stopAllComputerUseFromMain,
      dispatch: (pending, onUndeliveredPassive) =>
        dispatchTrayAction(pending, trayPicks, activateTrayWindow, onUndeliveredPassive),
      onUndeliveredFailure: (reason) => notifyTrayStopComputerUseFailed(action, reason),
    });
    return;
  }
  dispatchTrayAction(action, trayPicks, activateTrayWindow);
}

function revealReturn(win: BrowserWindow): void {
  hiddenWindows.applyMaximizeBeforeReveal(win);
  revealReturnedWindow(win, PLATFORM, (options) => app.focus(options));
  if (!win.isDestroyed()) backgroundThrottling.reconcile(win);
}
function reveal(win: BrowserWindow): void {
  hiddenWindows.applyMaximizeBeforeReveal(win);
  revealWindow(win, (target) => backgroundThrottling.reconcile(target));
}
function createHiddenWindow(): BrowserWindow {
  return hiddenWindows.createHidden(() => createWindow());
}

function zoomMain(direction: MainWindowZoomDirection): void {
  requestAppZoom(direction, mainIpc.frontAppWindow(), allAppWindows, PLATFORM, isAppUrl);
}
const isQuittingForUpdate = (): boolean => subsystemsInstalled && desktopUpdaterBackend.isQuittingForUpdate();
const fullscreenExit = createFullscreenExitController();

function runMainContentsCommand(command: MainWindowContentsCommand): void {
  const contents = mainIpc.frontAppWindow()?.webContents;
  if (contents === undefined || contents.isDestroyed()) return;
  if (command === "reload") contents.reload();
  else if (command === "forceReload") contents.reloadIgnoringCache();
  else contents.toggleDevTools();
}

function createWindow(): BrowserWindow {
  const stayHidden = hiddenWindows.takeNextHidden();
  const saved = DesktopAppSettings.readMainWindowState(windowStateFile);
  const initialBounds = resolveInitialMainWindowBounds(saved.mainWindowBounds, displayBounds(log));
  const shouldUseDarkColors = nativeTheme.shouldUseDarkColors;
  const safeMode = isSafeModeLaunch(process.argv);
  const material = prepareMainWindowMaterial({
    platform: process.platform,
    browserWindowProto: BrowserWindow.prototype,
    getSystemVersion: typeof process.getSystemVersion === "function" ? () => process.getSystemVersion() : undefined,
    nativeTheme,
    systemPreferences,
    keptBackground: safeMode ? null : readWindowBackground(windowBackgroundFile),
    safeMode,
    log,
  });
  const win = new BrowserWindow({
    ...initialBounds,
    minWidth: Math.min(MIN_MAIN_WINDOW_WIDTH, initialBounds.width),
    minHeight: Math.min(MIN_MAIN_WINDOW_HEIGHT, initialBounds.height),
    show: false,
    autoHideMenuBar: true,
    ...(PLATFORM === "darwin" ? { disableAutoHideCursor: true } : {}),
    ...(PLATFORM !== "darwin" && appIcon ? { icon: appIcon } : {}),
    ...material.constructorOptions,
    title: windowTitle(supervisor.state, { displayName: DISPLAY_NAME, versionLabel }),
    ...getWindowTitleBarOptions(shouldUseDarkColors, PLATFORM),
    webPreferences: mainWindowWebPreferences(join(HERE, "preload.cjs")),
  });
  const materialController = material.attach(win);
  appWindows.add(win);
  if (stayHidden) hiddenWindows.track(win, saved.mainWindowMaximized === true);
  agentTabHost?.noteWindowOpened();
  rememberWindowBackground(win.webContents, windowBackgroundFile, () => nativeTheme.shouldUseDarkColors, log);
  afterFirstPaint.arm();
  lazy.attachDevToolsCloseShortcut(win.webContents, PLATFORM);
  backgroundThrottling.attachWindow(win, { observeClose: false });
  mainIpc.threadPopoutsMainWindowChanged();
  idleReclaim.attach(win);
  const contentsId = win.webContents.id;
  attachMainWindowLifecycle(win, {
    stayHidden, liveWindowCount: () => liveAppWindows().length, log,
    onClosed: () => {
      appWindows.delete(win); hiddenWindows.clear(win); backgroundThrottling.detachWindow(win); powerGuard.releaseOwner(contentsId);
    },
    closeWhenStored: lazy.closeWhenStored, hasWaited: () => mainQuit.hasWaited(), onAway: () => { hiddenWindows.noteAway(win); mainIpc.closeThreadPopouts(); }, onShown: () => backgroundThrottling.reconcile(win),
  });
  attachPreviewWebviews(win, {
    guestPreload: GUEST_PRELOAD,
    log,
    browserSessions,
    installGuestContextMenu: (owner, contents, write) => lazy.installGuestContextMenu(owner, contents, write),
    previewManager,
    docViewer: () => docViewerIsolation,
    trackGuestFullscreen: (guest) => fullscreenExit.trackGuestWebContents(guest, win),
  });
  const revealOnLaunch = createInitialWindowReveal(win, saved.mainWindowMaximized,
    startedInBackground.take, (target) => backgroundThrottling.reconcile(target), stayHidden);
  win.once("ready-to-show", () => {
    afterFirstPaint.painted("ready-to-show");
    revealOnLaunch();
  });

  lazy.attachMainWindowNavigation(win, { isAppUrl, isAllowedSubframeUrl, openExternalIfSafe, log });
  lazy.installAppWindowContextMenu(win, log, { openExternal: openExternalIfSafe, isAppUrl });
  attachAppWindowLifecycle(win, {
    platform: process.platform,
    isAppUrl,
    isQuittingForUpdate,
    syncButtonsOnLoad: false,
    shouldSyncBackgroundColor: () => !materialController.isTranslucentActive(),
    onZoom: (direction) => zoomAppWindow(direction, win, allAppWindows, PLATFORM),
  });
  let lastFocusUnlinkCheckAt = Number.NEGATIVE_INFINITY;
  win.on("focus", () => {
    const now = performance.now();
    if (subsystemsInstalled && now - lastFocusUnlinkCheckAt >= 10_000) { lastFocusUnlinkCheckAt = now; desktopUpdaterBackend.checkBundleUnlinked(); }
  });
  const developmentLoad = createDevelopmentLoadController({
    win,
    applicationUrl,
    isDevelopment: !app.isPackaged,
    log,
  });
  win.webContents.on("did-finish-load", () => {
    if (developmentLoad.consumeErrorPageLoad()) return;
    if (!isAppUrl(win.webContents.getURL())) return;
    // Linux can miss ready-to-show.
    if (process.platform === "linux") {
      afterFirstPaint.painted("did-finish-load");
      revealOnLaunch();
    }
    developmentLoad.noteSuccessfulAppLoad();
    if (PLATFORM === "darwin") syncMacosWindowButtons(win);
    desktopUpdaterBackend.ipc.syncTarget(win.webContents);
    desktopPasskeyController.syncTarget(win.webContents);
  });
  win.webContents.on("did-fail-load", (_event, errorCode, errorDescription, validatedURL, isMainFrame) => {
    developmentLoad.failed(errorCode, errorDescription, validatedURL, isMainFrame);
  });
  let recoveryReloadTimer: ReturnType<typeof setTimeout> | undefined;
  win.on("closed", () => { developmentLoad.dispose(); clearTimeout(recoveryReloadTimer); recoveryReloadTimer = undefined; });
  attachMacSwipe(win);
  const planRendererRecovery = createRendererRecovery(log);
  win.webContents.on("render-process-gone", (_event, details) => {
    const reloadInMs = planRendererRecovery(details, win.isDestroyed());
    if (reloadInMs === null) return;
    clearTimeout(recoveryReloadTimer);
    recoveryReloadTimer = setTimeout(() => { recoveryReloadTimer = undefined; if (!win.isDestroyed()) win.webContents.reload(); }, reloadInMs);
  });
  attachMainWindowBounds(win, { windowStateFile, log, displayBounds: () => displayBounds(log), shouldPersist: () => !hiddenWindows.isHidden(win) });
  windowLoader.load(win);
  return win;
}

const trustedInvoke = createTrustedInvoke({
  windowOf: (contents) => BrowserWindow.fromWebContents(contents),
  isAppWindow: (win) => appWindows.has(win) || mainIpc.isThreadPopout(win),
  isAppUrl,
});
ipcMain.on(IPC_CHANNELS.HOST_INFO, (event) => {
  if (!trustedInvoke(event)) {
    log(`refused host info to ${event.senderFrame?.url ?? "unknown frame"}`);
    event.returnValue = { wsUrl: null, token: null, build: null };
    return;
  }
  const endpoint = hostEndpointOf(supervisor.state);
  event.returnValue = {
    ...endpoint,
    build: { commit: build.commit, branch: build.branch, builtAt: build.builtAt, dirty: build.dirty },
    windowFullscreen: BrowserWindow.fromWebContents(event.sender)?.isFullScreen() === true,
    ...bench?.hostInfo(),
  };
});
ipcMain.on(IPC_CHANNELS.RENDERER_ACTIVITY, (event, payload: unknown) => idleReclaim.activity(event, payload));
ipcMain.on(IPC_CHANNELS.BENCH_RENDERER, (event, payload: unknown) => bench?.report(event, payload, trustedInvoke));
ipcMain.on(IPC_CHANNELS.RENDERER_MEMORY_SAMPLE, (event, payload: unknown) => idleReclaim.sample(event, payload));
ipcMain.on(IPC_CHANNELS.RPC_PORT, (event) => desktopRuntime?.rpc.handlePortRequest(event));
const mainIpc = createMainIpcHandlers({
  trustedInvoke,
  log,
  refreshApplicationMenu: () => refreshApplicationMenu?.(),
  syncTrayComputerUseFromSafety: () => syncTrayComputerUseFromSafety?.(),
  desktopTray: () => desktopTray,
  updateTitles,
  supervisor: () => supervisor,
  permissionDock: () => permissionDock,
  promptBridge: () => promptBridge,
  isHiddenBackgroundWindow: (win) => hiddenWindows.isToReveal(win),
  localPreviewProtocol: () => localPreviewProtocol,
  externalLauncher: () => externalLauncher,
  lazy: () => lazy,
  powerGuard: () => powerGuard,
  openExternalIfSafe,
  liveAppWindows,
  isAppUrl,
  isAllowedSubframeUrl, mainWindow,
  createWindow,
  windowLoader: () => windowLoader,
  threadPopoutWindow: { preload: join(HERE, "preload.cjs"), windowBackgroundFile, safeMode: isSafeModeLaunch(process.argv),
    icon: PLATFORM !== "darwin" ? appIcon : undefined,
    isQuittingForUpdate, zoom: (direction, popout) => zoomAppWindow(direction, popout, allAppWindows, PLATFORM), idleReclaim: { attach: (win) => idleReclaim.attach(win) } },
  revealReturn, reveal,
  exitFullscreen: (target) => fullscreenExit.exitAllFullscreen(target),
  subsystemsInstalled: () => subsystemsInstalled,
  applicationUrl,
  appUserModelId: desktopAppUserModelId(CHANNEL),
  notificationIcon: PLATFORM === "linux" ? appIcon : undefined,
});
ipcMain.on(IPC_CHANNELS.UI_STRINGS, (event, payload) => mainIpc.onUiStrings(event, payload));
ipcMain.on(PREVIEW_PERMISSION_DOCK_READY_CHANNEL, (event, payload) => mainIpc.onPermissionDockReady(event, payload));
ipcMain.on(PREVIEW_PROMPT_READY_CHANNEL, (event, payload) => mainIpc.onPromptReady(event, payload));
ipcMain.handle(PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL, (event, payload) => mainIpc.createLocalFileUrl(event, payload));
ipcMain.handle(PREVIEW_PERMISSION_RESPOND_CHANNEL, (event, payload) => mainIpc.respondPermission(event, payload));
ipcMain.handle(PREVIEW_PERMISSION_LIST_CHANNEL, (event) => mainIpc.listPermissions(event));
ipcMain.handle(IPC_CHANNELS.REVEAL_WINDOW, (event) => mainIpc.revealWindowIpc(event));
mainIpc.installWindowIpc(ipcMain);
ipcMain.on(IPC_CHANNELS.DEEP_LINK_READY, (event) => mainIpc.onDeepLinkReady(event));
ipcMain.on(IPC_CHANNELS.OPEN_FILE_READY, (event) => mainIpc.onOpenFileReady(event));
ipcMain.handle(IPC_CHANNELS.GET_AVAILABLE_EDITORS, (event) => mainIpc.getAvailableEditors(event));
ipcMain.handle(IPC_CHANNELS.OPEN_EXTERNAL, (event, url) => mainIpc.openExternalIpc(event, url));
ipcMain.handle(IPC_CHANNELS.OPEN_IN_EDITOR, (event, payload) => mainIpc.openInEditor(event, payload));
ipcMain.handle(IPC_CHANNELS.REVEAL_IN_FINDER, (event, payload) => mainIpc.revealInFinderIpc(event, payload));
ipcMain.handle(IPC_CHANNELS.PICK_FOLDER, (event, options) => mainIpc.pickFolder(event, options));
ipcMain.handle(IPC_CHANNELS.START_FILE_DRAG, (event, payload) => mainIpc.startFileDrag(event, payload));
ipcMain.handle(IPC_CHANNELS.SET_POWER_SAVE_BLOCK, (event, payload) => mainIpc.setPowerSaveBlock(event, payload));
ipcMain.handle(IPC_CHANNELS.SET_SECRET_CAPTURE, (event, active) => mainIpc.setSecretCapture(event, active));
ipcMain.handle(IPC_CHANNELS.VOICE_STEALTH_CLIPBOARD_WRITE, (event, payload) => mainIpc.voiceStealthClipboardWrite(event, payload));
const checkMacAccessibilityAccess = (): boolean =>
  PLATFORM === "darwin" && systemPreferences.isTrustedAccessibilityClient(false);
function subsystemInstallDeps(): DesktopSubsystemInstallDeps {
  return {
    log, backgroundThrottling, hostEnv, powerGuard, supervisor, mainWindow,
    getPromptBridge: () => promptBridge, getBrowserSessions: () => browserSessions, getBrowserDownloads: () => browserDownloads,
    syncTrayComputerUseFromSafety, isDevChannel: IS_DEV_CHANNEL, channel: CHANNEL,
    trustedInvoke, liveAppWindows, allAppWindows, isAppUrl, createHiddenWindow,
    isSubsystemsInstalled: () => subsystemsInstalled, applicationUrl, isDevelopment: !app.isPackaged,
    activateTrayWindow, checkMacAccessibilityAccess,
    livePermissionDockContents: () => mainIpc.livePermissionDockContents(), livePromptContents: () => mainIpc.livePromptContents(),
    reclaimRenderersOnPressure: (severity) => idleReclaim.reclaimOnMemoryPressure(severity),
    getAvailableEditors: () => externalLauncher.getAvailableEditors(),
    // Electron gives up a quit when the person stays on a page. Before the host has ended, such an answer does not stop the quit.
    dataDir: DATA_DIR, popupPreload: join(HERE, "preview", "popupPreload.cjs"), onUnloadAnswered: (leaves) => { if (!leaves && mainQuit.hasWaited()) mainQuit.bringBack(); return leaves; },
  };
}

function installSubsystems(m: Subsystems): void {
  lazy = m;
  idleReclaim = m.createIdleMemoryReclaim<Electron.IpcMainEvent>({ enabled: m.idleReclaimEnabled(process.env), log, trusted: trustedInvoke,
    sendProbe: (contents, request) => contents.send(IPC_CHANNELS.RENDERER_MEMORY_PROBE, request),
    onWindowHidden: () => desktopRuntime?.idleHeapReclaim.noteCandidate("window-hidden"), onFullReclaim: () => desktopRuntime?.idleHeapReclaim.noteCandidate("renderer-reclaimed") });
  const deps = subsystemInstallDeps();
  const early = m.buildEarlyDesktopSubsystems(m, deps);
  agentTabHost = early.agentTabHost;
  previewManager = early.previewManager;
  screenRelay = early.screenRelay;
  shellEnvironment = early.shellEnvironment;
  externalLauncher = early.externalLauncher;
  cuaSafetyBridge = early.cuaSafetyBridge;
  passkeyBridgeServer = early.passkeyBridgeServer;
  runningWorkAdapterRef = early.runningWorkAdapter;
  const {
    createDesktopUpdaterBackend,
    installMacSnapShotIpc,
    installDesktopPasskeyIpc,
    installPreviewIpc,
    installPreviewEventForwarding,
  } = m;
  desktopUpdaterBackend = createDesktopUpdaterBackend(early.updater);
  macSnapShotIpc = installMacSnapShotIpc(early.snapshot);
  desktopPasskeyController = installDesktopPasskeyIpc(early.passkey);
  const late = m.buildLateDesktopSubsystems(m, deps, previewManager, early.pageGate);
  localPreviewProtocol = late.localPreviewProtocol;
  permissionDock = late.permissionDock;
  promptBridge = late.promptBridge;
  browserDownloads = late.browserDownloads;
  browserSessions = late.browserSessions;
  desktopRuntime = late.desktopRuntime;
  docViewerIsolation = late.docViewerIsolation;
  installPreviewIpc(late.previewIpc);
  installPreviewEventForwarding(previewManager, late.forwardEvents, late.forwardExtras);
  subsystemsInstalled = true;
}

const pendingOpenUrls: string[] = [];
let handleOpenUrl = (u: string) => {
  if (classifyIncomingDeepLink(u, applicationUrl) !== null) return (pendingOpenUrls.push(u), true);
  const line = describeIncomingDeepLink(u, null, applicationUrl); if (line !== null) log(line); return false;
};
let handleOpenFile = (p: string) => validateOpenFilePath(p, PLATFORM) !== null && mainIpc.queueOpenFileBeforeReady(p);
app.on("open-url", (e, u) => { if (handleOpenUrl(u)) e.preventDefault(); });
app.on("open-file", (e, p) => { if (handleOpenFile(p)) e.preventDefault(); });
const boot = () => {
  if (!app.requestSingleInstanceLock()) { app.quit(); return; }
  if (!app.isPackaged || !hasEntry(join(userDataDir, "updates/desktop-update-install.json"))) return startWorkspace();
  void import("./updates/updateInstallRecord.ts").then((m) => m.verifyInstallOnQuit(userDataDir, app.getVersion(), process.execPath, process.env, process.pid))
    .then((action) => action === "exit" ? app.exit(0) : startWorkspace(), (e) => { log("update boot check failed: " + String(e)); app.exit(1); });
};
const startWorkspace = () => {
  crashDumps = startCrashReports({ app, crashReporter }, DATA_DIR, dataDirProblem === null); log(crashDumps.summary);
  if (crashDumps.dir !== null) {
    const dir = crashDumps.dir;
    afterFirstPaint.run("crash-dumps prune", () => void import("./app/localCrashDumpsPrune.ts").then((m) => m.pruneLocalCrashDumps(dir, { log })).catch((e: unknown) => log("crash reports: prune failed: " + String(e))));
    afterFirstPaint.run("stale-crashpad sweep", () => { sweepStaleMacCrashpadHandlers(DATA_DIR, app.getVersion(), log, PLATFORM); });
  }
  const secondInstancesBeforeBoot: string[][] = [];
  const onSecondInstance = (argv: string[]) => {
    if (openLaunchArguments(argv, mainIpc.openIncomingUrl)) return;
    const win = mainWindow();
    if (win === undefined) createWindow();
    else revealReturn(win);
  };
  app.on("second-instance", (_event, argv) => {
    if (subsystemsInstalled) onSecondInstance(argv);
    else if (secondInstancesBeforeBoot.length < mainIpc.maxQueuedEvents) secondInstancesBeforeBoot.push(argv);
  });

  void app.whenReady().then(async () => {
    try {
      const subsystems = await subsystemsLoading;
      if (subsystemsAbandoned) return;
      installSubsystems(subsystems);
    } catch (error) {
      const detail = error instanceof Error ? (error.stack ?? error.message) : String(error);
      log("desktop subsystems failed to load: " + detail);
      showStartupFailure({ app, dialog, clipboard }, DISPLAY_NAME, detail);
      return;
    }
    const { startHost, restartHost } = beginDesktopHostStart({
      log, shellEnvironment, hostEnv, externalLauncher, passkeyBridgeServer,
      shippedHostVersionReady, supervisor, mainWindow, DATA_DIR,
    });
    // Pin defaultSession to native UA and set global Chromium userAgentFallback before browser partitions start.
    lazy.applyGlobalBrowserUserAgent({ app, defaultSession: session.defaultSession, chromeVersion: process.versions.chrome });
    denyCameraInAppWindows(session.defaultSession);
    announceSavedDownloads(session.defaultSession);
    cuaSafetyBridge.start();
    logDesktopStartup({
      log, DISPLAY_NAME, versionLabel, hostBinary, HOST_PORT, DATA_DIR, hostStart,
    });
    registerDesktopProtocol(scheme, webRoot, IS_DEV_CHANNEL);
    afterFirstPaint.run("protocol-client registration", () => registerProtocolClients({ IS_DEV_CHANNEL, scheme, log }));
    afterFirstPaint.run("snapshot shortcut", () => macSnapShotIpc.syncShortcut());
    app.on("certificate-error", (event, contents, url, error, certificate, callback, isMainFrame) => {
      browserSessions.handleCertificateError(event, contents, url, error, certificate, callback, isMainFrame);
    });
    desktopUpdaterBackend.configure();
    const queuedStartupUrls = pendingOpenUrls.splice(0);
    handleOpenUrl = mainIpc.openIncomingUrl;
    handleOpenFile = mainIpc.deliverOpenFile;
    for (const url of queuedStartupUrls) mainIpc.openIncomingUrl(url);
    openLaunchArguments(process.argv, mainIpc.openIncomingUrl, true);
    if (liveAppWindows().length === 0) createWindow();
    const applicationMenuActions = desktopMenuActions({
      DISPLAY_NAME, IS_DEV_CHANNEL, desktopUpdaterBackend, lazy, startHost, restartHost,
      zoomMain, runMainContentsCommand, activateTrayWindow, mainWindow, applicationUrl, keepOnTop: mainIpc.keepOnTop,
      ...helpMenuActions({ shell, clipboard, dialog, log, dataDir: DATA_DIR, logsDir, crashDir: crashDumps.dir, window: mainWindow,
        run: () => ({ displayName: DISPLAY_NAME, versionLabel, channel: CHANNEL.channel, commit: build.commit, host: supervisor.state }) }),
    });
    refreshApplicationMenu = () => lazy.configureApplicationMenu(applicationMenuActions);
    refreshApplicationMenu();
    desktopTray = installDesktopTraySafe({
      DISPLAY_NAME, pickTrayAction, liveAppWindows, stopAllComputerUseFromMain,
      onComputerUseCleared: () => desktopTray?.updateComputerUse(null),
      activateTrayWindow, identity: CHANNEL, install: (options) => lazy.installDesktopTray(options), log,
    });
    app.once('will-quit', () => desktopTray?.destroy());
    const stopSystemWake = lazy.installDesktopSystemWake(
      powerMonitor,
      Date.now,
      (event) => {
        for (const win of allAppWindows()) { if (!win.webContents.isDestroyed() && isAppUrl(win.webContents.getURL())) win.webContents.send(IPC_CHANNELS.SYSTEM_WAKE, event); }
      },
      { onSessionLockChange: (event) => cuaSafetyBridge.handlePowerEvent(event) },
    );
    app.once("will-quit", stopSystemWake);
    for (const argv of secondInstancesBeforeBoot.splice(0)) onSecondInstance(argv);
    startHost();
  });

  app.on("activate", () => {
    startedInBackground.take();
    if (subsystemsInstalled && liveAppWindows().length === 0) createWindow();
    else if (subsystemsInstalled) {
      const win = mainWindow();
      if (win && !win.isDestroyed() && (!win.isVisible() || win.isMinimized())) reveal(win);
    }
  });
};
const ud = userDataDir, sl = join(ud, "updates/swap.lock"), go = (x: boolean) => (x ? app.exit(0) : boot());
const hasEntry = (p: string): boolean => { try { lstatSync(p); return true; } catch { return false; } };
if (dataDirProblem !== null) log("not starting: " + dataDirProblemLine(dataDirProblem));
else if (compileCache.warmMode !== null) void compileCache.warm(HERE, log).then((code) => app.exit(code));
else if (hasEntry(sl) || hasEntry(join(ud, "SingletonLock"))) {
  void import("./updates/swapBootGuardBoot.ts")
    .then((m) => go(m.guardBootDuringActiveSwapSync(ud, process.execPath, app.getVersion(), { log }).action === "exit"))
    .catch(() => go(hasEntry(sl)));
} else boot();
app.on("window-all-closed", () => { if (PLATFORM !== "darwin") app.quit(); });
// will-quit closes browser tabs (2s cap) then exits directly; a second app.quit() would be ignored.
const mainQuit = createMainQuit({
  app, dialog, log,
  isInstalled: () => subsystemsInstalled,
  classifyMacTccQuit: (e) => subsystemsInstalled ? lazy.classifyMacTccQuitEvent(e, { platform: PLATFORM, permissionGuideOpen: lazy.isPermissionGuideOpen(), appFocused: BrowserWindow.getFocusedWindow() !== null }) : { isTccQuit: false, source: "none" },
  abandonSubsystems: () => { subsystemsAbandoned = true; },
  supervisor,
  dataDir: DATA_DIR,
  appWindows: allAppWindows, leavesPopups: async () => !subsystemsInstalled || lazy.leavesPopups("quit", () => previewManager.listPopups(), true), putWindowsAway: async (windows) => subsystemsInstalled ? lazy.putWindowsAway(windows) : () => {},
  powerGuard,
  backgroundThrottling,
  updater: () => desktopUpdaterBackend,
  passkey: () => desktopPasskeyController,
  cua: () => cuaSafetyBridge,
  shell: () => shellEnvironment,
  screenRelay: () => screenRelay,
  permissionDock: () => permissionDock,
  browserDownloads: () => browserDownloads,
  macSnapShot: () => macSnapShotIpc,
  localPreview: () => localPreviewProtocol,
  previewManager: () => previewManager,
  desktopRuntime: () => desktopRuntime,
  onQuittingChange: (quitting) => agentTabHost?.setQuitting(quitting),
});
mainQuit.registerBeforeQuit();
app.on("will-quit", (event) => {
  afterFirstPaint.cancel();
  mainQuit.finishWillQuit(event);
});
registerDesktopSettingsIpc({
  ipcMain,
  trustedInvoke,
  getLazy: () => lazy,
  DATA_DIR,
  getCuaSafetyBridge: () => cuaSafetyBridge,
  log,
});
