import { desktopText, desktopPluralId, setDesktopUiStrings, DESKTOP_TEXT_EN, localizeHostBlocked, type DesktopTextId } from "./i18n/desktopText.ts";
import { isSafeModeLaunch, withSafeAppearance } from "./window/appearanceSafeMode.ts";
import type { MacPermissionTarget } from "./permissions/MacPermissionHelper.ts";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { openExternalUrlSafe } from "./shell/openExternal.ts";
// GOAT 2 Electron shell (docs/structure/10_processes.md): main owns windows only. It attaches to this
// machine's running goat2-host (host.json, one server per machine: PRD /lifecycle) or starts one as
// a separate process group, restarts it on crash, and ends it with its whole group on quit when the
// app started it (quitting ends this machine's work). An attached host is only disconnected. The
// renderer (apps/web) talks to the host directly over WebSocket; main only hands it
// {wsUrl, token, build} through the preload, never thread data.
//
// Window, menu, protocol, single-instance and recovery behaviour are lifted from GOAT v1
// apps/desktop (docs/PROVENANCE.md, "apps/desktop" rows); host supervision is new (hostSupervisor.ts).
import { accessSync, constants as fsConstants, existsSync, lstatSync, mkdirSync } from "node:fs";
import { homedir, release as osRelease } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  app,
  BrowserWindow,
  clipboard,
  ClipboardItem,
  crashReporter,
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
// Types only: the tray payload parser and the emergency stop load with the subsystems (lazy.*), see mainSubsystems.ts.
import type { parseTrayMenuPayload, TrayAction, TrayComputerUse } from "./tray/trayMenuPayload.ts";
import type { StopComputerUseOutcome } from "./tray/stopComputerUse.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";
import { applyHostMallocEnv } from "./backend/hostMallocEnv.ts";
import { hostLaunch } from "./backend/hostLaunch.ts";
import {
  classifyIncomingDeepLink,
  registerDefaultProtocolClients,
  validateOpenFilePath,
  type DesktopThreadDeepLink,
} from "./app/deepLinks.ts";
import {
  DesktopPowerGuard,
  isPowerSaveBlockMode,
  validatePowerSaveKey,
} from "./app/DesktopPowerGuard.ts";
import { RotatingLogFile } from "./app/RotatingLogFile.ts";
import { DATA_DIR_EXIT_CODE, dataDirProblemLine, prepareDesktopDataDir, type DataDirProblem } from "./app/dataDirBootstrap.ts";
import { buildDesktopDiagnostics, countCrashReports, readLogFileTail } from "./app/desktopDiagnostics.ts";
import { showFatalStartupError, type FatalStartupDialogDeps } from "./app/fatalStartupDialog.ts";
import { crashDumpsDir, startLocalCrashDumps } from "./app/localCrashDumps.ts";
import {
  getDesktopUrlForScheme,
  registerDesktopProtocol,
  registerDesktopSchemePrivilegesSync,
} from "./electron/ElectronProtocol.ts";
import {
  desktopChannelIdentity,
  resolveDesktopBuildChannel,
  resolveDesktopDataDir,
  resolveDesktopHostPort,
} from "./app/desktopChannel.ts";
import * as DesktopAppSettings from "./settings/DesktopAppSettings.ts";
import { dropSshSessionEnvironment } from "./shell/sshSessionEnvironment.ts";
import {
  attachDevToolsCloseShortcut,
  configureApplicationMenu,
  type MainWindowContentsCommand,
  type MainWindowZoomDirection,
} from "./window/DesktopApplicationMenu.ts";
import {
  getInitialWindowBackgroundColor,
  getWindowTitleBarOptions,
  readWindowBackground,
  rememberWindowBackground,
  syncMacosWindowButtons,
} from "./window/DesktopWindowAppearance.ts";
import {
  MIN_MAIN_WINDOW_HEIGHT,
  MIN_MAIN_WINDOW_WIDTH,
  normalBoundsOnWindowDisplay,
  resolveInitialMainWindowBounds,
} from "./window/mainWindowPlacement.ts";
import { createMainWindowNavigationGuard, isSameOriginRendererNavigation } from "./window/rendererNavigation.ts";
import { createBackgroundThrottlingController } from "./window/backgroundThrottling.ts";
import { mainWindowWebPreferences } from "./window/mainWindowWebPreferences.ts";
import { idleReclaimEnabled } from "./window/idleMemoryReclaim.ts";
import { createIdleMemoryReclaim } from "./window/idleMemoryReclaimWindow.ts";
import { skippedMainCompileCache, startMainCompileCache } from "./runtime/compileCache.ts";
import type { BrowserPermissionResponseDecision } from "./preview/BrowserPermissions.ts";
import {
  PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL,
  PREVIEW_PERMISSION_DOCK_READY_CHANNEL,
  PREVIEW_PERMISSION_LIST_CHANNEL,
  PREVIEW_PERMISSION_REQUEST_CHANNEL,
  PREVIEW_PERMISSION_RESPOND_CHANNEL,
  PREVIEW_PERMISSION_SETTLED_CHANNEL,
  PREVIEW_PROMPT_READY_CHANNEL,
  PREVIEW_PROMPT_REQUEST_CHANNEL,
  PREVIEW_PROMPT_SETTLED_CHANNEL,
} from "./preview/channels.ts";
import { LOCAL_PREVIEW_CUSTOM_SCHEME } from "./preview/localPreviewScheme.ts";
import type { ScreenRelayTarget } from "./screen/ScreenRelay.ts";
import {
  inspectorAllowed,
  installInspectorGuard,
  publishInspectorDecision,
  scrubNodeOptions,
} from "./inspectorGuard.ts";
import type { InstallChoice } from "./updates/DesktopUpdates.ts";
import { backgroundRelaunch } from "./updates/updatePresence.ts";
import { hostEndpointOf } from "./app/hostEndpoint.ts";
import { appOwnerId } from "./app/appOwnerId.ts";
import { readBuildInfo, versionLabelOf } from "./app/readBuildInfo.ts";
import { hostReady, windowTitle } from "./app/hostWindowTitle.ts";
import { createScreenRelayTargetLookup } from "./app/screenRelayTarget.ts";
import {
  attachMacSwipe,
  attachMainWindowBounds,
  attachMainWindowNavigation,
  attachPreviewWebviews,
  displayBounds,
  reveal as revealWindow,
  zoomMain as zoomMainWindow,
} from "./window/attachMainWindow.ts";
import { createDevelopmentLoadController, createRendererRecovery } from "./window/rendererLoadPolicy.ts";
import { createTrustedInvoke } from "./window/appWindowTrust.ts";
import type { DesktopSubsystemInstallDeps } from "./mainSubsystemInstall.ts";
import { createMainQuit } from "./mainQuit.ts";
import { createMainIpcHandlers } from "./mainIpcHandlers.ts";
import { beginDesktopHostStart, configurePreReadyDesktopIdentity, desktopMenuActions, installDesktopTraySafe, logDesktopStartup, protocolClientOptions, setDesktopAboutPanel } from "./mainReady.ts";
import { desktopSettingsDeps } from "./mainSettingsBridge.ts";
import { desktopAppUserModelId } from "./notifications/desktopPlatformIdentity.ts";
import { resolveShippedHostVersion } from "./app/shippedHostVersion.ts";
import { createAfterFirstPaint, FIRST_PAINT_CAP_MS } from "./app/afterFirstPaint.ts";
import { createAppWindowLoader } from "./window/appWindowLoader.ts";

