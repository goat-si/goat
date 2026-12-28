// main.ts's startup failure and Help diagnostics wiring (#5639, #5631), given Electron's objects, so main.ts stays the
// boot chunk it is (scripts/bundle-main.ts) and the OS calls these make sit in one place that says why they run: the
// clipboard only after the person pressed Copy Details or Copy Diagnostics, folders opened only from their Help menu
// click (scripts/lib/os-side-effect-allowlist.ts).
import { mkdirSync } from "node:fs";
import { homedir, release } from "node:os";
import { join } from "node:path";
import type { App, BrowserWindow, Clipboard, CrashReporter, Dialog, Shell } from "electron";
import { desktopText, type DesktopTextId } from "../i18n/desktopText.ts";
import { checkDataDirWritable, DATA_DIR_EXIT_CODE, dataDirProblemLine, type DataDirProblem } from "./dataDirBootstrap.ts";
import { prepareDesktopDataDir } from "./desktopDataDir.ts";
import type { DesktopDiagnosticsInput } from "./desktopDiagnostics.ts";
import { showFatalStartupError, type FatalStartupDialogDeps } from "./fatalStartupDialog.ts";
import { crashDumpsDir, startLocalCrashDumps } from "./localCrashDumps.ts";
import { hostEndpointOf, type HostEndpointState } from "./hostEndpoint.ts";

export { dataDirProblemLine } from "./dataDirBootstrap.ts";

export interface StartupElectron {
  readonly app: Pick<App, "exit" | "whenReady">;
  readonly dialog: Pick<Dialog, "showMessageBoxSync">;
  readonly clipboard: Pick<Clipboard, "writeText">;
}

/** The fatal dialog's OS side: the dialog, Copy Details (the person's click), stderr and the exit. */
export function fatalDialogDeps(electron: StartupElectron): FatalStartupDialogDeps {
  return {
    showMessageBoxSync: (options) => electron.dialog.showMessageBoxSync({ ...options, buttons: [...options.buttons] }),
    writeClipboard: (text) => electron.clipboard.writeText(text),
    writeStderr: (line) => void process.stderr.write(line + "\n"),
    exit: (code) => electron.app.exit(code),
  };
}

const PROBLEM_TEXT: Readonly<Record<DataDirProblem["kind"], readonly [DesktopTextId, DesktopTextId]>> = {
  unwritable: ["dataDirUnwritable", "dataDirUnwritableHelp"],
  full: ["dataDirFull", "dataDirFullHelp"],
  failed: ["dataDirFailed", "dataDirFailedHelp"],
  refused: ["dataDirFailed", "dataDirRefusedHelp"],
};

/** A run whose data folder cannot be used (#5639): one stderr line now, the dialog once Electron is ready, then exit 78
 * (also when ready never comes, after 30 s). Registers callbacks only: nothing here throws during module evaluation. */
export function failStartupOnDataDir(problem: DataDirProblem, electron: StartupElectron, displayName: string): void {
  process.stderr.write(dataDirProblemLine(problem) + "\n");
  const fallback = setTimeout(() => electron.app.exit(DATA_DIR_EXIT_CODE), 30_000);
  const [title, help] = PROBLEM_TEXT[problem.kind];
  void electron.app.whenReady().then(
    () => {
      clearTimeout(fallback);
      showFatalStartupError(fatalDialogDeps(electron), {
        title: displayName,
        message: desktopText(title),
        // A refused path is not named, and its message is the help.
        detail: problem.path === null ? problem.message : [problem.path, desktopText(help), problem.message].join("\n\n"),
        quitLabel: desktopText("residencyQuit"),
        copyLabel: desktopText("copyDetails"),
        exitCode: DATA_DIR_EXIT_CODE,
      });
    },
    () => electron.app.exit(DATA_DIR_EXIT_CODE),
  );
}

/**
 * The data folder check main.ts runs before anything writes there (#5639); a problem starts failStartupOnDataDir.
 * main.ts is evaluated to its end after a problem too, and Chromium makes its profile folder before the dialog shows. So
 * dataDir, the one folder main.ts uses from here on, is never a refused path. That run gets a path below the app's own
 * executable file instead, where no folder can be made: it writes nothing, as with a data folder that cannot be created.
 */
export function checkDataDir(
  configured: string,
  electron: StartupElectron,
  displayName: string,
): { readonly dataDir: string; readonly problem: DataDirProblem | null } {
  const problem = prepareDesktopDataDir(configured)
    ?? checkDataDirWritable({ dataDir: configured, logsDir: join(configured, "logs"), pid: process.pid });
  if (problem !== null) failStartupOnDataDir(problem, electron, displayName);
  return { dataDir: problem?.kind === "refused" ? join(process.execPath, "refused-data-dir") : configured, problem };
}

