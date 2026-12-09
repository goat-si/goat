import { desktopText, desktopPluralId, setDesktopUiStrings, DESKTOP_TEXT_EN, localizeHostBlocked, type DesktopTextId } from "./i18n/desktopText.ts";
import type { MacPermissionTarget } from "./permissions/MacPermissionHelper.ts";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import {
  applyWindowsAppUserModelId,
  safeInstallDesktopTray,
  syncWindowsStartMenuShortcutAumid,
} from "./notifications/desktopPlatformIdentity.ts";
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
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { accessSync, constants as fsConstants, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import { homedir, hostname } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  app,
  BrowserWindow,
  clipboard,
  ClipboardItem,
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
import { readHostRecord } from "./hostAttach.ts";
import { createTrayPicks, dispatchTrayAction } from "./tray/trayPicks.ts";
import { parseTrayMenuPayload, type TrayAction, type TrayComputerUse } from "./tray/trayMenuPayload.ts";
import {
  handleTrayStopComputerUse,
  resolveHostEmergencyStopTarget,
  stopComputerUseOnHost,
  type StopComputerUseOutcome,
} from "./tray/stopComputerUse.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";
import { applyEngineHelperEnv } from "./backend/engineHelperEnv.ts";
import { applyForgeHelperEnv } from "./backend/forgeHelperEnv.ts";
import { applySpeechHelperEnv } from "./backend/speechHelperEnv.ts";
import { applyBrowserHelperEnv } from "./backend/browserHelperEnv.ts";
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
import { executeFileDrag, FALLBACK_DRAG_ICON_DATA_URL } from "./shell/fileDrag.ts";
import {
  attachDevToolsCloseShortcut,
  configureApplicationMenu,
  type MainWindowContentsCommand,
  type MainWindowZoomDirection,
} from "./window/DesktopApplicationMenu.ts";
import {
  getInitialWindowBackgroundColor,
  getWindowTitleBarOptions,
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
  stripInspectOptions,
} from "./inspectorGuard.ts";
import type { InstallChoice } from "./updates/DesktopUpdates.ts";
import { backgroundRelaunch } from "./updates/updatePresence.ts";
import { hostEndpointOf } from "./app/hostEndpoint.ts";
import { resolveShippedHostVersion } from "./app/shippedHostVersion.ts";
import { createAfterFirstPaint, FIRST_PAINT_CAP_MS } from "./app/afterFirstPaint.ts";
import { createAppWindowLoader } from "./window/appWindowLoader.ts";

// SB-02 (P4-A2): the subsystems that serve windows, the tray, the built-in browser and later requests (updates,
// snapshot, passkeys, screen relay, computer-use safety, permission guide, editors, CLI links, the login-shell probe)
// load from their own chunk (mainSubsystems.ts), so the boot chunk stays small. The import starts here, while
// Electron initialises; whenReady awaits it and runs installSubsystems() before the tray, the menu or any window
// exists, so every IPC handler the installers register is in place before a renderer can call it
// (startupImportGraph.test.ts, scripts/bundle-main.test.ts).
type Subsystems = typeof import("./mainSubsystems.ts");
const subsystemsLoading: Promise<Subsystems> = import("./mainSubsystems.ts");
// Handled here until whenReady awaits it; a failed load is reported there.
subsystemsLoading.catch(() => undefined);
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
const build = readBuildInfo();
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

// v1 DesktopWindow.ts constants.
const MAIN_WINDOW_BOUNDS_PERSIST_DEBOUNCE_MS = 500;
const RENDERER_RECOVERY_RELOAD_DELAY_MS = 500;
const RENDERER_RECOVERY_MAX_ATTEMPTS = 3;
const RENDERER_RECOVERY_WINDOW_MS = 60_000;
const DEVELOPMENT_LOAD_RETRY_DELAYS_MS = [100, 250, 500, 1_000, 2_000] as const;
const DEVELOPMENT_RETRYABLE_LOAD_ERROR_CODES = new Set([-2, -7, -9, -102, -105, -106, -118]);

// v1 DesktopWindow.ts: an unpackaged dev load can fail while Vite is still starting.
function isRetryableDevelopmentRendererLoadFailure(input: {
  readonly applicationUrl: string;
  readonly errorCode: number;
  readonly isMainFrame: boolean;
  readonly validatedUrl: string;
}): boolean {
  return (
    input.isMainFrame &&
    DEVELOPMENT_RETRYABLE_LOAD_ERROR_CODES.has(input.errorCode) &&
    isSameOriginRendererNavigation({
      applicationUrl: input.applicationUrl,
      navigationUrl: input.validatedUrl,
    })
  );
}

interface BuildInfo {
  readonly commit: string;
  readonly branch: string;
  readonly dirty: boolean;
  readonly builtAt: string | null;
  /** The build kept the Node inspector (GOAT2_DEV_INSPECT=1 at build time). */
  readonly inspect?: boolean;
  /** Build channel stamped by scripts/build-dev-app.sh --channel; absent means Dev. */
  readonly channel?: string;
  /** The bundled goat2-host's version (apps/desktop/scripts/write-build-info.ts); absent in dev checkouts and older bundles. */
  readonly hostVersion?: string;
}

function readBuildInfo(): BuildInfo {
  const file = join(app.getAppPath(), "build-info.json");
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8")) as BuildInfo;
  const git = (...args: string[]) => {
    try {
      return execFileSync("git", ["-C", REPO_ROOT, ...args], { encoding: "utf8", windowsHide: true }).trim();
    } catch {
      return "";
    }
  };
  return {
    // v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH = 12.
    commit: git("rev-parse", "--short=12", "HEAD") || "unknown",
    branch: git("rev-parse", "--abbrev-ref", "HEAD") || "unknown",
    dirty: git("status", "--porcelain") !== "",
    builtAt: null,
  };
}

// Before ready (v1 ElectronProtocol: registerSchemesAsPrivileged must run during bootstrap).
registerDesktopSchemePrivilegesSync([LOCAL_PREVIEW_CUSTOM_SCHEME]);
app.setName(RUNTIME_APP_NAME);
applyWindowsAppUserModelId({
  platform: process.platform,
  identity: CHANNEL,
  setAppUserModelId: (id) => app.setAppUserModelId(id),
});
app.setPath("userData", join(DATA_DIR, "desktop"));

const versionLabel = `${build.branch} ${build.commit}${build.dirty ? "+dirty" : ""}`;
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
const applicationUrl =
  !app.isPackaged && process.env.GOAT2_WEB_URL ? process.env.GOAT2_WEB_URL : getDesktopUrlForScheme(scheme);
const windowStateFile = join(app.getPath("userData"), "window-state.json");

const logsDir = join(DATA_DIR, "logs");
mkdirSync(logsDir, { recursive: true });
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
if (droppedSshSessionNames.length > 0) {
  log(`opened from an SSH session: removed ${droppedSshSessionNames.join(", ")} from this app's environment`);
}

// No inspector from other processes (owner 2026-11-30): see inspectorGuard.ts.
{
  const inspectorOk = inspectorAllowed(process.env, build, app.isPackaged);
  installInspectorGuard(process, inspectorOk, log);
  publishInspectorDecision(process.env, inspectorOk);
  if (stripInspectOptions(process.env, inspectorOk))
    log("NODE_OPTIONS asked for a Node inspector: removed for the host and its helpers (no inspector)");
}

// Lane P3-B / W2-H: the built-in browser (docs/structure/10_processes.md proposal: main also runs the browser
// manager, and each open browser tab is one sandboxed <webview> guest with preview/guestPreload.cjs). Guests run
// only in registered BrowserSession partitions (default, profile, or ephemeral incognito; will-attach-webview refuses
// any unrecognized or unregistered partition).
const GUEST_PRELOAD = join(HERE, "preview", "guestPreload.cjs");
const backgroundThrottling = createBackgroundThrottlingController({ log });
/** The relay credential read for one server start (host.json is read once per start, not per state change). */
let relayCredential: { readonly start: string; readonly credential: string | null } | null = null;
/**
 * The ready host's address and token with the relay credential of the same server start (host.json's token, pid and
 * generation all match what the supervisor knows; a reused GOAT2_HOST_TOKEN alone does not), else null.
 */
function screenRelayTarget(state: HostState): ScreenRelayTarget | null {
  const wsUrl = state.announce?.wsUrl;
  if (!hostReady(state) || !wsUrl || !state.token) return null;
  const start = JSON.stringify([state.pid, state.announce?.generation ?? null, state.token]);
  if (relayCredential?.start !== start) {
    const record = readHostRecord(DATA_DIR);
    const same =
      record !== null &&
      record.token === state.token &&
      record.pid === state.pid &&
      (state.announce?.generation == null || String(record.generation) === String(state.announce.generation));
    relayCredential = { start, credential: same ? record.screenRelayCredential : null };
  }
  return relayCredential.credential ? { wsUrl, token: state.token, credential: relayCredential.credential } : null;
}
/**
 * The app's own windows. Guest pages can open native popup windows (sign-in flows, preview/PopupLifecycle.ts),
 * which are BrowserWindows too but must never load the app, get its title or count as its main window.
 */
const appWindows = new Set<BrowserWindow>();
const liveAppWindows = (): BrowserWindow[] => [...appWindows].filter((win) => !win.isDestroyed());
// P4-A: every app window loads the moment it is created; the host's authenticated endpoint reaches its page over
// goat2:host-endpoint-changed (only a page on the app's origin, in the window's top frame, gets it), never a reload.
const windowLoader = createAppWindowLoader<BrowserWindow>({
  windows: liveAppWindows,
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
  GOAT2_APP_OWNER_ID: appOwnerId(),
};
delete hostEnv.GOAT2_HOST_TOKEN;

/** userData/host-owner-id, made once per data dir's app settings (letters, digits and dashes). */
function appOwnerId(): string {
  const file = join(app.getPath("userData"), "host-owner-id");
  try {
    const id = readFileSync(file, "utf8").trim();
    if (/^[A-Za-z0-9_-]{1,64}$/u.test(id)) return id;
  } catch {
    // First run: made below.
  }
  const id = randomUUID();
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, `${id}\n`, { mode: 0o600 });
  return id;
}

const engineHelperEntry = applyEngineHelperEnv(hostEnv, {
  packaged: app.isPackaged,
  resourcesPath: process.resourcesPath,
  execPath: process.execPath,
  exists: existsSync,
});
const forgeHelperEntry = applyForgeHelperEnv(hostEnv, {
  packaged: app.isPackaged,
  resourcesPath: process.resourcesPath,
  execPath: process.execPath,
  exists: existsSync,
});
const browserHelperEntry = applyBrowserHelperEnv(hostEnv, {
  packaged: app.isPackaged,
  resourcesPath: process.resourcesPath,
  execPath: process.execPath,
  exists: existsSync,
});
const speechHelperEntry = applySpeechHelperEnv(hostEnv, {
  packaged: app.isPackaged,
  resourcesPath: process.resourcesPath,
  execPath: process.execPath,
  exists: existsSync,
});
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
/**
 * Once per run, when the host is ready: point ~/.local/bin/{goat2,goat2-host,goat2-pen} at this app's bundled
 * binaries (packaged macOS only; Dev never takes links from Nightly or Release, regular files and a running service
 * host are left alone) and log what it changed or could not change (cliShim.ts syncCliShimsAtStartup). The sync is
 * synchronous and may run each shim's `version`, so it waits for the first window's paint (afterFirstPaint): a host
 * that is already running is ready within milliseconds, while the page is still loading.
 */
// _readyState: the state that made the host ready; the deferred sync reads supervisor.state when it runs instead.
function syncCliShimsOnce(_readyState?: HostState): void {
  // The host starts only after installSubsystems() (whenReady), which loads cliShim.ts.
  if (cliShimSynced || !subsystemsInstalled) return;
  cliShimSynced = true;
  afterFirstPaint.run("cli-shim sync", () => {
    // Read when the sync runs: the host may have been replaced or stopped since it was first ready.
    const current = supervisor.state;
    try {
      lazy.syncCliShimsAtStartup({
        packaged: app.isPackaged,
        platform: process.platform,
        channel: CHANNEL.channel,
        resourcesPath: process.resourcesPath,
        homeDir: homedir(),
        expectedVersion: expectedHostVersion,
        runningServiceHost: current.mode === "attached" && current.owner === "service",
        log,
      });
    } catch (error) {
      log(`cli-shim: sync failed: ${String(error)}`);
    }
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

/**
 * "Restart GOAT host" on a host the app attached to (owner rule 2026-11-29, R-L slice 1b): replaced
 * only when proven started by this app and idle (HostSupervisor.replaceAttached); with runs
 * in flight it offers to restart after they finish; otherwise it says why not and changes nothing.
 */
const HOST_REASON_IDS = ["hostReasonStopping", "hostReasonNotAttached", "hostReasonChanged", "hostReasonCancelled", "hostReasonDetached", "hostReasonStopRefused", "hostReasonRecord", "hostReasonService", "hostReasonNoOwner", "hostReasonOtherOwner", "hostReasonNoToken", "hostReasonNoGroup", "hostReasonProcess", "hostReasonLog", "hostReasonHealth", "hostReasonWorkUnknown"] as const;
function localizeHostReason(reason: string): string {
  const id = HOST_REASON_IDS.find((key) => DESKTOP_TEXT_EN[key] === reason);
  return id ? desktopText(id) : reason;
}

async function restartAttachedHost(win: BrowserWindow | undefined): Promise<void> {
  const show = (options: Electron.MessageBoxOptions) => (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options));
  const ownerId = hostEnv.GOAT2_APP_OWNER_ID ?? "";
  const notOurs = (reason: string) =>
    show({
      type: "info",
      message: desktopText("hostCannotRestart"),
      // The command names this app's own data dir: a bare goat2-host stop means ~/.goat2.
      detail: desktopText("hostCannotRestartDetail", { reason: localizeHostReason(reason), path: DATA_DIR }),
      buttons: [desktopText("ok")],
    });
  if (supervisor.state.replaceQueued) {
    const { response } = await show({
      type: "info",
      message: desktopText("hostRestartQueued"),
      buttons: [desktopText("hostKeepWaiting"), desktopText("hostCancelRestart")],
      defaultId: 0,
      cancelId: 0,
    });
    if (response === 1) supervisor.cancelReplaceWhenIdle();
    return;
  }
  const outcome = await supervisor.replaceAttached(ownerId);
  if (outcome.kind === "replaced") return;
  if (outcome.kind === "refused") {
    await notOurs(outcome.reason);
    return;
  }
  // "proven" is never returned (a proven idle host is replaced); "busy" remains.
  if (outcome.kind !== "busy") return;
  const { response } = await show({
    type: "question",
    message: desktopText(desktopPluralId("hostBusy", outcome.busyThreads), { count: outcome.busyThreads }),
    detail: desktopText("hostRestartBusyDetail"),
    buttons: [desktopText("hostRestartAfter"), desktopText("cancel")],
    defaultId: 0,
    cancelId: 1,
  });
  if (response !== 0) return;
  const later = await supervisor.replaceAttachedWhenIdle(ownerId);
  if (later.kind === "refused" && later.reason !== "cancelled.") await notOurs(later.reason);
}

/** Windows load once the host's address and token are known. */
function hostReady(state: HostState): boolean {
  return state.phase === "ready" && state.announce !== null;
}

const HOST_SUFFIX: Partial<Record<HostState["phase"], DesktopTextId>> = {
  starting: "hostStarting",
  restarting: "hostRestarting",
  blocked: "hostWaiting",
  stuck: "hostStuck",
  "crash-loop": "hostStopped",
  exited: "hostNotRunning",
  stopping: "hostQuitting",
};

// Deliberate difference from v1 (which lets the renderer title the window after the open thread):
// the Dev build's title always carries the build and host state (lane G brief).
function windowTitle(state: HostState): string {
  const key = HOST_SUFFIX[state.phase];
  const suffix =
    (state.phase === "blocked" && state.blockedBy !== null ? localizeHostBlocked(state.blockedBy) : key ? desktopText(key) : undefined) ??
    (state.mode === "attached" && state.replaceQueued
      ? desktopText("hostQueuedSuffix")
      : state.mode === "attached" && state.updateNeeded
        ? desktopText("hostUpdateNeeded")
        : undefined);
  return [DISPLAY_NAME, versionLabel, suffix].filter(Boolean).join(" · ");
}

function updateTitles(state: HostState): void {
  for (const win of liveAppWindows()) win.setTitle(windowTitle(state));
}

const isAppUrl = (url: string | undefined) =>
  url !== undefined && isSameOriginRendererNavigation({ applicationUrl, navigationUrl: url });

// v1 ElectronShell.parseSafeExternalUrl: only web links leave the app into the OS default browser.
function openExternalIfSafe(url: unknown): Promise<boolean> {
  return openExternalUrlSafe(url, (safeUrl) => shell.openExternal(safeUrl));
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
  const menu = parseTrayMenuPayload(value);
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
    : await stopComputerUseOnHost({
        target: resolveHostEmergencyStopTarget(supervisor.state, () => readHostRecord(DATA_DIR)),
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
    void handleTrayStopComputerUse({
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
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
  // Keep normal background throttling enabled unless an explicit recording/screencast hold is active.
  backgroundThrottling.reconcile(win);
}

/** v1 DesktopWindow.zoomWindow: half-step zoom, buttons follow the scaled top bar. */
function zoomMain(direction: MainWindowZoomDirection): void {
  const win = mainWindow();
  if (win === undefined) return;
  const contents = win.webContents;
  contents.setZoomLevel(direction === "reset" ? 0 : contents.getZoomLevel() + (direction === "in" ? 0.5 : -0.5));
  if (process.platform === "darwin") syncMacosWindowButtons(win);
}

/** v1 DesktopWindow.runMainContentsCommand: menu commands target the app, never a focused guest. */
function runMainContentsCommand(command: MainWindowContentsCommand): void {
  const contents = mainWindow()?.webContents;
  if (contents === undefined || contents.isDestroyed()) return;
  if (command === "reload") contents.reload();
  else if (command === "forceReload") contents.reloadIgnoringCache();
  else contents.toggleDevTools();
}

function displayBounds(): Electron.Rectangle[] {
  try {
    return screen.getAllDisplays().map((display) => display.bounds);
  } catch (error) {
    log(`failed to read connected displays; using defaults: ${String(error)}`);
    return [];
  }
}

function createWindow(): BrowserWindow {
  const saved = DesktopAppSettings.readMainWindowState(windowStateFile);
  const initialBounds = resolveInitialMainWindowBounds(saved.mainWindowBounds, displayBounds());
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
    backgroundColor: getInitialWindowBackgroundColor(shouldUseDarkColors),
    title: windowTitle(supervisor.state),
    ...getWindowTitleBarOptions(shouldUseDarkColors, process.platform),
    webPreferences: mainWindowWebPreferences(join(HERE, "preload.cjs")),
  });
  appWindows.add(win);
  // The first window starts the first-paint cap; its ready-to-show opens the gate (SB-01).
  afterFirstPaint.arm();
  attachDevToolsCloseShortcut(win.webContents, process.platform);
  backgroundThrottling.attachWindow(win, { observeClose: false });
  const contentsId = win.webContents.id;
  win.once("closed", () => {
    appWindows.delete(win);
    backgroundThrottling.detachWindow(win);
    powerGuard.releaseOwner(contentsId);
  });
  // v1 DesktopWindow.ts:465-490: only our browser partition may attach, and the guest always runs the app's own
  // preload, whatever the element asked for.
  previewManager.setMainWindow(win);
  win.webContents.on("will-attach-webview", (event, webPreferences, params) => {
    if (
      typeof params.partition !== "string" ||
      !browserSessions.isPartition(params.partition) ||
      browserSessions.getSessionByPartition(params.partition) === undefined
    ) {
      log(`refused <webview> with partition ${String(params.partition)}`);
      event.preventDefault();
      return;
    }
    webPreferences.preload = GUEST_PRELOAD;
    webPreferences.sandbox = true;
    webPreferences.nodeIntegration = false;
    webPreferences.nodeIntegrationInSubFrames = false;
    webPreferences.contextIsolation = true;
    webPreferences.disableHtmlFullscreenWindowResize = true;
    // A drop must never navigate the tab around the automation port's navigate() (review on c29c7e5).
    webPreferences.navigateOnDragDrop = false;
  });
  // v1 DesktopWindow.ts:585-588.
  win.webContents.on("did-attach-webview", (_event, contents) => {
    lazy.installGuestContextMenu(win, contents, log);
    void previewManager.prepareWebview(contents);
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

  win.on("page-title-updated", (event) => event.preventDefault());
  win.webContents.setWindowOpenHandler(({ url }) => {
    void openExternalIfSafe(url);
    return { action: "deny" };
  });
  const guard = createMainWindowNavigationGuard({ isAppUrl, openExternal: openExternalIfSafe, log });
  win.webContents.on("will-navigate", guard("navigate"));
  win.webContents.on("will-redirect", guard("redirect"));

  // v1 DesktopWindow.ts:647-654: release 3D device trackpad orbit when momentum scroll finishes.
  win.webContents.on("input-event", (_event, input) => {
    if (win.isDestroyed()) return;
    if (input.type === "gestureScrollEnd") {
      win.webContents.send(IPC_CHANNELS.TRACKPAD_SCROLL_END);
    }
  });

  // Ctrl+wheel bypasses menus.
  win.webContents.on("zoom-changed", (_event, direction) => {
    if (!win.isDestroyed()) zoomMain(direction);
  });
  // v1 DesktopWindow.ts development load retry (unpackaged only: the packaged app loads from disk).
  const isDevelopment = !app.isPackaged;
  let developmentLoadRetryIndex = 0;
  let developmentLoadRetryTimer: ReturnType<typeof setTimeout> | undefined;
  // GOAT 2 fix over v1: after a failed main-frame load Chromium commits its error page and fires
  // did-finish-load for the same URL right away (seen: did-fail-load -102, then did-finish-load
  // 5 ms later), which would cancel the retry just scheduled. Skip that one did-finish-load.
  let errorPagePending = false;
  const clearDevelopmentLoadRetry = () => {
    if (developmentLoadRetryTimer === undefined) return;
    clearTimeout(developmentLoadRetryTimer);
    developmentLoadRetryTimer = undefined;
  };
  const loadApplication = () => {
    if (win.isDestroyed()) return;
    void win.loadURL(applicationUrl).catch(() => undefined);
  };
  const scheduleDevelopmentLoadRetry = () => {
    if (developmentLoadRetryTimer !== undefined || win.isDestroyed()) return undefined;
    const retryIndex = Math.min(developmentLoadRetryIndex, DEVELOPMENT_LOAD_RETRY_DELAYS_MS.length - 1);
    const retryInMs = DEVELOPMENT_LOAD_RETRY_DELAYS_MS[retryIndex] ?? 2_000;
    developmentLoadRetryIndex += 1;
    developmentLoadRetryTimer = setTimeout(() => {
      developmentLoadRetryTimer = undefined;
      if (!win.isDestroyed()) loadApplication();
    }, retryInMs);
    return retryInMs;
  };
  win.webContents.on("did-finish-load", () => {
    if (errorPagePending) {
      errorPagePending = false;
      return;
    }
    if (!isAppUrl(win.webContents.getURL())) return;
    // Linux can miss ready-to-show (v1 DesktopWindow.ts:822-824 reveals on did-finish-load there too). Elsewhere the
    // page loads before its first frame, so only ready-to-show (or the cap) opens the gate.
    if (process.platform === "linux") afterFirstPaint.painted("did-finish-load");
    clearDevelopmentLoadRetry();
    developmentLoadRetryIndex = 0;
    if (process.platform === "darwin") syncMacosWindowButtons(win);
    desktopUpdaterBackend.ipc.syncTarget(win.webContents);
    desktopPasskeyController.syncTarget(win.webContents);
  });
  win.webContents.on("did-fail-load", (_event, errorCode, errorDescription, validatedURL, isMainFrame) => {
    if (!isMainFrame) return;
    // -3 ERR_ABORTED: a newer navigation replaced this one; no error page follows.
    if (errorCode !== -3) errorPagePending = true;
    const retryInMs =
      isDevelopment &&
      isRetryableDevelopmentRendererLoadFailure({ applicationUrl, errorCode, isMainFrame, validatedUrl: validatedURL })
        ? scheduleDevelopmentLoadRetry()
        : undefined;
    log(
      `main window failed to load: ${errorCode} ${errorDescription} ${validatedURL}` +
        (retryInMs === undefined ? "" : `, retry in ${retryInMs} ms`),
    );
  });
  win.on("closed", clearDevelopmentLoadRetry);

  if (process.platform === "darwin") {
    // Mouse drivers can deliver Back/Forward as macOS swipe gestures instead of buttons.
    win.on("swipe", (_event, direction) => {
      const history = win.webContents.navigationHistory;
      if (direction === "left" && history.canGoBack()) history.goBack();
      else if (direction === "right" && history.canGoForward()) history.goForward();
    });
  }

  // v1 DesktopWindow render-process-gone: reload after a renderer crash; past 3 reloads a minute,
  // wait for the oldest to leave the window instead of giving up, so the window never stays blank.
  let rendererRecoveryTimestamps: number[] = [];
  win.webContents.on("render-process-gone", (_event, details) => {
    const recoverable =
      details.reason === "crashed" ||
      details.reason === "oom" ||
      details.reason === "killed" ||
      details.reason === "abnormal-exit";
    const now = Date.now();
    rendererRecoveryTimestamps = rendererRecoveryTimestamps.filter(
      (timestamp) => now - timestamp < RENDERER_RECOVERY_WINDOW_MS,
    );
    const shouldRecover = recoverable && !win.isDestroyed();
    const oldestAttempt =
      rendererRecoveryTimestamps.length >= RENDERER_RECOVERY_MAX_ATTEMPTS
        ? rendererRecoveryTimestamps[rendererRecoveryTimestamps.length - RENDERER_RECOVERY_MAX_ATTEMPTS]
        : undefined;
    const reloadInMs =
      oldestAttempt === undefined
        ? RENDERER_RECOVERY_RELOAD_DELAY_MS
        : Math.max(RENDERER_RECOVERY_RELOAD_DELAY_MS, oldestAttempt + RENDERER_RECOVERY_WINDOW_MS - now);
    log(
      `main window render process gone: ${details.reason} exit=${details.exitCode}` +
        (shouldRecover ? `, reload in ${reloadInMs} ms` : ""),
    );
    if (!shouldRecover) return;
    rendererRecoveryTimestamps.push(now + reloadInMs);
    setTimeout(() => {
      if (!win.isDestroyed()) win.webContents.reload();
    }, reloadInMs);
  });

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

  // P4-A: load at once, whatever the host is doing; its endpoint follows over goat2:host-endpoint-changed.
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
    ...(endpoint.serviceVersion !== undefined ? { serviceVersion: endpoint.serviceVersion } : {}),
    build: { commit: build.commit, branch: build.branch, builtAt: build.builtAt, dirty: build.dirty },
  };
});

// P5-N notifications & trusted desktop bridges. Match preview/ipc.ts:279-301:
// only a live app window's own current top frame on the app's origin is trusted.
const trustedInvoke = (event: {
  readonly sender: Electron.WebContents;
  readonly senderFrame: Electron.WebFrameMain | null;
}): boolean => {
  try {
    const sender = event.sender;
    if (sender.isDestroyed()) return false;
    const win = BrowserWindow.fromWebContents(sender);
    if (win === null || win.isDestroyed() || !appWindows.has(win) || win.webContents !== sender) {
      return false;
    }
    const frame = event.senderFrame;
    return frame !== null && frame === sender.mainFrame && isAppUrl(frame.url);
  } catch {
    return false;
  }
};
ipcMain.on(IPC_CHANNELS.UI_STRINGS, (event, payload: unknown) => {
  if (!trustedInvoke(event) || !setDesktopUiStrings(payload)) return;
  refreshApplicationMenu?.();
  syncTrayComputerUseFromSafety();
  desktopTray?.refresh();
  updateTitles(supervisor.state);
});
const checkMacAccessibilityAccess = (): boolean =>
  process.platform === "darwin" && systemPreferences.isTrustedAccessibilityClient(false);
const permissionDockReadyContents = new Set<Electron.WebContents>();
const livePermissionDockContents = (): Electron.WebContents[] => {
  const live: Electron.WebContents[] = [];
  for (const contents of permissionDockReadyContents) {
    if (contents.isDestroyed()) {
      permissionDockReadyContents.delete(contents);
      continue;
    }
    if (isAppUrl(contents.getURL())) live.push(contents);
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
    if (isAppUrl(contents.getURL())) live.push(contents);
  }
  return live;
};
ipcMain.on(PREVIEW_PERMISSION_DOCK_READY_CHANNEL, (event, payload: unknown) => {
  if (!trustedInvoke(event)) return;
  const active =
    typeof payload === "object" &&
    payload !== null &&
    !Array.isArray(payload) &&
    (payload as Record<string, unknown>)["active"] === true;
  trackRendererLifecycle(event.sender);
  if (active) {
    permissionDockReadyContents.add(event.sender);
  } else if (permissionDockReadyContents.delete(event.sender) && livePermissionDockContents().length === 0) {
    permissionDock.cancelPending();
  }
});
ipcMain.on(PREVIEW_PROMPT_READY_CHANNEL, (event, payload: unknown) => {
  if (!trustedInvoke(event)) return;
  const active =
    typeof payload === "object" &&
    payload !== null &&
    !Array.isArray(payload) &&
    (payload as Record<string, unknown>)["active"] === true;
  trackRendererLifecycle(event.sender);
  if (active) {
    promptReadyContents.add(event.sender);
  } else if (promptReadyContents.delete(event.sender) && livePromptContents().length === 0) {
    promptBridge.cancelPending("no-listener");
  }
});
const VALID_PERMISSION_RESPONSE_DECISIONS: ReadonlySet<string> = new Set([
  "allow-once",
  "allow-origin",
  "block",
  "dismiss",
]);
ipcMain.handle(PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL, async (event, payload: unknown) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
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
  const { url } = await localPreviewProtocol.registerFile({
    filePath,
    ...(workspaceRoot !== undefined ? { workspaceRoot } : {}),
  });
  return { url };
});
ipcMain.handle(PREVIEW_PERMISSION_RESPOND_CHANNEL, (event, payload: unknown) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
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
  return permissionDock.respond(requestId, decision as BrowserPermissionResponseDecision);
});
ipcMain.handle(PREVIEW_PERMISSION_LIST_CHANNEL, (event) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
  return permissionDock.listPending();
});
// A notification click brings the window forward (v1 desktopBridge.revealWindow, ipc/methods/window.ts:399-414 @
// 916b5ccc1b2: only the asking window).
ipcMain.handle(IPC_CHANNELS.REVEAL_WINDOW, (event) => {
  if (!trustedInvoke(event)) return;
  const win = BrowserWindow.fromWebContents(event.sender);
  if (win && !win.isDestroyed()) reveal(win);
});
// The dock / taskbar badge (v1 ipc/methods/notificationBadge.ts:10-47: same payload checks, a PNG overlay on Windows,
// the badge count elsewhere). GOAT 2 shows the inbox count (PRD part6/health.md 알림 "배지 숫자 = 인박스 숫자"), so it is
// not cleared while a window has focus as v1's unseen-notification count was.
const BADGE_IMAGE = /^data:image\/png;base64,[a-z0-9+/]+={0,2}$/i;
ipcMain.handle(IPC_CHANNELS.SET_NOTIFICATION_BADGE, (event, badge: unknown) => {
  if (!trustedInvoke(event)) return;
  const { count, image } = (typeof badge === "object" && badge !== null ? badge : {}) as { count?: unknown; image?: unknown };
  if (typeof count !== "number" || !Number.isInteger(count) || count < 0 || count > 2_147_483_647) return;
  const png = typeof image === "string" && image.length <= 16_384 && BADGE_IMAGE.test(image) ? image : null;
  try {
    if (process.platform === "win32") {
      const overlay = count > 0 && png ? nativeImage.createFromDataURL(png) : null;
      for (const win of liveAppWindows()) {
        win.setOverlayIcon(overlay?.isEmpty() ? null : overlay, count > 0 ? `${count} waiting on you` : "");
      }
    } else {
      app.setBadgeCount(count);
    }
  } catch (error) {
    log(`notification badge not set: ${String(error)}`);
  }
});

// External editor / Finder launcher, folder picker, file drag, powerSaveBlocker, and deep-link/open-file bridges.
const MAX_QUEUED_EVENTS = 32;
const pendingDeepLinks: DesktopThreadDeepLink[] = [];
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
      permissionDock.cancelPending();
    }
    if (promptReadyContents.delete(contents) && livePromptContents().length === 0) {
      promptBridge.cancelPending("no-listener");
    }
    powerGuard.releaseOwner(ownerId);
  };
  contents.on("did-navigate", reset);
  contents.on("render-process-gone", reset);
  contents.once("destroyed", reset);
}