// SB-02 (P4-A2): the subsystems that serve windows, the tray, the built-in browser and later requests (updates,
// snapshot, passkeys, screen relay, computer-use safety, permission guide, editors, CLI links, the login-shell probe)
// load from their own chunk (mainSubsystems.ts), so the boot chunk stays small. The import starts below, as soon as the
// compile cache is on (Perf-R1), while Electron initialises; whenReady awaits it and runs installSubsystems() before the tray, the menu or any window
// exists, so every IPC handler the installers register is in place before a renderer can call it
// (startupImportGraph.test.ts, scripts/bundle-main.test.ts).
type Subsystems = typeof import("./mainSubsystems.ts");
/** True once installSubsystems() ran: the objects below exist. Before that no window, tray or host start exists. */
let subsystemsInstalled = false;
/** Set when the app quits before the subsystems were installed: whenReady then installs nothing and opens no window. */
let subsystemsAbandoned = false;
let lazy!: Subsystems;
let previewManager!: ReturnType<Subsystems["createPreviewManager"]>;
let screenRelay!: ReturnType<Subsystems["createScreenRelay"]>;
let shellEnvironment!: InstanceType<Subsystems["DesktopShellEnvironment"]>;
let externalLauncher!: ReturnType<Subsystems["createExternalLauncher"]>;
let cuaSafetyBridge!: ReturnType<Subsystems["createCuaSafetyBridge"]>;
let passkeyBridgeServer!: InstanceType<Subsystems["PasskeyBridgeServer"]>;
let desktopUpdaterBackend!: ReturnType<Subsystems["createDesktopUpdaterBackend"]>;
let macSnapShotIpc!: ReturnType<Subsystems["installMacSnapShotIpc"]>;
let desktopPasskeyController!: ReturnType<Subsystems["installDesktopPasskeyIpc"]>;
let localPreviewProtocol!: ReturnType<Subsystems["createLocalPreviewProtocol"]>;
let permissionDock!: ReturnType<Subsystems["createBrowserPermissionDockBridge"]>;
let promptBridge!: ReturnType<Subsystems["createBrowserPromptBridge"]>;
let browserDownloads!: ReturnType<Subsystems["createBrowserDownloadManager"]>;
let browserSessions!: ReturnType<typeof lazy.createBrowserSessionManager<Electron.Session>>;

const HERE = dirname(fileURLToPath(import.meta.url));
// An app opened over SSH on macOS (`open -a` from an SSH login) still runs in the local GUI session:
// drop the SSH session variables before anything copies process.env (host env, login-shell probe,
// helpers), so no child takes this app for an SSH session (goat-si/goat#3710). Logged below.
const droppedSshSessionNames = dropSshSessionEnvironment(process.env, process.platform);
const REPO_ROOT = resolve(HERE, "../../..");
// The build channel is stamped into build-info.json when the app is packaged (scripts/build-dev-app.sh
// --channel); unpackaged runs and bundles without a stamp are Dev (apps/desktop/src/app/desktopChannel.ts).
// Without build-info.json (an unpackaged checkout) git describes it in the background (P4-A): the title, About and
// goat2:host-info show "unknown" until it answers, and git never holds the first window back.
let build = readBuildInfo(REPO_ROOT, app.getAppPath(), (described) => {
  build = described;
  versionLabel = versionLabelOf(described);
  log(`checkout described by git: ${versionLabel}`);
  updateTitles(supervisor.state);
  if (app.isReady()) setDesktopAboutPanel(DISPLAY_NAME, versionLabel);
});
const CHANNEL = desktopChannelIdentity(resolveDesktopBuildChannel(build.channel));
/** Shown in the menu, About and the title bar. */
const DISPLAY_NAME = CHANNEL.displayName;
// v1 DesktopAppIdentity.configure: the runtime name has no parentheses, because Electron keeps
// them in its User-Agent token, which breaks Turnstile in browser sessions.
const RUNTIME_APP_NAME = CHANNEL.runtimeAppName;
// Dev, Nightly, and Release (stable) each use their own renderer scheme (goat2-dev / goat2-nightly / goat2),
// never v1's goat / goat-dev, and none steals v1's goat-thread links while coexisting (deepLinks.ts).
// Dev uses the dev update channel; Nightly is locked to nightly; Release defaults to latest (updates/updateChannels.ts).
const IS_DEV_CHANNEL = CHANNEL.channel === "dev";
// Dev build identity (docs/structure/10_processes.md): own data dir and host port, nothing shared with GOAT v1.
// Absolute once, here: the host's env, its cwd and the host.json look-up must name the same folder
// (a relative GOAT2_DATA_DIR with cwd=DATA_DIR would put host.json one level deeper).
const DATA_DIR = resolveDesktopDataDir(CHANNEL, process.env, homedir());
const HOST_PORT = resolveDesktopHostPort(CHANNEL, process.env);
const logsDir = join(DATA_DIR, "logs");
// #5639: GOAT must be able to write to its data folder before anything below writes there. A folder it cannot use
// (read-only, wrong owner, a full disk) used to throw from this module's evaluation, which leaves Electron running with
// no window, no dialog and nothing on stderr. Now the run says why (stderr at once, a dialog at ready) and exits 78;
// every later write to the folder below is skipped, and nothing at module scope throws on this path, so ready fires.
const dataDirProblem = prepareDesktopDataDir({ dataDir: DATA_DIR, logsDir, pid: process.pid });
if (dataDirProblem !== null) failStartupOnDataDir(dataDirProblem);
// Used once ready (after this module finished), by the data folder check above and the subsystem load below.
const fatalDialogDeps: FatalStartupDialogDeps = {
  showMessageBoxSync: (options) => dialog.showMessageBoxSync({ ...options, buttons: [...options.buttons] }),
  writeClipboard: (text) => clipboard.writeText(text),
  writeStderr: (line) => void process.stderr.write(line + "\n"),
  exit: (code) => app.exit(code),
};
function failStartupOnDataDir(problem: DataDirProblem): void {
  process.stderr.write(dataDirProblemLine(problem) + "\n");
  // A ready that never comes still ends the run.
  const fallback = setTimeout(() => app.exit(DATA_DIR_EXIT_CODE), 30_000);
  const [title, help]: [DesktopTextId, DesktopTextId] =
    problem.kind === "unwritable" ? ["dataDirUnwritable", "dataDirUnwritableHelp"]
      : problem.kind === "full" ? ["dataDirFull", "dataDirFullHelp"]
        : ["dataDirFailed", "dataDirFailedHelp"];
  void app.whenReady().then(
    () => {
      clearTimeout(fallback);
      showFatalStartupError(fatalDialogDeps, {
        title: DISPLAY_NAME,
        message: desktopText(title),
        detail: [problem.path, desktopText(help), problem.message].join("\n\n"),
        quitLabel: desktopText("residencyQuit"),
        copyLabel: desktopText("copyDetails"),
        exitCode: DATA_DIR_EXIT_CODE,
      });
    },
    () => app.exit(DATA_DIR_EXIT_CODE),
  );
}
// Before ready (v1 ElectronProtocol: registerSchemesAsPrivileged must run during bootstrap).
registerDesktopSchemePrivilegesSync([LOCAL_PREVIEW_CUSTOM_SCHEME]);
configurePreReadyDesktopIdentity(RUNTIME_APP_NAME, CHANNEL);
app.setPath("userData", join(DATA_DIR, "desktop"));
// #5631: crash reports stay on this machine in <data dir>/crashes (crashDumps after userData, both before ready).
const crashDumps = dataDirProblem === null
  ? startLocalCrashDumps({
    mkdir: (path) => mkdirSync(path, { recursive: true }),
    setCrashDumpsPath: (path) => app.setPath("crashDumps", path),
    startCrashReporter: (options) => crashReporter.start(options),
  }, DATA_DIR)
  : { dir: null, summary: "crash reports: not started (the data folder cannot be used)" };
