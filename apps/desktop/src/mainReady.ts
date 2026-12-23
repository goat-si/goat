import { existsSync } from "node:fs";
import { app, dialog, Menu, nativeImage, shell, Tray, type BrowserWindow } from "electron";
import type { DesktopChannelIdentity } from "./app/desktopChannel.ts";
import { registerDefaultProtocolClients } from "./app/deepLinks.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import {
  applyWindowsAppUserModelId,
  safeInstallDesktopTray,
  syncWindowsStartMenuShortcutAumid,
} from "./notifications/desktopPlatformIdentity.ts";
import { MENU_ACTION_CHANNEL } from "./preview/mainChannels.ts";
import { resetAppearanceFromMenu } from "./window/appearanceSafeMode.ts";
import type { MainWindowContentsCommand, MainWindowZoomDirection } from "./window/DesktopApplicationMenu.ts";

export function configurePreReadyDesktopIdentity(runtimeAppName: string, identity: DesktopChannelIdentity): void {
  app.setName(runtimeAppName);
  applyWindowsAppUserModelId({
    platform: process.platform,
    identity,
    setAppUserModelId: (id) => app.setAppUserModelId(id),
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
    void import("./app/linuxSandboxProbe.ts")
      .then((m) => m.logLinuxStartupSandboxStatus(process.execPath, process.argv, process.env, log))
      .catch(() => undefined);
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
  // The last login-shell answer is in the host env at once; the probe refreshes it for later starts.
  // Without one (first launch, new shell), every host start waits for the probe, the menu's Start
  // Host included: started from Finder the host would otherwise not find codex & co, and a running
  // host cannot take the answer later (review shellenv-4).
  // v1 retries a login shell that does not answer (30 s, 2 min, 10 min, review shellenv2-1); a later
  // answer reaches the next host start, and Restart Host… applies it to the running one.
  // With a cached answer a host start still gives the login shell a bounded wait (hostStartReady): credentials and
  // proxies are never cached, and an export added since the cache was written must reach this host (#5591, #5613).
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
  log(
    `shell environment: ${cached ? (shellEnvironment.needsLiveAnswer ? "cached answer applied, waiting for the login shell's uncached settings" : "cached answer applied") : "no cached answer, waiting for the login shell"}`,
  );
  const passkeyBridgeReady: Promise<unknown> =
    process.platform === "darwin"
      ? passkeyBridgeServer.start().catch((error: unknown) => {
          log(`passkeys: failed to start macOS passkey bridge socket: ${String(error)}`);
          return null;
        })
      : Promise.resolve(null);
  // Only host starts wait for these; the window below loads at once.
  const hostEnvironmentReady: Promise<unknown> = Promise.all([
    shellEnvironment.hostStartReady(discovery.first, cached),
    passkeyBridgeReady,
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
}) {
  const { DISPLAY_NAME, IS_DEV_CHANNEL, desktopUpdaterBackend, lazy, startHost, restartHost, zoomMain, runMainContentsCommand, activateTrayWindow, mainWindow } = input;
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
  syncWindowsStartMenuShortcutAumid({
    platform: process.platform,
    isPackaged: app.isPackaged,
    identity: input.identity,
    execPath: process.execPath,
    appDataDir: process.env.APPDATA,
    existsSync,
    readShortcutLink: (shortcutPath) => shell.readShortcutLink(shortcutPath),
    writeShortcutLink: (shortcutPath, operation, options) => shell.writeShortcutLink(shortcutPath, operation, options),
    log: input.log,
  });
  return (
    safeInstallDesktopTray(
      process.platform,
      process.env,
      () => input.install(desktopTrayOptions(input)),
      input.log,
    ) ?? undefined
  );
}