function flushPendingDeepLinks(contents: Electron.WebContents): void {
  if (contents.isDestroyed() || !isAppUrl(contents.getURL()) || !deepLinkReadyContents.has(contents)) return;
  for (const link of pendingDeepLinks.splice(0)) {
    contents.send(IPC_CHANNELS.DEEP_LINK, link);
  }
}

function flushPendingOpenFiles(contents: Electron.WebContents): void {
  if (contents.isDestroyed() || !isAppUrl(contents.getURL()) || !openFileReadyContents.has(contents)) return;
  for (const filePath of pendingOpenFiles.splice(0)) {
    contents.send(IPC_CHANNELS.OPEN_FILE, filePath);
  }
}

ipcMain.on(IPC_CHANNELS.DEEP_LINK_READY, (event) => {
  if (!trustedInvoke(event)) return;
  trackRendererLifecycle(event.sender);
  deepLinkReadyContents.add(event.sender);
  flushPendingDeepLinks(event.sender);
});

ipcMain.on(IPC_CHANNELS.OPEN_FILE_READY, (event) => {
  if (!trustedInvoke(event)) return;
  trackRendererLifecycle(event.sender);
  openFileReadyContents.add(event.sender);
  flushPendingOpenFiles(event.sender);
});

ipcMain.handle(IPC_CHANNELS.GET_AVAILABLE_EDITORS, async (event) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
  return externalLauncher.getAvailableEditors();
});