// Perf-R1/P14-7: Node's compile cache is on (and seeded from a shipped prepared cache) before the first lazy chunk loads.
const compileCache = dataDirProblem !== null
  ? skippedMainCompileCache("the data folder cannot be used")
  : startMainCompileCache({ platform: process.platform, homeDir: homedir(), bundleId: CHANNEL.bundleId,
    userDataDir: app.getPath("userData"), version: app.getVersion(), commit: build.commit, env: process.env,
    resourcesDir: app.isPackaged ? process.resourcesPath : null, distDir: HERE });
const subsystemsLoading: Promise<Subsystems> = import("./mainSubsystems.ts");
// Handled here until whenReady awaits it; a failed load is reported there.
subsystemsLoading.catch(() => undefined);
let versionLabel = versionLabelOf(build);
const startedInBackground = backgroundRelaunch(process.argv);
const hostExeName = process.platform === "win32" ? "goat2-host.exe" : "goat2-host";
const hostBinary = app.isPackaged
  ? join(process.resourcesPath, "bin", hostExeName)
  : (process.env.GOAT2_HOST_BIN ?? join(REPO_ROOT, "target", "debug", hostExeName));
// macOS: the host starts through the background "<App> Host.app" launcher, so programs it starts never
// take this app's identity (and Dock icon) on macOS 27 (backend/hostLaunch.ts).
const hostStart = hostLaunch({
  platform: process.platform,
  packaged: app.isPackaged,
  hostBinary,
  execPath: process.execPath,
  isExecutable: (path) => {
    try {
      accessSync(path, fsConstants.X_OK);
      return true;
    } catch {
      return false;
    }
  },
});
const webRoot = app.isPackaged
  ? join(app.getAppPath(), "web")
  : (process.env.GOAT2_WEB_DIST ?? join(REPO_ROOT, "apps", "web", "dist"));
const scheme = CHANNEL.scheme;
const baseApplicationUrl =
  !app.isPackaged && process.env.GOAT2_WEB_URL ? process.env.GOAT2_WEB_URL : getDesktopUrlForScheme(scheme);
// `--safe-mode`: start with the default look (no custom theme or layout) before any custom style loads.
const applicationUrl = isSafeModeLaunch(process.argv) ? withSafeAppearance(baseApplicationUrl) : baseApplicationUrl;
const windowStateFile = join(app.getPath("userData"), "window-state.json");
const windowBackgroundFile = join(app.getPath("userData"), "window-background.json"); // the page's theme colour, kept
// <dataDir>/logs has a 100 MB budget (owner 2026-11-29, PRD perf.md). This file sets the app's share:
// desktop.log keeps 1 rotated copy and host.log (the host's stdout/stderr) 4, at 10 MiB each (v1
// DESKTOP_LOG_FILE_MAX_BYTES), 70 MiB. The host's own logs are budgeted at 18 MiB (its rotation sizes:
// stalls.ndjson 2 x 8 MiB in stall.rs, codex-diagnostics.ndjson 2 x 1 MiB in engine/codex.rs; how it
// keeps to them is the host's). Budgeted total 88 MiB (about 92 MB); a fifth host.log copy would make
// 98 MiB (102.8 MB). A budget, not a guarantee: e.g. an older rotation that cannot be deleted at start
// is left in place (v1 prune rule).
const desktopLog = new RotatingLogFile(join(logsDir, "desktop.log"), { maxFiles: 1 });
const hostLog = new RotatingLogFile(join(logsDir, "host.log"), { maxFiles: 4 });
const log = (line: string) => desktopLog.write(`${new Date().toISOString()} ${line}\n`);
log(compileCache.summary);
log(crashDumps.summary);
if (droppedSshSessionNames.length > 0) {
  log(`opened from an SSH session: removed ${droppedSshSessionNames.join(", ")} from this app's environment`);
}

