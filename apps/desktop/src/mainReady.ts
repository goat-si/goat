import { app, dialog, Menu, nativeImage, shell, Tray, type BrowserWindow } from "electron";
import type { DesktopChannelIdentity } from "./app/desktopChannel.ts";
import { registerDefaultProtocolClients } from "./app/deepLinks.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import {
  applyWindowsAppUserModelId,
  safeInstallDesktopTray,
} from "./notifications/desktopPlatformIdentity.ts";
import { MENU_ACTION_CHANNEL } from "./preview/mainChannels.ts";
import { resetAppearanceFromMenu } from "./window/appearanceSafeMode.ts";
import type { DesktopApplicationMenuActions, MainWindowContentsCommand, MainWindowZoomDirection } from "./window/DesktopApplicationMenu.ts";

export function configurePreReadyDesktopIdentity(runtimeAppName: string, identity: DesktopChannelIdentity): void {
  app.setName(runtimeAppName);
  applyWindowsAppUserModelId({
    platform: process.platform,
    identity,
    setAppUserModelId: (id) => app.setAppUserModelId(id),
    setToastActivatorCLSID: (id) => app.setToastActivatorCLSID(id),
  });
}

type Subsystems = typeof import("./mainSubsystems.ts");

export function logDesktopStartup(input: {
  readonly log: (line: string) => void;
  readonly DISPLAY_NAME: string;
  readonly versionLabel: string;
  readonly hostBinary: string;
  readonly HOST_PORT: number;
  readonly DATA_DIR: string;
  readonly hostStart: { readonly command: string; readonly launcherMissing: boolean };
}): void {
  const { log, DISPLAY_NAME, versionLabel, hostBinary, HOST_PORT, DATA_DIR, hostStart } = input;
  log(`start ${DISPLAY_NAME} ${versionLabel} host=${hostBinary} port=${HOST_PORT} data=${DATA_DIR}`);
  if (hostStart.command !== hostBinary) log(`host starts through ${hostStart.command}`);
  if (hostStart.launcherMissing) {
    log("host launcher missing from this app bundle: starting the host directly (headless browsers it starts may show this app's icon in the Dock on macOS 27)");
  }
  if (process.platform === "linux") {
    void import("./app/chromiumSandboxRuntime.ts")
      .then((m) => m.chromiumSandbox(log)?.start())
      .catch((error: unknown) => log(`linux sandbox: state unknown: ${String(error)}`));
  }
  if (process.platform === "darwin") {
    void import("./window/openSyllable.ts")
      .then((m) => m.finishSyllableBeforeCommandKeys({ isPackaged: app.isPackaged, resourcesPath: process.resourcesPath, log }))
      .catch((error: unknown) => log(`command keys: not watched: ${String(error)}`));
  }
  setDesktopAboutPanel(DISPLAY_NAME, versionLabel);
}

export function setDesktopAboutPanel(displayName: string, versionLabel: string): void {
  // v1 DesktopAppIdentity.configure: About shows the app version and the build commit.
  app.setAboutPanelOptions({
    applicationName: displayName,
    applicationVersion: app.getVersion(),
    version: versionLabel,
  });
}

function protocolClientOptions(input: { readonly IS_DEV_CHANNEL: boolean; readonly scheme: string; readonly log: (line: string) => void }) {
  const { IS_DEV_CHANNEL, scheme, log } = input;
  return {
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
  };
}

export function registerProtocolClients(input: Parameters<typeof protocolClientOptions>[0]): void {
  const register = () => registerDefaultProtocolClients(app, protocolClientOptions(input));
  if (process.platform !== "linux" || !app.isPackaged) {
    register();
    return;
  }
  void import("./app/linuxDesktopEntry.ts").then(async ({ registerLinuxTarballDesktopEntry, refreshLinuxDesktopEntries }) => {
    if (!process.env.APPIMAGE && await registerLinuxTarballDesktopEntry({ execPath: process.execPath, scheme: input.scheme, log: input.log })) return;
    await refreshLinuxDesktopEntries({ execPath: process.env.APPIMAGE || process.execPath, scheme: input.scheme, log: input.log });
    register();
  }).catch((error: unknown) => {
    input.log(`Linux desktop registration failed: ${String(error)}`);
    register();
  });
}