ipcMain.handle(IPC_CHANNELS.OPEN_EXTERNAL, async (event, url: unknown): Promise<boolean> => {
  if (!trustedInvoke(event)) return false;
  return openExternalIfSafe(url);
});

ipcMain.handle(IPC_CHANNELS.OPEN_IN_EDITOR, async (event, payload: unknown) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
    throw new Error("Invalid open-in-editor payload.");
  }
  const record = payload as Record<string, unknown>;
  const rawPath = typeof record["path"] === "string" ? record["path"] : record["cwd"];
  if (typeof rawPath !== "string") throw new Error("Missing target path.");
  const editor = record["editor"];
  if (!lazy.isEditorId(editor)) throw new Error(`Unknown editor: ${String(editor)}`);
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
  await externalLauncher.openInEditor({
    path: rawPath,
    editor,
    ...(line !== undefined ? { line } : {}),
    ...(col !== undefined ? { col } : {}),
    ...(projectRoot !== undefined ? { projectRoot } : {}),
    ...(reveal !== undefined ? { reveal } : {}),
  });
});

ipcMain.handle(IPC_CHANNELS.REVEAL_IN_FINDER, async (event, payload: unknown) => {
  if (!trustedInvoke(event)) throw new Error("Untrusted IPC sender.");
  const rawPath =
    typeof payload === "string"
      ? payload
      : typeof payload === "object" && payload !== null && !Array.isArray(payload)
        ? (payload as Record<string, unknown>)["path"]
        : undefined;
  if (typeof rawPath !== "string") throw new Error("Missing target path.");
  await externalLauncher.revealInFinder(rawPath);
});