// No inspector from other processes (owner 2026-11-30): see inspectorGuard.ts.
{
  const inspectorOk = inspectorAllowed(process.env, build, app.isPackaged);
  installInspectorGuard(process, inspectorOk, log);
  publishInspectorDecision(process.env, inspectorOk);
  const scrubbed = scrubNodeOptions(process.env, inspectorOk, app.isPackaged);
  if (scrubbed === "all")
    log("NODE_OPTIONS is not honoured by a packaged build: removed for the host and its helpers");
  else if (scrubbed === "inspector")
    log("NODE_OPTIONS asked for a Node inspector: removed for the host and its helpers (no inspector)");
}

// Lane P3-B / W2-H: the built-in browser (docs/structure/10_processes.md proposal: main also runs the browser
// manager, and each open browser tab is one sandboxed <webview> guest with preview/guestPreload.cjs). Guests run
// only in registered BrowserSession partitions (default, profile, or ephemeral incognito; will-attach-webview refuses
// any unrecognized or unregistered partition).
const GUEST_PRELOAD = join(HERE, "preview", "guestPreload.cjs");
const backgroundThrottling = createBackgroundThrottlingController({ log });
/** The relay credential read for one server start (host.json is read once per start, not per state change). */
const screenRelayTarget = createScreenRelayTargetLookup(DATA_DIR);

const appWindows = new Set<BrowserWindow>();
const liveAppWindows = (): BrowserWindow[] => [...appWindows].filter((win) => !win.isDestroyed());
// P4-A: every app window loads the moment it is created; the host's authenticated endpoint reaches its page over
// goat2:host-endpoint-changed (only a page on the app's origin, in the window's top frame, gets it), never a reload.
const windowLoader = createAppWindowLoader<BrowserWindow>({
  // Thread popouts (P15) are app windows on their own page: they get endpoint changes the same way.
  windows: () => [...liveAppWindows(), ...mainIpc.threadPopoutWindows()],
  applicationUrl,
  isTrusted: (win) => !win.webContents.isDestroyed() && isAppUrl(win.webContents.getURL()),
  sendEndpoint: (win, endpoint) => win.webContents.send(IPC_CHANNELS.HOST_ENDPOINT_CHANGED, endpoint),
  log,
});

// The host's environment: what the app inherited (launchd's minimal one when opened from Finder) plus
// the person's login-shell PATH and friends (v1 DesktopShellEnvironment), so the host and the agent
// CLIs it starts are found. The shell environment rewrites only its own names in this object; every
// host spawn reads it, so a refresh reaches the next start.
const hostEnv: NodeJS.ProcessEnv = {
  ...process.env,
  GOAT2_DATA_DIR: DATA_DIR,
  GOAT2_HOST_PORT: String(HOST_PORT),
  // The host makes the UI token per server start and writes it to host.json (0600); the
  // supervisor reads it there, for a host it started and for one it attaches to.
  GOAT2_HOST_OWNER: "app",
  GOAT2_SHELL_ENV: "desktop",
  // This app's id (one per data dir, kept in its settings): the host records it (host.json, /health, server-owner.log), so a later
  // run of this app can prove a running host is its own before "Restart GOAT host" replaces it.
  // appOwnerId() writes to the data folder: not on a run that cannot use it (#5639), which never starts a host.
  GOAT2_APP_OWNER_ID: dataDirProblem === null ? appOwnerId() : "",
};
delete hostEnv.GOAT2_HOST_TOKEN;
const bench = startMainBench(process.env, hostEnv, log); // Part 14 ademark bench mode (bench/mainBench.ts): null unless asked for

const powerGuard = new DesktopPowerGuard({ powerSaveBlocker, log });
let syncTrayComputerUseFromSafety: (() => void) | undefined;

// The shipped host's version comes from build-info.json (packaged builds); only a dev checkout without it asks
// `goat2-host version`, asynchronously (app/shippedHostVersion.ts). Host starts wait for it; windows never do.
let expectedHostVersion: string | null = null;
const shippedHostVersionReady: Promise<void> = resolveShippedHostVersion({ build, hostBinary }).then((shipped) => {
  expectedHostVersion = shipped.version;
  log(`shipped host version: ${shipped.version ?? "unknown"} (${shipped.source})`);
});
let cliShimSynced = false;
// SB-01: startup work the first frame does not need (the CLI shim sync, protocol-client registration) runs after the
// first app window painted, or FIRST_PAINT_CAP_MS after it was created when it never does. The updater is configured
// at once: a renderer's newer-host check may ask it to check before the first paint, and its startup check already
// waits STARTUP_DELAY (updates/DesktopUpdates.ts); configure() itself only starts asynchronous I/O.
const afterFirstPaint = createAfterFirstPaint({
  capMs: FIRST_PAINT_CAP_MS,
  now: () => performance.now(),
  setTimer: (callback, ms) => setTimeout(callback, ms),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  defer: (callback) => setImmediate(callback),
  log,
});
afterFirstPaint.run("compile-cache prune", () => compileCache.prune(log));
/**
 * Once per run, when the host is ready: point ~/.local/bin/{goat2,goat2-host,goat2-pen} at this app's bundled
 * binaries (packaged macOS only; Dev never takes links from Nightly or Release, regular files and a running service
 * host are left alone) and log what it changed or could not change (cliShim.ts syncCliShimsAtStartup). It reads the
 * regular-file shims' versions as background children, then syncs with small file operations; it still waits for the
 * first window's paint (afterFirstPaint): a host that is already running is ready within milliseconds, while the page
 * is still loading.
 */