export function beginDesktopHostStart(input: {
  readonly log: (line: string) => void;
  readonly shellEnvironment: InstanceType<Subsystems["DesktopShellEnvironment"]>;
  readonly hostEnv: NodeJS.ProcessEnv;
  readonly externalLauncher: ReturnType<Subsystems["createExternalLauncher"]>;
  readonly passkeyBridgeServer: InstanceType<Subsystems["PasskeyBridgeServer"]>;
  readonly shippedHostVersionReady: Promise<void>;
  readonly supervisor: HostSupervisor;
  readonly mainWindow: () => BrowserWindow | undefined;
  readonly DATA_DIR: string;
}): { readonly startHost: () => void; readonly restartHost: () => void } {
  const { log, shellEnvironment, hostEnv, externalLauncher, passkeyBridgeServer, shippedHostVersionReady, supervisor, mainWindow, DATA_DIR } = input;
  // Apply the last cached login-shell answer (plus well-known CLI dirs and macOS UTF-8 LC_CTYPE)
  // at once and warm/refresh the login shell asynchronously in the background (with v1's bounded
  // retries: 30 s, 2 min, 10 min). Attaching to an already-running host never waits on the login
  // shell or passkey bridge (only shippedHostVersionReady). Spawning a new host awaits only fast
  // session-CA recovery on warm caches without owed live-only settings, a bounded cold-launch wait
  // when uncached, or LIVE_ANSWER_WAIT_MS when the cache names uncached credentials/proxies (#5591, #5613).
  const cached = shellEnvironment.installCached(hostEnv);
  let spawnGateSettled = false;
  const discovery = shellEnvironment.startDiscovery(hostEnv, {
    onLateAnswer: () => {
      void externalLauncher.getAvailableEditors({ forceRefresh: true }).catch(() => undefined);
      log("shell environment: the login shell answered on a retry; Restart Host… gives the running host its PATH");
    },
  });
  void discovery.first.then((answered) => {
    if (answered) void externalLauncher.getAvailableEditors({ forceRefresh: true }).catch(() => undefined);
    log(
      `shell environment: ${answered && !cached && spawnGateSettled ? "login shell answered late (Restart Host applies it)" : answered ? "login shell answered" : "no answer (retrying)"}`,
    );
  });
  log(
    `shell environment: ${cached ? (shellEnvironment.needsLiveAnswer ? "cached, waiting for uncached settings" : "cached, refreshing in background") : "uncached, bounded wait"}`,
  );
  const passkeyBridgeReady: Promise<unknown> =
    process.platform === "darwin"
      ? passkeyBridgeServer.start().catch((error: unknown) => {
          log(`passkeys: failed to start macOS passkey bridge socket: ${String(error)}`);
          return null;
        })
      : Promise.resolve(null);
  // Attaching to an already-running host only needs the shipped host version; spawning a new host
  // waits for session CA / bounded login-shell readiness and the passkey bridge. Windows load at once.
  const hostSpawnReady: Promise<unknown> = Promise.all([
    shellEnvironment.hostStartReady(discovery.first, cached),
    passkeyBridgeReady,
  ]).finally(() => {
    spawnGateSettled = true;
  });
  supervisor.setSpawnReady(hostSpawnReady);
  const hostEnvironmentReady: Promise<unknown> = Promise.all([
    shippedHostVersionReady,
  ]);
  const startHost = () => void hostEnvironmentReady.then(() => supervisor.start());
  const restartHost = () => {
    const win = mainWindow();
    if (supervisor.state.mode === "attached") {
      // Its own chunk (the boot chunk has a byte budget): only this menu command reaches it.
      void import("./app/restartAttachedHost.ts").then(({ restartAttachedHost }) =>
        restartAttachedHost(win, { dataDir: DATA_DIR, ownerId: hostEnv.GOAT2_APP_OWNER_ID ?? "", supervisor }),
      );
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
  return { startHost, restartHost };
}

export function desktopMenuActions(input: {
  readonly DISPLAY_NAME: string;
  readonly IS_DEV_CHANNEL: boolean;
  readonly desktopUpdaterBackend: ReturnType<Subsystems["createDesktopUpdaterBackend"]>;
  readonly lazy: Subsystems;
  readonly startHost: () => void;
  readonly restartHost: () => void;
  readonly zoomMain: (direction: MainWindowZoomDirection) => void;
  readonly runMainContentsCommand: (command: MainWindowContentsCommand) => void;
  readonly activateTrayWindow: () => void;
  readonly mainWindow: () => BrowserWindow | undefined;
  /** Loaded in safe mode when the main window's page has crashed and has no URL of its own. */
  readonly applicationUrl: string;
  /** Help menu (#5631). */
  readonly showLogs: () => void;
  readonly showCrashReports: () => void;
  readonly copyDiagnostics: () => void;
  readonly keepOnTop: NonNullable<DesktopApplicationMenuActions["keepOnTop"]>;
}) {
  const { DISPLAY_NAME, IS_DEV_CHANNEL, desktopUpdaterBackend, lazy, startHost, restartHost, zoomMain, runMainContentsCommand, activateTrayWindow, mainWindow } = input;
  let checking = false;
  const applicationMenuActions = {
    displayName: DISPLAY_NAME,
    platform: process.platform,
    startHost,
    restartHost,
    ...(!IS_DEV_CHANNEL && desktopUpdaterBackend.hasUpdateFeed
      ? {
          checkForUpdates: () => {
            if (checking) return;
            const win = mainWindow();
            const original = win && !win.isDestroyed() && !win.webContents.isDestroyed() &&
              !win.webContents.isCrashed() && !win.webContents.isLoadingMainFrame() ? win : undefined;
            activateTrayWindow();
            checking = true;
            void lazy.checkForUpdatesFromMenu({
              displayName: DISPLAY_NAME,
              updates: desktopUpdaterBackend.updates,
              readySnooze: desktopUpdaterBackend.ipc.readySnooze,
              showInAppUpdateWindow: (result) => desktopUpdaterBackend.ipc.presentMenuResult(original, result),
              showMessageBox: (options) => {
                const win = mainWindow();
                return win && !win.isDestroyed() ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options);
              },
            }).finally(() => { checking = false; });
          },
        }
      : {}),
    zoomMain,
    runMainContentsCommand,
    openSettings: () => {
      activateTrayWindow();
      const contents = mainWindow()?.webContents;
      if (contents && !contents.isDestroyed()) contents.send(MENU_ACTION_CHANNEL, "open-settings");
    },
    openShortcutsHelp: () => {
      activateTrayWindow();
      const contents = mainWindow()?.webContents;
      if (contents && !contents.isDestroyed()) contents.send(MENU_ACTION_CHANNEL, "open-shortcuts-help");
    },
    resetAppearance: () => {
      activateTrayWindow();
      resetAppearanceFromMenu(mainWindow()?.webContents, MENU_ACTION_CHANNEL, input.applicationUrl);
    },
    showLogs: input.showLogs,
    showCrashReports: input.showCrashReports,
    copyDiagnostics: input.copyDiagnostics,
    keepOnTop: input.keepOnTop,
  };
  return applicationMenuActions;
}

function desktopTrayOptions(input: {
  readonly DISPLAY_NAME: string;
  readonly pickTrayAction: (action: import("./tray/trayMenuPayload.ts").TrayAction) => void;
  readonly liveAppWindows: () => BrowserWindow[];
  readonly stopAllComputerUseFromMain: () => Promise<{ readonly ok: boolean }>;
  readonly onComputerUseCleared: () => void;
  readonly activateTrayWindow: () => void;
}): Parameters<Subsystems["installDesktopTray"]>[0] {
  const { DISPLAY_NAME, pickTrayAction, liveAppWindows, stopAllComputerUseFromMain, activateTrayWindow } = input;
  const desktopTray = { updateComputerUse: (_value: null) => input.onComputerUseCleared() };
  return {
    platform: process.platform,
    appName: DISPLAY_NAME,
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
  };
}

export function installDesktopTraySafe(
  input: Parameters<typeof desktopTrayOptions>[0] & {
    readonly identity: DesktopChannelIdentity;
    // main.ts passes `(options) => lazy.installDesktopTray(options)` so its ready handler keeps the tray call in view
    // (mainPostPaint/startupImportGraph pin it after createWindow() and installSubsystems()).
    readonly install: Subsystems["installDesktopTray"];
    readonly log: (line: string) => void;
  },
): ReturnType<Subsystems["installDesktopTray"]> | undefined {
  if (process.platform === "win32") {
    void import("./notifications/windowsStartMenu.ts")
      .then((m) => m.maintainWindowsStartMenu({ app, shell }, input.identity, input.log))
      .catch((error: unknown) => input.log("start menu upkeep failed: " + String(error)));
  }
  return (
    safeInstallDesktopTray(
      process.platform,
      process.env,
      () => input.install(desktopTrayOptions(input)),
      input.log,
    ) ?? undefined
  );
}