let pickFolderInFlight = false;
ipcMain.handle(IPC_CHANNELS.PICK_FOLDER, async (event, options: unknown) => {
  if (!trustedInvoke(event) || pickFolderInFlight) return null;
  pickFolderInFlight = true;
  try {
    let defaultPath: string | undefined;
    if (typeof options === "object" && options !== null && !Array.isArray(options)) {
      const initial = (options as Record<string, unknown>)["initialPath"];
      if (typeof initial === "string" && initial.trim().length > 0) {
        try {
          const expanded = lazy.validateAbsoluteLocalPath(
            lazy.expandHomePath(lazy.validateTargetPath(initial), homedir()),
            process.platform,
          );
          if (existsSync(expanded)) defaultPath = expanded;
          else if (existsSync(dirname(expanded))) defaultPath = dirname(expanded);
        } catch {
          defaultPath = undefined;
        }
      }
    }
    const owner = BrowserWindow.fromWebContents(event.sender) ?? mainWindow();
    const dialogOptions: Electron.OpenDialogOptions = {
      properties: ["openDirectory", "createDirectory"],
      ...(defaultPath !== undefined ? { defaultPath } : {}),
    };
    const result = await (owner && !owner.isDestroyed()
      ? dialog.showOpenDialog(owner, dialogOptions)
      : dialog.showOpenDialog(dialogOptions));
    return result.canceled ? null : (result.filePaths[0] ?? null);
  } finally {
    pickFolderInFlight = false;
  }
});