/** Part of the app failed to load before any window (#5631): a short reason first, the stack second, Copy Details. */
export function showStartupFailure(electron: StartupElectron, displayName: string, detail: string): void {
  showFatalStartupError(fatalDialogDeps(electron), {
    title: displayName,
    message: desktopText("startupFailed"),
    detail: [desktopText("startupFailedHelp"), detail].join("\n\n"),
    quitLabel: desktopText("residencyQuit"),
    copyLabel: desktopText("copyDetails"),
    exitCode: 1,
  });
}

/** Local crash reports in <data dir>/crashes when the data folder can be used (#5631); crashDumps after userData.
 * Electron's objects come from main.ts (this module imports only Electron's types, so its tests run under node). */
export function startCrashReports(
  electron: { readonly app: Pick<App, "setPath">; readonly crashReporter: Pick<CrashReporter, "start"> },
  dataDir: string,
  usable: boolean,
): { readonly dir: string | null; readonly summary: string } {
  if (!usable) return { dir: null, summary: "crash reports: not started (the data folder cannot be used)" };
  return startLocalCrashDumps({
    mkdir: (path) => mkdirSync(path, { recursive: true }),
    setCrashDumpsPath: (path) => electron.app.setPath("crashDumps", path),
    startCrashReporter: (options) => electron.crashReporter.start(options),
  }, dataDir);
}

/** Help › Show Logs, Show Crash Reports and Copy Diagnostics (#5631), each run from the person's menu click. */
export function helpMenuActions(input: {
  readonly shell: Pick<Shell, "openPath">;
  readonly clipboard: Pick<Clipboard, "writeText">;
  readonly dialog: Pick<Dialog, "showMessageBox">;
  readonly log: (line: string) => void;
  readonly dataDir: string;
  readonly logsDir: string;
  readonly crashDir: string | null;
  readonly window: () => BrowserWindow | undefined;
  /** This run's part of the report; of the host only its phase, last error and endpoint status (never its token). */
  readonly run: () => Pick<DesktopDiagnosticsInput, "displayName" | "versionLabel" | "channel" | "commit"> & { readonly host: HostEndpointState };
}): { readonly showLogs: () => void; readonly showCrashReports: () => void; readonly copyDiagnostics: () => Promise<void> } {
  const crashDir = input.crashDir ?? crashDumpsDir(input.dataDir);
  const openFolder = (dir: string) => {
    try {
      mkdirSync(dir, { recursive: true });
    } catch {
      // openPath says why below
    }
    void input.shell.openPath(dir).then((failure) => {
      if (failure) input.log("help menu: could not open " + dir + ": " + failure);
    });
  };
  return {
    showLogs: () => openFolder(input.logsDir),
    showCrashReports: () => openFolder(crashDir),
    // The report and its redaction package load on the click: they stay out of the boot chunk, so a broken copy of the
    // package cannot stop main.ts from loading (#5639), and off every launch's startup cost.
    copyDiagnostics: async () => {
      const { host, ...run } = input.run();
      try {
        const { buildDesktopDiagnostics, countCrashReports, readLogFileTail } = await import("./desktopDiagnostics.ts");
        const report = buildDesktopDiagnostics({
          ...run,
          hostPhase: host.phase,
          hostLastError: host.lastError ?? host.lastExit ?? null,
          endpointStatus: hostEndpointOf(host).status,
          platform: process.platform,
          osRelease: release(),
          arch: process.arch,
          versions: { electron: process.versions.electron, chrome: process.versions.chrome, node: process.versions.node },
          dataDir: input.dataDir,
          homeDir: homedir(),
          crashReports: countCrashReports(crashDir),
          logTail: readLogFileTail(join(input.logsDir, "desktop.log")),
        });
        // "Copied" only once Electron's async clipboard write went through.
        await input.clipboard.writeText(report);
      } catch (failure) {
        input.log("help menu: could not copy diagnostics: " + String(failure));
        return;
      }
      const box = { type: "info" as const, message: desktopText("diagnosticsCopied"), detail: desktopText("diagnosticsCopiedDetail"), buttons: [desktopText("ok")] };
      const win = input.window();
      void (win ? input.dialog.showMessageBox(win, box) : input.dialog.showMessageBox(box));
    },
  };
}