// _readyState: the state that made the host ready; the deferred sync reads supervisor.state when it runs instead.
function syncCliShimsOnce(_readyState?: HostState): void {
  // The host starts only after installSubsystems() (whenReady), which loads cliShim.ts.
  if (cliShimSynced || !subsystemsInstalled) return;
  cliShimSynced = true;
  afterFirstPaint.run("cli-shim sync", () => {
    void lazy.syncCliShimsAtStartup({
      packaged: app.isPackaged,
      platform: process.platform,
      channel: CHANNEL.channel,
      resourcesPath: process.resourcesPath,
      homeDir: homedir(),
      expectedVersion: expectedHostVersion,
      // Read when the sync runs (after its background version reads): the host may have been replaced or stopped
      // since it was first ready.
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
  prepareSpawnEnv: (env) => applyHostMallocEnv(env, process.platform),
  cwd: DATA_DIR,
  dataDir: DATA_DIR,
  // Read at each attach: set by shippedHostVersionReady, which every host start waits for.
  get expectedVersion() {
    return expectedHostVersion;
  },
  autoReplaceOwnerId: hostEnv.GOAT2_APP_OWNER_ID ?? "",
  healthUrl: (announce) => `http://127.0.0.1:${announce.port ?? HOST_PORT}/health`,
  // Host starts wait for installSubsystems() (whenReady); null only if a start could ever come first.
  getPasskeyBridgeConnection: () => (subsystemsInstalled ? passkeyBridgeServer.getConnection() : null),
  output: hostLog,
  log,
  onState: (state) => {
    updateTitles(state);
    if (hostReady(state)) syncCliShimsOnce(state);
    // Windows loaded when they were created; the host's endpoint reaches them in place, never by a reload.
    windowLoader.publish(hostEndpointOf(state));
    // A state change before installSubsystems() (a quit before ready) has no relay or safety bridge to tell.
    if (subsystemsInstalled) {
      screenRelay.update(screenRelayTarget(state));
      cuaSafetyBridge.updateHost(
        hostReady(state) && state.token
          ? { port: state.announce?.port ?? HOST_PORT, token: state.token }
          : null,
      );
    }
    runningWorkAdapterRef?.notifyHostStateChange();
  },
});

function updateTitles(state: HostState): void {
  const title = windowTitle(state, { displayName: DISPLAY_NAME, versionLabel });
  for (const win of liveAppWindows()) win.setTitle(title);
}

// Help menu (#5631): the folders a bug report needs and a redacted summary of this run.
function openFolderFromMenu(dir: string): void {
  try {
    mkdirSync(dir, { recursive: true });
  } catch {
    // openPath says why below
  }
  void shell.openPath(dir).then((failure) => {
    if (failure) log("help menu: could not open " + dir + ": " + failure);
  });
}

function copyDesktopDiagnostics(): void {
  const state = supervisor.state;
  clipboard.writeText(buildDesktopDiagnostics({
    displayName: DISPLAY_NAME,
    versionLabel,
    channel: CHANNEL.channel,
    commit: build.commit,
    platform: process.platform,
    osRelease: osRelease(),
    arch: process.arch,
    versions: { electron: process.versions.electron, chrome: process.versions.chrome, node: process.versions.node },
    dataDir: DATA_DIR,
    homeDir: homedir(),
    hostPhase: state.phase,
    hostLastError: state.lastError ?? state.lastExit ?? null,
    // The status only: the endpoint itself holds the host's token.
    endpointStatus: hostEndpointOf(state).status,
    crashReports: countCrashReports(crashDumps.dir ?? crashDumpsDir(DATA_DIR)),
    logTail: readLogFileTail(join(logsDir, "desktop.log")),
  }));
  const box = { type: "info" as const, message: desktopText("diagnosticsCopied"), detail: desktopText("diagnosticsCopiedDetail"), buttons: [desktopText("ok")] };
  const win = mainWindow();
  void (win ? dialog.showMessageBox(win, box) : dialog.showMessageBox(box));
}

const isAppUrl = (url: string | undefined) =>
  url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url });

// v1 ElectronShell.parseSafeExternalUrl: only web links leave the app into the OS default browser.
function openExternalIfSafe(url: unknown): Promise<boolean> {
  // A refused launch is logged (origin and error kind only): sign-in in the OS browser otherwise fails with no trace.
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
    event.sender.on('did-start-loading', gone);
    event.sender.once('destroyed', gone);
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
  // B-F13: Route tray emergency stop through cuaSafetyBridge HTTP (/lifecycle/cua/emergency-stop)
  // first; fall back to direct host WS stop only if the bridge has no attached host.
  const bridgeStopped = await cuaSafetyBridge.emergencyStop("Stopped from desktop tray");
  const outcome: StopComputerUseOutcome = bridgeStopped
    ? { ok: true }
    : await lazy.stopComputerUseOnHost({
        target: lazy.resolveHostEmergencyStopTarget(supervisor.state, () => readHostRecord(DATA_DIR)),
        log,
      });
  if (outcome.ok) {
    lastActiveTrayComputerUse = null;
    // Drop the stop entry now: open windows send a fresh menu only on their next state change, and the
    // cached per-window menus would otherwise bring the stale entry back as a fallback.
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
    // Fall back to a native error dialog if notifications fail.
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

function reveal(win: BrowserWindow): void {
  revealWindow(win, (target) => backgroundThrottling.reconcile(target));
}

function zoomMain(direction: MainWindowZoomDirection): void {
  zoomMainWindow(direction, mainIpc.frontAppWindow());
}

function runMainContentsCommand(command: MainWindowContentsCommand): void {
  const contents = mainIpc.frontAppWindow()?.webContents;
  if (contents === undefined || contents.isDestroyed()) return;
  if (command === "reload") contents.reload();
  else if (command === "forceReload") contents.reloadIgnoringCache();
  else contents.toggleDevTools();
}

function createWindow(): BrowserWindow {
  const saved = DesktopAppSettings.readMainWindowState(windowStateFile);
  const initialBounds = resolveInitialMainWindowBounds(saved.mainWindowBounds, displayBounds(log));
  const shouldUseDarkColors = nativeTheme.shouldUseDarkColors;
  const win = new BrowserWindow({
    ...initialBounds,
    minWidth: MIN_MAIN_WINDOW_WIDTH,
    minHeight: MIN_MAIN_WINDOW_HEIGHT,
    show: false,
    autoHideMenuBar: true,
    ...(process.platform === "darwin" ? { disableAutoHideCursor: true } : {}),
    // Windows/Linux take the window icon from here (macOS uses the bundle's goat2.icns); assets/goat2.
    ...(process.platform !== "darwin" && existsSync(join(HERE, "..", "icon.png")) ? { icon: join(HERE, "..", "icon.png") } : {}),
    backgroundColor: getInitialWindowBackgroundColor(shouldUseDarkColors, isSafeModeLaunch(process.argv) ? null : readWindowBackground(windowBackgroundFile)),
    title: windowTitle(supervisor.state, { displayName: DISPLAY_NAME, versionLabel }),
    ...getWindowTitleBarOptions(shouldUseDarkColors, process.platform),
    webPreferences: mainWindowWebPreferences(join(HERE, "preload.cjs")),
  });
  appWindows.add(win);
  rememberWindowBackground(win.webContents, windowBackgroundFile, () => nativeTheme.shouldUseDarkColors, log);
  // The first window starts the first-paint cap; its ready-to-show opens the gate (SB-01).
  afterFirstPaint.arm();
  attachDevToolsCloseShortcut(win.webContents, process.platform);
  backgroundThrottling.attachWindow(win, { observeClose: false });
  mainIpc.threadPopoutsMainWindowChanged();
  idleReclaim.attach(win);
  const contentsId = win.webContents.id;
  win.once("closed", () => {
    appWindows.delete(win);
    backgroundThrottling.detachWindow(win);
    powerGuard.releaseOwner(contentsId);
    // P15: thread popouts never outlive the main window (the next one starts without them).
    mainIpc.closeThreadPopouts();
  });
  attachPreviewWebviews(win, {
    guestPreload: GUEST_PRELOAD,
    log,
    browserSessions,
    installGuestContextMenu: (owner, contents, write) => lazy.installGuestContextMenu(owner, contents, write),
    previewManager,
  });
  win.once("ready-to-show", () => {
    afterFirstPaint.painted("ready-to-show");
    // After an automatic update the swap helper relaunched this app in the background: show the first window
    // without taking focus (os-side-effects.md OS-FOCUS). Later windows and the person's clicks reveal as usual.
    if (startedInBackground.take()) {
      win.showInactive();
      if (saved.mainWindowMaximized) win.maximize();
      backgroundThrottling.reconcile(win);
      return;
    }
    if (saved.mainWindowMaximized) win.maximize();
    reveal(win);
  });

  attachMainWindowNavigation(win, { isAppUrl, openExternalIfSafe, log });
  win.webContents.on("input-event", (_event, input) => {
    if (win.isDestroyed()) return;
    if (input.type === "gestureScrollEnd") {
      win.webContents.send(IPC_CHANNELS.TRACKPAD_SCROLL_END);
    }
  });
  win.webContents.on("will-prevent-unload", (e) => { if (subsystemsInstalled && desktopUpdaterBackend.isQuittingForUpdate()) e.preventDefault(); });
  win.on("focus", () => { if (subsystemsInstalled) desktopUpdaterBackend.checkBundleUnlinked(); });
  win.webContents.on("zoom-changed", (_event, direction) => {
    if (!win.isDestroyed()) zoomMain(direction);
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
    // Linux can miss ready-to-show (v1 DesktopWindow.ts:822-824). Only ready-to-show, or did-finish-load on Linux, opens the gate.
    if (process.platform === "linux") afterFirstPaint.painted("did-finish-load");
    developmentLoad.noteSuccessfulAppLoad();
    if (process.platform === "darwin") syncMacosWindowButtons(win);
    desktopUpdaterBackend.ipc.syncTarget(win.webContents);
    desktopPasskeyController.syncTarget(win.webContents);
  });
  win.webContents.on("did-fail-load", (_event, errorCode, errorDescription, validatedURL, isMainFrame) => {
    developmentLoad.failed(errorCode, errorDescription, validatedURL, isMainFrame);
  });
  win.on("closed", () => developmentLoad.dispose());
  attachMacSwipe(win);
  const planRendererRecovery = createRendererRecovery(log);
  win.webContents.on("render-process-gone", (_event, details) => {
    const reloadInMs = planRendererRecovery(details, win.isDestroyed());
    if (reloadInMs === null) return;
    setTimeout(() => {
      if (!win.isDestroyed()) win.webContents.reload();
    }, reloadInMs);
  });
  attachMainWindowBounds(win, { windowStateFile, log, displayBounds: () => displayBounds(log) });
  windowLoader.load(win);
  return win;
}

ipcMain.on(IPC_CHANNELS.HOST_INFO, (event) => {
  const frame = event.senderFrame;
  if (frame === null || frame.parent !== null || !isAppUrl(frame.url)) {
    log(`refused host info to ${frame?.url ?? "unknown frame"}`);
    event.returnValue = { wsUrl: null, token: null, build: null };
    return;
  }
  // build: the Dev UI shows it in the top bar so the running version is unmistakable (owner 2026-11-28).
  // The endpoint is the current one; later changes arrive as goat2:host-endpoint-changed (window/appWindowLoader.ts).
  const endpoint = hostEndpointOf(supervisor.state);
  event.returnValue = {
    wsUrl: endpoint.wsUrl,
    token: endpoint.token,
    status: endpoint.status,
    ...(endpoint.serviceVersion !== undefined ? { serviceVersion: endpoint.serviceVersion } : {}), ...(endpoint.reason !== undefined ? { reason: endpoint.reason } : {}),
    ...(endpoint.reasonKind !== undefined ? { reasonKind: endpoint.reasonKind, port: endpoint.port } : {}),
    build: { commit: build.commit, branch: build.branch, builtAt: build.builtAt, dirty: build.dirty },
    ...bench?.hostInfo(),
  };
});

// P5-N notifications & trusted desktop bridges: only a live app window's (the main window's or a thread popout's) own
// current top frame on the app's origin is trusted (window/appWindowTrust.ts).
const trustedInvoke = createTrustedInvoke({
  windowOf: (contents) => BrowserWindow.fromWebContents(contents),
  isAppWindow: (win) => appWindows.has(win) || mainIpc.isThreadPopout(win),
  isAppUrl,
});
// Perf-R1: idle memory reclaim of app windows, fed only by trusted top frames (window/idleMemoryReclaimWindow.ts).
const idleReclaim = createIdleMemoryReclaim<Electron.IpcMainEvent>({ enabled: idleReclaimEnabled(process.env), log, trusted: trustedInvoke,
  sendProbe: (contents, request) => contents.send(IPC_CHANNELS.RENDERER_MEMORY_PROBE, request) });
ipcMain.on(IPC_CHANNELS.RENDERER_ACTIVITY, (event, payload: unknown) => idleReclaim.activity(event, payload));
ipcMain.on(IPC_CHANNELS.BENCH_RENDERER, (event, payload: unknown) => bench?.report(event, payload, trustedInvoke));
ipcMain.on(IPC_CHANNELS.RENDERER_MEMORY_SAMPLE, (event, payload: unknown) => idleReclaim.sample(event, payload));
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
  localPreviewProtocol: () => localPreviewProtocol,
  externalLauncher: () => externalLauncher,
  lazy: () => lazy,
  powerGuard: () => powerGuard,
  openExternalIfSafe,
  liveAppWindows,
  isAppUrl,
  mainWindow,
  createWindow,
  windowLoader: () => windowLoader,
  threadPopoutWindow: { preload: join(HERE, "preload.cjs"), windowBackgroundFile, safeMode: isSafeModeLaunch(process.argv),
    icon: process.platform !== "darwin" && existsSync(join(HERE, "..", "icon.png")) ? join(HERE, "..", "icon.png") : undefined },
  reveal,
  subsystemsInstalled: () => subsystemsInstalled,
  applicationUrl,
  appUserModelId: desktopAppUserModelId(CHANNEL),
  notificationIcon:
    process.platform === "linux" && existsSync(join(HERE, "..", "icon.png")) ? join(HERE, "..", "icon.png") : undefined,
});
ipcMain.on(IPC_CHANNELS.UI_STRINGS, (event, payload) => mainIpc.onUiStrings(event, payload));
ipcMain.on(PREVIEW_PERMISSION_DOCK_READY_CHANNEL, (event, payload) => mainIpc.onPermissionDockReady(event, payload));
ipcMain.on(PREVIEW_PROMPT_READY_CHANNEL, (event, payload) => mainIpc.onPromptReady(event, payload));
ipcMain.handle(PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL, (event, payload) => mainIpc.createLocalFileUrl(event, payload));
ipcMain.handle(PREVIEW_PERMISSION_RESPOND_CHANNEL, (event, payload) => mainIpc.respondPermission(event, payload));
ipcMain.handle(PREVIEW_PERMISSION_LIST_CHANNEL, (event) => mainIpc.listPermissions(event));
ipcMain.handle(IPC_CHANNELS.REVEAL_WINDOW, (event) => mainIpc.revealWindowIpc(event));
mainIpc.installNotificationIpc(ipcMain);
mainIpc.installThreadPopoutIpc(ipcMain);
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
const checkMacAccessibilityAccess = (): boolean =>
  process.platform === "darwin" && systemPreferences.isTrustedAccessibilityClient(false);
function subsystemInstallDeps(): DesktopSubsystemInstallDeps {
  return {
    log,
    backgroundThrottling,
    hostEnv,
    powerGuard,
    supervisor,
    mainWindow,
    getPromptBridge: () => promptBridge,
    // Browser 4.1: undefined until the late subsystems install (the preview manager is built before them).
    getBrowserSessions: () => browserSessions,
    getBrowserDownloads: () => browserDownloads,
    syncTrayComputerUseFromSafety,
    isDevChannel: IS_DEV_CHANNEL,
    channel: CHANNEL,
    trustedInvoke,
    liveAppWindows,
    isAppUrl,
    activateTrayWindow,
    checkMacAccessibilityAccess,
    livePermissionDockContents: () => mainIpc.livePermissionDockContents(),
    livePromptContents: () => mainIpc.livePromptContents(),
    dataDir: DATA_DIR,
  };
}

function installSubsystems(m: Subsystems): void {
  lazy = m;
  const deps = subsystemInstallDeps();
  const early = m.buildEarlyDesktopSubsystems(m, deps);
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
  const late = m.buildLateDesktopSubsystems(m, deps, previewManager);
  localPreviewProtocol = late.localPreviewProtocol;
  permissionDock = late.permissionDock;
  promptBridge = late.promptBridge;
  browserDownloads = late.browserDownloads;
  browserSessions = late.browserSessions;
  installPreviewIpc(late.previewIpc);
  installPreviewEventForwarding(previewManager, late.forwardEvents, late.forwardExtras);
  subsystemsInstalled = true;
}

const pendingOpenUrls: string[] = [];
let handleOpenUrl = (u: string) => classifyIncomingDeepLink(u, applicationUrl) !== null && (pendingOpenUrls.push(u), true);
let handleOpenFile = (p: string) => validateOpenFilePath(p, process.platform) !== null && mainIpc.queueOpenFileBeforeReady(p);
app.on("open-url", (e, u) => { if (handleOpenUrl(u)) e.preventDefault(); });
app.on("open-file", (e, p) => { if (handleOpenFile(p)) e.preventDefault(); });
const boot = () => {
  if (!app.requestSingleInstanceLock()) { app.quit(); return; }
  // A second launch before installSubsystems() ran waits for it: windows need the browser and IPC bridges.
  const secondInstancesBeforeBoot: string[][] = [];
  const onSecondInstance = (argv: string[]) => {
    if (argv.some((value) => mainIpc.openIncomingUrl(value))) return;
    const win = mainWindow();
    if (win === undefined) createWindow();
    else reveal(win);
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
      // A chunk missing from the app or a subsystem that throws while it is built: say so and stop before any window or
      // host start, as the same failure in a static import did before SB-02.
      const detail = error instanceof Error ? (error.stack ?? error.message) : String(error);
      log("desktop subsystems failed to load: " + detail);
      // A short reason first, the stack second with Copy Details (#5631).
      showFatalStartupError(fatalDialogDeps, {
        title: DISPLAY_NAME,
        message: desktopText("startupFailed"),
        detail: [desktopText("startupFailedHelp"), detail].join("\n\n"),
        quitLabel: desktopText("residencyQuit"),
        copyLabel: desktopText("copyDetails"),
        exitCode: 1,
      });
      return;
    }
    // BD-202: pin defaultSession to native UA and set global Clean Chromium app.userAgentFallback before browser partitions start.
    lazy.applyGlobalBrowserUserAgent({ app, defaultSession: session.defaultSession, chromeVersion: process.versions.chrome });
    cuaSafetyBridge.start();
    logDesktopStartup({
      log, DISPLAY_NAME, versionLabel, hostBinary, HOST_PORT, DATA_DIR, hostStart,
    });
    registerDesktopProtocol(scheme, webRoot);
    // Making this app the OS default for its schemes (LaunchServices / registry writes) does not route this run's links
    // (open-url and argv are handled below): it waits for the first paint (SB-01).
    afterFirstPaint.run("protocol-client registration", () =>
      registerDefaultProtocolClients(app, protocolClientOptions({ IS_DEV_CHANNEL, scheme, log })),
    );
    // Install local dev self-signed cert override before any guest attaches.
    app.on("certificate-error", (event, contents, url, error, certificate, callback, isMainFrame) => {
      browserSessions.handleCertificateError(event, contents, url, error, certificate, callback, isMainFrame);
    });
    // Prime the default persistent browser session (protocol, permissions, client hints, downloads) without holding
    // the first window back (P4-A): a guest <webview> attaches only after the page asked preview/ipc.ts for its
    // config, which awaits the same session (one creation lock), so no guest attaches before it is ready.
    void browserSessions.getSession({ environmentId: "default" }).catch((error: unknown) => {
      log(`browser session: failed to prime the default session: ${String(error)}`);
    });
    const { startHost, restartHost } = beginDesktopHostStart({
      log, shellEnvironment, hostEnv, externalLauncher, passkeyBridgeServer,
      shippedHostVersionReady, supervisor, mainWindow, DATA_DIR,
    });
    const applicationMenuActions = desktopMenuActions({
      DISPLAY_NAME, IS_DEV_CHANNEL, desktopUpdaterBackend, lazy, startHost, restartHost,
      zoomMain, runMainContentsCommand, activateTrayWindow, mainWindow, applicationUrl,
      showLogs: () => openFolderFromMenu(logsDir),
      showCrashReports: () => openFolderFromMenu(crashDumps.dir ?? crashDumpsDir(DATA_DIR)),
      copyDiagnostics: copyDesktopDiagnostics,
    });
    refreshApplicationMenu = () => configureApplicationMenu(applicationMenuActions);
    refreshApplicationMenu();
    desktopUpdaterBackend.configure();
    macSnapShotIpc.syncShortcut();
    const queuedStartupUrls = pendingOpenUrls.splice(0);
    handleOpenUrl = mainIpc.openIncomingUrl;
    handleOpenFile = mainIpc.deliverOpenFile;
    for (const url of queuedStartupUrls) mainIpc.openIncomingUrl(url);
    for (const value of process.argv) mainIpc.openIncomingUrl(value);
    if (liveAppWindows().length === 0) createWindow();
    // The first window is loading: the tray and the system-wake hooks are built while its renderer starts (SB-01). No
    // tray feed can come before this: it comes from the page over IPC, on a later turn.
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
        for (const win of BrowserWindow.getAllWindows()) win.webContents.send(IPC_CHANNELS.SYSTEM_WAKE, event);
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
  });
};
const ud = app.getPath("userData"), sl = join(ud, "updates/swap.lock"), go = (x: boolean) => (x ? app.exit(0) : boot());
const hasEntry = (p: string): boolean => { try { lstatSync(p); return true; } catch { return false; } };
// An unusable data folder (#5639): failStartupOnDataDir already waits for ready to say why and exit; nothing boots.
if (dataDirProblem !== null) log("not starting: " + dataDirProblemLine(dataDirProblem));
// GOAT2_WARM_COMPILE_CACHE=1|prepare (packaging hooks): fill the compile cache and exit; no window, tray or host.
else if (compileCache.warmMode !== null) void compileCache.warm(HERE, log).then((code) => app.exit(code));
else if (hasEntry(sl) || hasEntry(join(ud, "SingletonLock"))) {
  void import("./updates/swapBootGuardBoot.ts")
    .then((m) => go(m.guardBootDuringActiveSwapSync(ud, process.execPath, app.getVersion(), { log }).action === "exit"))
    .catch(() => go(hasEntry(sl)));
} else boot();

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});
// v1 PreviewManager finalizer (Manager.ts:3307): close every browser tab, which detaches its debugger. Quitting
// waits for it once (at most 2 s), then exits. will-quit only fires after before-quit let the quit through (host
// stopped or detached) and every window closed, so nothing is left to run; a second app.quit() from here was
// ignored and left the main process alive with no window and no host (the Dev install could not replace it).
const mainQuit = createMainQuit({
  log,
  isInstalled: () => subsystemsInstalled,
  abandonSubsystems: () => {
    subsystemsAbandoned = true;
  },
  supervisor,
  dataDir: DATA_DIR,
  mainWindow,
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
});
mainQuit.registerBeforeQuit();
app.on("will-quit", (event) => {
  // The quit goes ahead (before-quit let it through): startup work still waiting for the first paint never starts.
  afterFirstPaint.cancel();
  mainQuit.finishWillQuit(event);
});
const settingsDeps = (event: Electron.IpcMainInvokeEvent) => desktopSettingsDeps(event, {
  trustedInvoke, lazy, DATA_DIR, cuaSafetyBridge, log,
});
ipcMain.handle(IPC_CHANNELS.OPEN_SYSTEM_SETTINGS, (event, pane: unknown, target: unknown) =>
  lazy.openSystemSettings(event, pane, settingsDeps(event), target),
);
ipcMain.handle(IPC_CHANNELS.OPEN_PERMISSION_GUIDE, (event, pane: unknown, target: unknown) =>
  lazy.openPermissionGuide(event, pane, settingsDeps(event), target),
);
ipcMain.handle(IPC_CHANNELS.REQUEST_COMPUTER_USE_PERMISSION, (event) =>
  lazy.requestComputerUsePermissionPrompt(event, {
    trustedInvoke,
    platform: process.platform,
    requestHost: () => cuaSafetyBridge.requestPermissionPrompt(),
  }),
);
ipcMain.handle(IPC_CHANNELS.CLOSE_PERMISSION_GUIDE, (event) =>
  lazy.closePermissionGuideIpc(event, {
    trustedInvoke,
    platform: process.platform,
    closeGuide: () => {
      lazy.closeLocalPermissionGuide();
      void cuaSafetyBridge.invalidateReadiness();
    },
  }),
);
// Legacy settings callers see the retired HUD as disabled, including on upgrades.
ipcMain.handle(IPC_CHANNELS.CUA_MINI_HUD_GET_ENABLED, () => false);
ipcMain.handle(IPC_CHANNELS.CUA_MINI_HUD_SET_ENABLED, () => false);