ipcMain.handle(IPC_CHANNELS.START_FILE_DRAG, async (event, payload: unknown) => {
  if (!trustedInvoke(event)) return false;
  const sender = event.sender;
  const frame = sender.mainFrame;
  const rawPath =
    typeof payload === "string"
      ? payload
      : typeof payload === "object" && payload !== null && !Array.isArray(payload)
        ? (payload as Record<string, unknown>)["path"]
        : undefined;
  return executeFileDrag(rawPath, {
    platform: process.platform,
    getFileIcon: (filePath) => app.getFileIcon(filePath, { size: "normal" }),
    fallbackIcon: () => nativeImage.createFromDataURL(FALLBACK_DRAG_ICON_DATA_URL),
    isSenderStillValid: () => {
      try {
        return !sender.isDestroyed() && sender.mainFrame === frame && trustedInvoke(event);
      } catch {
        return false;
      }
    },
    startDrag: (item) => sender.startDrag(item),
  });
});

ipcMain.handle(IPC_CHANNELS.SET_POWER_SAVE_BLOCK, (event, payload: unknown) => {
  if (!trustedInvoke(event)) return;
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) return;
  const record = payload as Record<string, unknown>;
  const key = validatePowerSaveKey(record["key"]);
  if (key === null) return;
  const mode = record["mode"];
  if (mode !== null && !isPowerSaveBlockMode(mode)) return;
  trackRendererLifecycle(event.sender);
  powerGuard.set(key, mode, event.sender.id);
});

function deliverThreadDeepLink(link: DesktopThreadDeepLink): void {
  const existingWin = mainWindow();
  const win = existingWin ?? (subsystemsInstalled ? createWindow() : undefined);
  // Only reveal an already-created window that has painted; a fresh cold-start window reveals on ready-to-show.
  if (existingWin !== undefined && !existingWin.isDestroyed() && (existingWin.isVisible() || existingWin.isMinimized())) {
    reveal(existingWin);
  }
  if (win !== undefined && !win.isDestroyed() && isAppUrl(win.webContents.getURL()) && deepLinkReadyContents.has(win.webContents)) {
    win.webContents.send(IPC_CHANNELS.DEEP_LINK, link);
    return;
  }
  if (pendingDeepLinks.length >= MAX_QUEUED_EVENTS) pendingDeepLinks.shift();
  pendingDeepLinks.push(link);
}

function deliverOpenFile(rawPath: string): boolean {
  const validPath = validateOpenFilePath(rawPath, process.platform);
  if (validPath === null) return false;
  const existingWin = mainWindow();
  const win = existingWin ?? (subsystemsInstalled ? createWindow() : undefined);
  if (existingWin !== undefined && !existingWin.isDestroyed() && (existingWin.isVisible() || existingWin.isMinimized())) {
    reveal(existingWin);
  }
  if (win !== undefined && !win.isDestroyed() && isAppUrl(win.webContents.getURL()) && openFileReadyContents.has(win.webContents)) {
    win.webContents.send(IPC_CHANNELS.OPEN_FILE, validPath);
    return true;
  }
  if (pendingOpenFiles.length >= MAX_QUEUED_EVENTS) pendingOpenFiles.shift();
  pendingOpenFiles.push(validPath);
  return true;
}

/** v1 DesktopClerk resumeProviderAuth pattern: a link to the app's own origin opens in the main window. */
function openAppLink(url: string | undefined): boolean {
  if (url === undefined || !isAppUrl(url)) return false;
  const win = mainWindow();
  if (win === undefined || !windowLoader.isLoaded(win)) {
    windowLoader.setPendingUrl(url);
    if (win === undefined && subsystemsInstalled) createWindow();
    return true;
  }
  void win.loadURL(url).catch(() => undefined);
  reveal(win);
  return true;
}

function openIncomingUrl(url: string | undefined): boolean {
  const classified = classifyIncomingDeepLink(url, applicationUrl);
  if (classified === null) return false;
  if (classified.kind === "thread") {
    deliverThreadDeepLink(classified);
    return true;
  }
  return openAppLink(classified.url);
}

/**
 * Builds the lazily loaded subsystems in the order main.ts built them at load before SB-02. Runs once, in whenReady,
 * before the tray, the menu and the first window: the updater, snapshot, passkey and browser installers register their
 * IPC handlers here, so they exist before any renderer can call them.
 */
function installSubsystems(m: Subsystems): void {
  lazy = m;
  const {
    applyGlobalBrowserUserAgent,
    connectRelayWebSocket,
    createBrowserDownloadManager,
    createBrowserPermissionDockBridge,
    createBrowserPromptBridge,
    createBrowserSessionManager,
    createCuaSafetyBridge,
    createDesktopUpdaterBackend,
    createExternalLauncher,
    createHostRunningWorkAdapter,
    createLocalPreviewProtocol,
    createPreviewManager,
    createScreenRelay,
    DesktopShellEnvironment,
    installBrowserClientHints,
    installBrowserPermissions,
    installDesktopPasskeyIpc,
    installMacSnapShotIpc,
    installPreviewEventForwarding,
    installPreviewIpc,
    MacPasskeyExecutor,
    normalizeScreenRecordingAccessStatus,
    packagedGuideAvailable,
    PasskeyBridgeServer,
    readMacActiveWindowContext,
  } = m;
  previewManager = createPreviewManager(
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
      onGuestPromptReset: (webContentsId) => promptBridge.cancelForWebContents(webContentsId),
      // Browser 4.1: agent profile tabs read their guest's partition back; download waits read the agent tab's records.
      browserPartitions: {
        partitionOf: (guestSession) => browserSessions?.partitionOfSession(guestSession),
        has: (partition) => browserSessions?.listPartitions().includes(partition) === true,
      },
      downloads: () => browserDownloads?.listDownloads() ?? [],
      onPersonDialog: ({ webContentsId, tabId, dialog: info, answer }) => {
        if (info.type === "prompt") {
          // B-P0-2: Route user-owned window.prompt() to the renderer input dialog bridge;
          // fails closed ({ accept: false }) when cancelled or when no renderer prompt listener is active.
          void promptBridge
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
  screenRelay = createScreenRelay({
    guide: { showPermissionGuide: lazy.showPermissionGuide, closePermissionGuide: lazy.closePermissionGuide },
    permissionGuideAvailable: packagedGuideAvailable(process.platform, app.isPackaged),
    automation: previewManager.automation,
    connect: connectRelayWebSocket,
    machine: hostname(),
    log,
  });
  shellEnvironment = new DesktopShellEnvironment(process.env, {
    platform: process.platform,
    homeDirectory: homedir(),
    cacheFile: join(app.getPath("userData"), "shell-environment-cache.json"),
    log,
  });
  externalLauncher = createExternalLauncher({
    platform: process.platform,
    getEnv: () => hostEnv,
    homeDirectory: homedir(),
    showItemInFolder: (filePath) => shell.showItemInFolder(filePath),
    openPath: (filePath) => shell.openPath(filePath),
  });
  cuaSafetyBridge = createCuaSafetyBridge({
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
  passkeyBridgeServer = new PasskeyBridgeServer({
    executor: passkeyExecutor,
    ...(process.platform === "darwin" ? { runtimeDir: join(app.getPath("userData"), "pk") } : {}),
    log,
  });
  runningWorkAdapterRef = createHostRunningWorkAdapter({ source: supervisor });
  desktopUpdaterBackend = createDesktopUpdaterBackend({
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
    getBroadcastTargets: () =>
      liveAppWindows()
        .filter((win) => isAppUrl(win.webContents.getURL()))
        .map((win) => win.webContents),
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
    openVerifiedArtifact: (filePath) => shell.openPath(filePath),
    quitApp: () => app.quit(),
    // Windows: the update helper waits for the host this app started (it runs from the install folder).
    hostProcessId: () => (supervisor.state.mode === "owned" ? supervisor.state.pid : null),
    log,
  });
  macSnapShotIpc = installMacSnapShotIpc({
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
    readActiveWindowContext: ({ includeAccessibility }) =>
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
  });
  desktopPasskeyController = installDesktopPasskeyIpc({
    ipcMain,
    bridge: passkeyBridgeServer,
    isTrustedInvoke: trustedInvoke,
    getBroadcastTargets: () =>
      liveAppWindows()
        .filter((win) => isAppUrl(win.webContents.getURL()))
        .map((win) => win.webContents),
    log,
  });
  localPreviewProtocol = createLocalPreviewProtocol();
  permissionDock = createBrowserPermissionDockBridge({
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
  promptBridge = createBrowserPromptBridge({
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
  browserDownloads = createBrowserDownloadManager({
    log,
    isAgentOrBackground: (wc) => previewManager.isAgentOrBackgroundWebContents(wc.id),
    getDownloadsDir: () => app.getPath("downloads"),
  });
  browserSessions = createBrowserSessionManager<Electron.Session>({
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
  installPreviewIpc({
    ipcMain,
    manager: previewManager,
    sessions: browserSessions,
    downloads: browserDownloads,
    prompts: promptBridge,
    isTrustedAppFrame: trustedInvoke,
    log,
  });
  installPreviewEventForwarding(
    previewManager,
    (channel, ...args) => {
      for (const win of liveAppWindows()) {
        if (isAppUrl(win.webContents.getURL())) win.webContents.send(channel, ...args);
      }
    },
    { downloads: browserDownloads },
  );
  subsystemsInstalled = true;
}

// v1 DesktopClerk: take the single-instance lock before anything else starts, and queue
// second-instance / open-url / open-file events until the window exists (macOS hands launching links
// and files before ready).
if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  const pendingOpenUrls: string[] = [];
  let handleOpenUrl = (url: string) => {
    if (classifyIncomingDeepLink(url, applicationUrl) === null) return false;
    pendingOpenUrls.push(url);
    return true;
  };
  let handleOpenFile = (filePath: string) => {
    const validPath = validateOpenFilePath(filePath, process.platform);
    if (validPath === null) return false;
    if (pendingOpenFiles.length >= MAX_QUEUED_EVENTS) pendingOpenFiles.shift();
    pendingOpenFiles.push(validPath);
    return true;
  };
  app.on("open-url", (event, url) => {
    if (handleOpenUrl(url)) event.preventDefault();
  });
  app.on("open-file", (event, filePath) => {
    if (handleOpenFile(filePath)) event.preventDefault();
  });
  // A second launch before installSubsystems() ran waits for it: windows need the browser and IPC bridges.
  const secondInstancesBeforeBoot: string[][] = [];
  const onSecondInstance = (argv: string[]) => {
    if (argv.some((value) => openIncomingUrl(value))) return;
    const win = mainWindow();
    if (win === undefined) createWindow();
    else reveal(win);
  };
  app.on("second-instance", (_event, argv) => {
    if (subsystemsInstalled) onSecondInstance(argv);
    else if (secondInstancesBeforeBoot.length < MAX_QUEUED_EVENTS) secondInstancesBeforeBoot.push(argv);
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
      dialog.showErrorBox(DISPLAY_NAME, detail);
      app.exit(1);
      return;
    }
    // BD-202: pin defaultSession to native UA and set global Clean Chromium app.userAgentFallback before browser partitions start.
    lazy.applyGlobalBrowserUserAgent({ app, defaultSession: session.defaultSession, chromeVersion: process.versions.chrome });
    cuaSafetyBridge.start();
    log(`start ${DISPLAY_NAME} ${versionLabel} host=${hostBinary} port=${HOST_PORT} data=${DATA_DIR}`);
    if (hostStart.command !== hostBinary) log(`host starts through ${hostStart.command}`);
    if (hostStart.launcherMissing) {
      log("host launcher missing from this app bundle: starting the host directly (headless browsers it starts may show this app's icon in the Dock on macOS 27)");
    }
    log(`engine helper: ${engineHelperEntry ?? "none (Cursor, OpenCode and Muse are not offered)"}`);
    log(`forge helper: ${forgeHelperEntry ?? "none (forge providers are unavailable)"}`);
    log(`browser helper: ${browserHelperEntry ?? "none (headless browser helper is unavailable)"}`);
    log(`speech helper: ${speechHelperEntry ?? "none (local voice input is unavailable)"}`);
    // v1 DesktopAppIdentity.configure: About shows the app version and the build commit.
    app.setAboutPanelOptions({
      applicationName: DISPLAY_NAME,
      applicationVersion: app.getVersion(),
      version: versionLabel,
    });
    registerDesktopProtocol(scheme, webRoot);
    // Making this app the OS default for its schemes (LaunchServices / registry writes) does not route this run's links
    // (open-url and argv are handled below): it waits for the first paint (SB-01).
    afterFirstPaint.run("protocol-client registration", () =>
      registerDefaultProtocolClients(app, {
        // Dev, Nightly, and Release each register their own scheme (goat2-dev / goat2-nightly / goat2) and
        // never steal v1's goat-thread:// while coexisting. Nightly and Release also ignore
        // GOAT2_REGISTER_THREAD_PROTOCOL=1 (Dev keeps that opt-in).
        isDevelopment: true,
        allowThreadProtocol: IS_DEV_CHANNEL,
        isPackaged: app.isPackaged,
        platform: process.platform,
        env: process.env,
        desktopScheme: scheme,
        execPath: process.execPath,
        argv: process.argv,
        defaultApp: process.defaultApp,
        log,
      }),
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
    // The last login-shell answer starts the host at once; the probe refreshes it for later starts.
    // Without one (first launch, new shell), every host start waits for the probe, the menu's Start
    // Host included: started from Finder the host would otherwise not find codex & co, and a running
    // host cannot take the answer later (review shellenv-4).
    // v1 retries a login shell that does not answer (30 s, 2 min, 10 min, review shellenv2-1); a later
    // answer reaches the next host start, and Restart Host… applies it to the running one.
    const cached = shellEnvironment.installCached(hostEnv);
    const discovery = shellEnvironment.startDiscovery(hostEnv, {
      onLateAnswer: () => {
        void externalLauncher.getAvailableEditors({ forceRefresh: true }).catch(() => undefined);
        log("shell environment: the login shell answered on a retry; Restart Host… gives the running host its PATH");
      },
    });
    void discovery.first.then((answered) => {
      if (answered) void externalLauncher.getAvailableEditors({ forceRefresh: true }).catch(() => undefined);
      log(`shell environment: ${answered ? "login shell answered" : "login shell did not answer (retrying)"}`);
    });
    log(`shell environment: ${cached ? "cached answer applied" : "no cached answer, waiting for the login shell"}`);
    const passkeyBridgeReady: Promise<unknown> =
      process.platform === "darwin"
        ? passkeyBridgeServer.start().catch((error: unknown) => {
            log(`passkeys: failed to start macOS passkey bridge socket: ${String(error)}`);
            return null;
          })
        : Promise.resolve(null);
    // Only host starts wait for these; the window below loads at once.
    const hostEnvironmentReady: Promise<unknown> = Promise.all([
      cached ? Promise.resolve() : discovery.first,
      passkeyBridgeReady,
      shippedHostVersionReady,
    ]);
    const startHost = () => void hostEnvironmentReady.then(() => supervisor.start());
    const restartHost = () => {
      const win = mainWindow();
      if (supervisor.state.mode === "attached") {
        void restartAttachedHost(win);
        return;
      }
      const options = {
        type: "warning" as const,
        message: desktopText("hostRestartPrompt"),
        detail: desktopText("hostRestartDetail"),
        buttons: [desktopText("hostRestartButton"), desktopText("cancel")],
        defaultId: 1,
        cancelId: 1,
      };
      void (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options)).then(({ response }) => {
        if (response === 0) void hostEnvironmentReady.then(() => supervisor.restart());
      });
    };
    const applicationMenuActions = {
      displayName: DISPLAY_NAME,
      platform: process.platform,
      startHost,
      restartHost,
      ...(!IS_DEV_CHANNEL && desktopUpdaterBackend.hasUpdateFeed
        ? {
            checkForUpdates: () => {
              activateTrayWindow();
              void lazy.checkForUpdatesFromMenu({
                displayName: DISPLAY_NAME,
                updates: desktopUpdaterBackend.updates,
                showMessageBox: (options) => {
                  const win = mainWindow();
                  return win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options);
                },
              });
            },
          }
        : {}),
      zoomMain,
      runMainContentsCommand,
    };
    refreshApplicationMenu = () => configureApplicationMenu(applicationMenuActions);
    refreshApplicationMenu();
    desktopUpdaterBackend.configure();
    macSnapShotIpc.syncShortcut();
    const queuedStartupUrls = pendingOpenUrls.splice(0);
    handleOpenUrl = openIncomingUrl;
    handleOpenFile = deliverOpenFile;
    for (const url of queuedStartupUrls) openIncomingUrl(url);
    for (const value of process.argv) openIncomingUrl(value);
    if (liveAppWindows().length === 0) createWindow();
    syncWindowsStartMenuShortcutAumid({
      platform: process.platform,
      isPackaged: app.isPackaged,
      identity: CHANNEL,
      execPath: process.execPath,
      appDataDir: process.env.APPDATA,
      existsSync,
      readShortcutLink: (shortcutPath) => shell.readShortcutLink(shortcutPath),
      writeShortcutLink: (shortcutPath, operation, options) => shell.writeShortcutLink(shortcutPath, operation, options),
      log,
    });
    // The first window is loading: the tray and the system-wake hooks are built while its renderer starts (SB-01). No
    // tray feed can come before this: it comes from the page over IPC, on a later turn.
    desktopTray = safeInstallDesktopTray(process.platform, process.env, () => lazy.installDesktopTray({ platform: process.platform, appName: DISPLAY_NAME,
      createImage: () => nativeImage.createEmpty(), createTray: image => {
        const tray = new Tray(image);
        return { setContextMenu: menu => tray.setContextMenu(menu as Electron.Menu), setToolTip: text => tray.setToolTip(text),
          on: (_event, listener) => tray.on("click", listener), destroy: () => tray.destroy() };
      },
      buildMenu: items => Menu.buildFromTemplate(items),
      actions: { inbox: () => pickTrayAction({ kind: 'inbox' }),
        openThread: thread => pickTrayAction({ kind: 'open-thread', threadId: thread.threadId }),
        openBot: bot => pickTrayAction({ kind: 'open-bot', botId: bot.botId, threadId: bot.threadId }),
        stopAllComputerUse: () => {
          if (liveAppWindows().length > 0) {
            pickTrayAction({ kind: 'stop-all-computer-use' });
          } else {
            void stopAllComputerUseFromMain().then((outcome) => {
              if (outcome.ok) {
                desktopTray?.updateComputerUse(null);
              } else {
                pickTrayAction({ kind: 'stop-all-computer-use' });
              }
            });
          }
        },
        openApp: activateTrayWindow, newThread: () => pickTrayAction({ kind: 'new-thread' }), quit: () => app.quit() },
    }), log) ?? undefined;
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
    // The person activated the app (Dock click): a window still loading after a background relaunch shows normally.
    startedInBackground.take();
    // Before installSubsystems() whenReady opens the first window itself.
    if (subsystemsInstalled && liveAppWindows().length === 0) createWindow();
  });
}

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});
// v1 PreviewManager finalizer (Manager.ts:3307): close every browser tab, which detaches its debugger. Quitting
// waits for it once (at most 2 s), then exits. will-quit only fires after before-quit let the quit through (host
// stopped or detached) and every window closed, so nothing is left to run; a second app.quit() from here was
// ignored and left the main process alive with no window and no host (the Dev install could not replace it).
const PREVIEW_CLOSE_ON_QUIT_MS = 2_000;
let previewClosedForQuit = false;
let previewClosingForQuit = false;
app.on("will-quit", (event) => {
  // The quit goes ahead (before-quit let it through): startup work still waiting for the first paint never starts.
  afterFirstPaint.cancel();
  if (!subsystemsInstalled) {
    // Quitting before whenReady installed the subsystems: no browser, updater or bridge exists to close.
    subsystemsAbandoned = true;
    backgroundThrottling.releaseAll();
    powerGuard.releaseAll();
    return;
  }
  desktopUpdaterBackend.clearQuittingForUpdate();
  backgroundThrottling.releaseAll();
  cuaSafetyBridge.dispose();
  powerGuard.releaseAll();
  permissionDock.destroy();
  browserDownloads.dispose();
  macSnapShotIpc.dispose();
  localPreviewProtocol.revokeAll();
  if (previewClosedForQuit) {
    desktopUpdaterBackend.dispose();
    return;
  }
  event.preventDefault();
  if (previewClosingForQuit) return;
  previewClosingForQuit = true;
  void (async () => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timedOut = new Promise<"timeout">((resolveTimeout) => {
      timer = setTimeout(() => resolveTimeout("timeout"), PREVIEW_CLOSE_ON_QUIT_MS);
    });
    // The tab relay first, so no host request reaches a tab while the browser closes.
    screenRelay.stop();
    const outcome = await Promise.race([
      Promise.allSettled([previewManager.destroy(), desktopPasskeyController.dispose()]).then((results) => {
        for (const result of results) {
          if (result.status === "rejected") log(`browser or passkey close on quit failed: ${String(result.reason)}`);
        }
        return "closed" as const;
      }),
      timedOut,
    ]);
    clearTimeout(timer);
    if (outcome === "timeout") log(`browser or passkey close on quit took over ${PREVIEW_CLOSE_ON_QUIT_MS} ms; quitting anyway`);
    // Always asked, also when this quit comes from an update: an install still staging is waited for (exiting
    // mid-staging left its disk image attached in a staging folder), one already handed to its helper is not staged
    // again, and install-on-quit installs a downloaded update.
    try {
      await desktopUpdaterBackend.installOnQuit();
    } catch (error) {
      log(`update install on quit failed: ${String(error)}`);
    }
    desktopUpdaterBackend.dispose();
    previewClosedForQuit = true;
    app.exit(0);
  })();
});

// Quitting ends this machine's work when the app started the host: hold the quit until the host and
// its whole process group are gone. If that host still runs work, ask first (PRD /lifecycle "앱을 끌
// 때"): keep it running in the background (it detaches and becomes owner "service"; the next app
// start attaches to it), quit and stop it, or cancel. An attached host is only disconnected
// (supervisor.stop() sends it nothing). Also kill a login-shell probe still running (its deadline
// timer would die with the app).
let hostStopped = false;
let quitting = false;
/**
 * The next quit attempt comes from a signal (terminal closed): nobody can answer, so that attempt
 * does not ask. Read and cleared at the start of each attempt, and cleared when an attempt is
 * cancelled, so it never carries over to a later quit by a person.
 */
let quitFromSignal = false;

async function confirmQuit(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
  // The count and the answer are about one host: if it changed while asking (crash restart,
  // detach), ask again about the current one.
  for (;;) {
    const asked = { pid: supervisor.state.pid, mode: supervisor.state.mode };
    const answer = await confirmQuitOnce(ask);
    if (supervisor.state.pid === asked.pid && supervisor.state.mode === asked.mode) return answer;
    if (answer === "cancel") return "cancel";
    log("quit: the host changed while asking; asking again");
  }
}

async function confirmQuitOnce(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
  const ownedLive = supervisor.state.mode === "owned" && supervisor.state.pid !== null;
  const prompt = quitPrompt({
    ask,
    ownedLive,
    work: ask && ownedLive ? await supervisor.workStatus() : null,
  });
  if (prompt.kind === "none") return "stop";
  const options = {
    type: "question" as const,
    ...quitDialogText(prompt),
    buttons: quitButtons(),
    defaultId: 0,
    cancelId: 2,
  };
  const win = mainWindow();
  const { response } = await (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options));
  return response === 0 ? "keep" : response === 1 ? "stop" : "cancel";
}

app.on("before-quit", (event) => {
  if (hostStopped) return;
  event.preventDefault();
  // A quit while whenReady still awaits the subsystem chunk: no host was started yet, so nothing can cancel this quit
  // (no question is asked), and whenReady must not install the subsystems or open a window after it.
  if (!subsystemsInstalled) subsystemsAbandoned = true;
  if (quitting || supervisor.state.phase === "stopping") return;
  quitting = true;
  const ask = !quitFromSignal && !(subsystemsInstalled && desktopUpdaterBackend.isQuittingForUpdate());
  quitFromSignal = false;
  void (async () => {
    const answer = await confirmQuit(ask);
    if (answer === "cancel") {
      log("quit: cancelled, work keeps running");
      quitting = false;
      // A swap helper may already wait for this app to exit: it must not swap under the app that keeps running.
      if (subsystemsInstalled) await desktopUpdaterBackend.cancelHandOff();
      // A signal that arrived while the question was open does not decide a later quit.
      quitFromSignal = false;
      return;
    }
    if (answer === "keep" && !(await supervisor.detachAndRelease())) {
      log("quit: the host did not detach; nothing stopped");
      const win = mainWindow();
      const failed = {
        type: "warning" as const,
        message: desktopText("backgroundFailure"),
        detail: desktopText("backgroundFailureDetail"),
        buttons: [desktopText("ok")],
      };
      await (win ? dialog.showMessageBox(win, failed) : dialog.showMessageBox(failed));
      quitting = false;
      if (subsystemsInstalled) await desktopUpdaterBackend.cancelHandOff();
      quitFromSignal = false;
      return;
    }
    log(supervisor.state.mode === "attached" ? "quit: disconnecting from the host (it keeps running)" : "quit: stopping host group");
    if (subsystemsInstalled) cuaSafetyBridge.dispose();
    powerGuard.releaseAll();
    await Promise.allSettled([supervisor.stop(), ...(subsystemsInstalled ? [shellEnvironment.stop()] : [])]);
    hostStopped = true;
    log("quit: host stopped or disconnected");
    app.quit();
  })();
});
// A terminal that launched the app closing (SIGHUP) quits it the same way. Only SIGKILL skips this;
// then the host sees stdin close and exits on its own (host contract).
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const)
  process.on(signal, () => {
    quitFromSignal = true;
    app.quit();
  });

const settingsDeps = (event: Electron.IpcMainInvokeEvent) => ({
  trustedInvoke,
  platform: process.platform,
  openExternal: (url: string) => shell.openExternal(url),
  resolveTarget: (rawTarget: unknown) =>
    lazy.resolveLocalGuideTarget(rawTarget, process.execPath, { dataDir: DATA_DIR }),
  showGuide: async (permission: "accessibility" | "screen-recording", target?: MacPermissionTarget) => {
    try {
      const ownBundle = lazy.ownGuideBundle(process.execPath);
      const canonicalOwn = ownBundle
        ? (lazy.resolveTrustedGuideTarget(ownBundle, "local", process.execPath) ?? ownBundle)
        : undefined;
      const isHelperTarget = target !== undefined && target.bundlePath !== canonicalOwn;
      await lazy.showPermissionGuide(randomUUID(), permission, "local", {
        owner: BrowserWindow.fromWebContents(event.sender),
        ...(target ? { target } : {}),
        ...(isHelperTarget
          ? { isGranted: () => cuaSafetyBridge.checkPermissionGrant(permission) }
          : {}),
        onGranted: () => {
          void cuaSafetyBridge.invalidateReadiness();
        },
      });
    } catch (error) {
      log(`Could not show permission helper: ${String(error)}`);
    }
  },
});
ipcMain.handle(IPC_CHANNELS.OPEN_SYSTEM_SETTINGS, (event, pane: unknown, target: unknown) =>
  lazy.openSystemSettings(event, pane, settingsDeps(event), target),
);
ipcMain.handle(IPC_CHANNELS.OPEN_PERMISSION_GUIDE, (event, pane: unknown, target: unknown) =>
  lazy.openPermissionGuide(event, pane, settingsDeps(event), target),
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
