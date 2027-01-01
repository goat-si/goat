import { randomBytes } from "node:crypto";
import { spawn as nodeSpawn } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { lstat, mkdir, open, readFile, rm, writeFile } from "node:fs/promises";
import { join, win32 } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { WINDOWS_DEFAULT_INSTALLER_TIMEOUT_SECONDS, WINDOWS_INSTALL_HELPER_SCRIPT } from "./windowsHelperScript.ts";

export { WINDOWS_DEFAULT_INSTALLER_TIMEOUT_SECONDS, WINDOWS_INSTALL_HELPER_SCRIPT };

/**
 * Windows desktop update: hand the verified NSIS setup.exe to a detached PowerShell helper that waits for GOAT (and
 * every process running from its install folder, such as the host it started) to exit, runs `setup.exe /S`, checks
 * the exit code and starts the installed app again. When anything fails the installer leaves the old install as it
 * was (scripts/release/package-platform-release.ts buildWindowsNsisScript swaps folders by rename) and the helper
 * starts the previous app. The caller quits only after the helper proved it runs by writing its ready marker.
 *
 * The setup.exe reaching this module was already Ed25519-verified and confined to the updater cache by
 * validateVerifiedArtifactForInstall.
 */

export interface WindowsInstallDeps {
  /** Starts the detached helper; resolves with its pid once the child process exists. */
  readonly spawnDetached: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<number | undefined>;
  /**
   * Starts the helper outside every job GOAT runs in. Used once, when Windows would end the first helper with GOAT.
   */
  readonly spawnOutsideJob?: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<number | undefined>;
  /** Ends a helper that never proved it started. */
  readonly killProcess?: (pid: number) => void;
  /** Whether a folder beside the install is missing, the installer's own, or one it refuses (default: the disk). */
  readonly inspectUpdateFolder?: (folder: string) => Promise<WindowsUpdateFolderState>;
  /** Whether another helper holds install-helper.lock (default: opening it answers EBUSY, a share-none holder). */
  readonly isHelperLockHeld?: (lockPath: string) => Promise<boolean>;
  /** Long-path resolution and existence checks for the install folder (default: the disk). */
  readonly paths?: WindowsInstallPathProbes;
}

type WindowsSetup = { readonly setupPath: string; readonly expectedSetupSha256: string };
type WindowsOperation = WindowsSetup | { readonly rollbackOnly: true };
export type WindowsInstallRequest = WindowsSetup & WindowsHelperRequest;
type WindowsHelperRequest = {
  readonly updatesDir: string;
  /** This app's process id. */
  readonly processId: number;
  /** The goat2-host this app started, when it owns one. */
  readonly hostProcessId?: number | null;
  readonly execPath: string;
  readonly bundleId?: string;
  /** Overrides the channel identity; the real-Windows e2e harness installs a probe app under its own name. */
  readonly identity?: WindowsInstallIdentity;
  /** Already scrubbed of host runtime variables (helperEnvironment). */
  readonly env: NodeJS.ProcessEnv;
  readonly relaunchDataDir?: string;
  /** Seconds the helper waits for GOAT to exit; clamped to [120, 3600], default 300. */
  readonly waitSeconds?: number;
  /** How long to wait for the helper's ready marker before giving up (default 30 s). */
  readonly readyTimeoutMs?: number;
  /** Automatic installs: start the new version with BACKGROUND_RELAUNCH_FLAG so it does not take focus. */
  readonly relaunchInBackground?: boolean;
  readonly stayClosed?: boolean;
}

export interface WindowsInstallStarted {
  readonly cancelPath: string;
  readonly logPath: string;
  readonly helperPid: number | undefined;
}

export interface WindowsInstallIdentity {
  /** NSIS Name and default folder under %LOCALAPPDATA%\Programs. */
  readonly appName: string;
  /** Executable NSIS installs: `<appName>.exe`. */
  readonly exeName: string;
  /** HKCU ...\Uninstall\<regKey>, whose InstallLocation names the install folder. */
  readonly regKey: string;
}

/** The helper script of GOAT versions before #4764; each start now writes its own install-helper-<id>.ps1. */
export const WINDOWS_HELPER_SCRIPT_FILENAME = "install-helper.ps1";
export const WINDOWS_HELPER_LOCK_FILENAME = "install-helper.lock";
export const WINDOWS_HELPER_LOG_FILENAME = "install-helper.log";
/** Written by the helper when the installer fails; read when the previous version starts again. */
export const WINDOWS_HELPER_RESULT_FILENAME = "install-helper-result.json";
/**
 * The marker the NSIS installer writes into the folders it makes beside the install, and its text
 * (scripts/release/package-platform-release.ts WINDOWS_UPDATE_FOLDER_MARKER[_TEXT]; windows-nsis-update.test.ts
 * checks both copies match). The installer removes such a folder itself and stops (exit 6) at any other.
 */
export const WINDOWS_UPDATE_FOLDER_MARKER = ".goat2-update-folder";
export const WINDOWS_UPDATE_FOLDER_MARKER_TEXT = "goat2-update-folder/1";
export const WINDOWS_DEFAULT_WAIT_SECONDS = 300;
export const WINDOWS_MIN_WAIT_SECONDS = 120;
export const WINDOWS_MAX_WAIT_SECONDS = 3600;
const DEFAULT_READY_TIMEOUT_MS = 30_000;
const READY_POLL_MS = 100;

// Helper script lives in ./windowsHelperScript.ts to keep this module concise (<1000 lines).


const IDENTITY_BY_BUNDLE_ID: Readonly<Record<string, WindowsInstallIdentity>> = {
  "si.goat.goat2.nightly": { appName: "GOAT 2 (Nightly)", exeName: "GOAT 2 (Nightly).exe", regKey: "GOAT2Nightly" },
  "si.goat.goat2": { appName: "GOAT 2", exeName: "GOAT 2.exe", regKey: "GOAT2" },
};

function fail(reason: string): never {
  throw new UpdateDiagnostic("updateWindowsNotStarted", { reason });
}

export type WindowsUpdateFolderState = "missing" | "owned" | "foreign";

/**
 * How the installer will treat a folder beside the install: it removes one whose marker holds its text (or is empty,
 * the marker of the first swap installer) and stops with exit 6 at any other folder.
 */
export async function inspectWindowsUpdateFolder(folder: string): Promise<WindowsUpdateFolderState> {
  // A file or link also occupies the rename destination. Only absence makes it free.
  try {
    if (!(await lstat(folder)).isDirectory()) return "foreign";
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : "foreign";
  }
  const marker = await readFile(join(folder, WINDOWS_UPDATE_FOLDER_MARKER), "utf8").catch(() => null);
  return marker === "" || marker === WINDOWS_UPDATE_FOLDER_MARKER_TEXT ? "owned" : "foreign";
}

/** Why the helper did not install (Write-Result -Reason in the helper script). */
export const WINDOWS_HELPER_FAILURE_REASONS = [
  "installer",
  "blocked",
  "setup-missing",
  "installer-timeout",
  "installed-missing",
  "helper-error",
] as const;
export type WindowsHelperFailureReason = (typeof WINDOWS_HELPER_FAILURE_REASONS)[number];

/**
 * What the helper recorded about the last failed install (Write-Result in the helper script). Helpers before
 * 20261209 wrote only installerExitCode and folder, and only when the installer failed.
 */
export interface WindowsInstallResult {
  /** The NSIS installer's exit code; null when the helper stopped before or after the installer ran. */
  readonly installerExitCode: number | null;
  /** The folder the installer's message names (exit 6, 7, 8), else null. */
  readonly folder: string | null;
  /** The helper's own exit code (2 blocked, 3 setup missing, 4 installer timeout, 5 installer failed, 6, 9). */
  readonly helperExitCode?: number;
  readonly reason?: WindowsHelperFailureReason;
  /** The process that kept the install folder busy, as "<name> (pid <n>)". */
  readonly blocker?: string;
  /** The error that stopped the helper, one line. */
  readonly detail?: string;
}

const RESULT_LINE_MAX = 300;

/** One line, no control characters, at most RESULT_LINE_MAX characters; undefined when nothing is left. */
function resultLine(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const line = (value.split(/[\r\n]/u, 1)[0] ?? "")
    .replace(/[\u0000-\u001F\u007F]/gu, "")
    .trim()
    .slice(0, RESULT_LINE_MAX)
    .replace(/\p{Surrogate}$/u, "");
  return line.length > 0 ? line : undefined;
}

function nonZeroInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value !== 0;
}

export async function readWindowsInstallResult(updatesDir: string): Promise<WindowsInstallResult | null> {
  let parsed: unknown;
  try {
    parsed = JSON.parse((await readFile(join(updatesDir, WINDOWS_HELPER_RESULT_FILENAME), "utf8")).replace(/^\uFEFF/u, ""));
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const { installerExitCode, folder, helperExitCode, reason, blocker, detail } = parsed as Record<string, unknown>;
  const installer = nonZeroInteger(installerExitCode) ? installerExitCode : null;
  const helper = nonZeroInteger(helperExitCode) ? helperExitCode : undefined;
  // A record says why at least through one of the two exit codes.
  if (installer === null && helper === undefined) return null;
  const named = typeof folder === "string" && folder.length > 0 && folder.length <= 1024 ? folder : null;
  const knownReason = WINDOWS_HELPER_FAILURE_REASONS.find((known) => known === reason);
  const blockerLine = resultLine(blocker);
  const detailLine = resultLine(detail);
  return {
    installerExitCode: installer,
    folder: installer === null ? null : named,
    ...(helper !== undefined ? { helperExitCode: helper } : {}),
    ...(helper !== undefined && knownReason !== undefined ? { reason: knownReason } : {}),
    ...(blockerLine !== undefined ? { blocker: blockerLine } : {}),
    ...(detailLine !== undefined ? { detail: detailLine } : {}),
  };
}

/**
 * Which NSIS install this app is (package-platform-release.ts: appName per channel, `<appName>.exe`, reg key
 * GOAT2Nightly or GOAT2). The channel bundle id decides; without one, the running executable's name does.
 */
export function resolveWindowsInstallIdentity(bundleId: string | undefined, execPath: string): WindowsInstallIdentity {
  if (bundleId !== undefined) {
    const byBundle = IDENTITY_BY_BUNDLE_ID[bundleId];
    if (byBundle !== undefined) return byBundle;
    return fail("GOAT is not running from an installed Windows release, so it cannot update itself");
  }
  const exeName = win32.basename(execPath).toLowerCase();
  const byExe = Object.values(IDENTITY_BY_BUNDLE_ID).find((identity) => identity.exeName.toLowerCase() === exeName);
  if (byExe !== undefined) return byExe;
  return fail("GOAT is not running from an installed Windows release, so it cannot update itself");
}

/** %SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe by absolute path, never a PATH lookup. */
export function resolveWindowsPowerShell(env: Readonly<Record<string, string | undefined>>): string {
  const candidate = env["SystemRoot"] ?? env["SYSTEMROOT"] ?? env["windir"] ?? env["WINDIR"];
  const systemRoot =
    typeof candidate === "string" && /^[A-Za-z]:\\[^"<>|?*]*$/u.test(candidate) ? candidate : "C:\\Windows";
  return win32.join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
}

export function clampWindowsWaitSeconds(seconds: number | undefined): number {
  if (seconds === undefined || !Number.isFinite(seconds) || seconds <= 0) return WINDOWS_DEFAULT_WAIT_SECONDS;
  return Math.min(WINDOWS_MAX_WAIT_SECONDS, Math.max(WINDOWS_MIN_WAIT_SECONDS, Math.floor(seconds)));
}

export interface WindowsInstallPathProbes {
  /** The long form of an existing path (expands 8.3 names such as MICHAE~1); throws when it does not exist. */
  readonly realpath: (path: string) => string;
  readonly exists: (path: string) => boolean;
}

const DISK_PATH_PROBES: WindowsInstallPathProbes = { realpath: (path) => realpathSync.native(path), exists: existsSync };

/** The long form of path (8.3 names expanded), or path itself when it cannot be resolved. */
function longWindowsPath(path: string, probes: WindowsInstallPathProbes): string {
  try {
    return probes.realpath(path);
  } catch {
    return path;
  }
}

/** Windows compares paths without regard to case, "/" or a trailing separator. */
export function windowsPathKey(path: string): string {
  return win32.normalize(path).replace(/[\\/]+$/u, "").toLowerCase();
}

export interface WindowsInstallFolder {
  /** %LOCALAPPDATA%\Programs\<appName>, in long form when it exists. */
  readonly defaultDir: string;
  /** GOAT runs from "<defaultDir>.update-old" after an installer exit 7, and the default folder is gone. */
  readonly recovering: boolean;
}

/**
 * The installer can only swap the default per-user folder (%LOCALAPPDATA%\Programs\<appName>); a folder chosen
 * with /D= may hold other files, and the installer refuses to update it (exit 8). Refuse here too, before GOAT quits.
 * Both sides are compared in long form, so an 8.3 %LOCALAPPDATA% (C:\Users\MICHAE~1\...) matches. The one folder
 * beside the default the installer recovers from (#4764) is "<default>.update-old" while the default folder is missing:
 * exit 7 left the old app registered there.
 */
export function assertDefaultInstallFolder(
  execPath: string,
  identity: WindowsInstallIdentity,
  env: Readonly<Record<string, string | undefined>>,
  probes: WindowsInstallPathProbes = DISK_PATH_PROBES,
): WindowsInstallFolder {
  const longForm = (path: string): string => longWindowsPath(path, probes);
  const localAppData = env["LOCALAPPDATA"];
  const runningDir = win32.dirname(execPath);
  if (typeof localAppData === "string" && localAppData.length > 0) {
    // The parent always exists; the default folder itself is gone in the recovery case.
    const defaultDir = win32.join(longForm(win32.join(localAppData, "Programs")), identity.appName);
    const installed = windowsPathKey(longForm(runningDir));
    if (installed === windowsPathKey(longForm(defaultDir))) return { defaultDir: longForm(defaultDir), recovering: false };
    if (installed === windowsPathKey(defaultDir + ".update-old") && !probes.exists(defaultDir)) return { defaultDir, recovering: true };
  }
  return fail(
    "GOAT is installed in " + runningDir + ", not in its default folder, so it cannot update itself. Uninstall it and run the new installer.",
  );
}

/** The custom-folder refusal as a check that never throws: the update notice shown before anything downloads. */
export function isWindowsDefaultInstallFolder(
  execPath: string,
  identity: WindowsInstallIdentity,
  env: Readonly<Record<string, string | undefined>>,
  probes?: WindowsInstallPathProbes,
): boolean {
  try {
    assertDefaultInstallFolder(execPath, identity, env, probes);
    return true;
  } catch {
    return false;
  }
}

export type WindowsHelperArgsInput = WindowsOperation & {
  readonly scriptPath: string;
  readonly waitPids: readonly number[];
  readonly identity: WindowsInstallIdentity;
  readonly currentExe: string;
  readonly logPath: string;
  readonly readyPath: string;
  /** Where GOAT writes "go <helper pid>" once the job the helper runs in passed windowsHelperJobVerdict (#5892). */
  readonly goPath: string;
  readonly lockPath: string;
  readonly resultPath: string;
  readonly waitSeconds: number;
  readonly relaunchDataDir?: string;
  /** "background": the relaunched app does not take focus. */
  readonly activation?: "foreground" | "background" | "none";
}

/** powershell.exe argv: one array element per value, so Node quotes each path on its own. */
export function buildWindowsHelperArgs(input: WindowsHelperArgsInput): string[] {
  const pids = [...new Set(input.waitPids.filter((pid) => Number.isInteger(pid) && pid > 0))];
  if (pids.length === 0) fail("no process to wait for");
  return [
    "-NoProfile",
    "-NonInteractive",
    "-ExecutionPolicy",
    "Bypass",
    "-WindowStyle",
    "Hidden",
    "-File",
    input.scriptPath,
    ...("rollbackOnly" in input ? ["-RollbackOnly"] : ["-SetupPath", input.setupPath, "-ExpectedSetupSha256", input.expectedSetupSha256]),
    "-WaitPids",
    pids.join(","),
    "-RegKey",
    input.identity.regKey,
    "-AppName",
    input.identity.appName,
    "-ExeName",
    input.identity.exeName,
    "-CurrentExe",
    input.currentExe,
    "-LogPath",
    input.logPath,
    "-ReadyPath",
    input.readyPath,
    "-GoPath",
    input.goPath,
    "-LockPath",
    input.lockPath,
    "-ResultPath",
    input.resultPath,
    "-TimeoutSeconds",
    String(input.waitSeconds),
    "-Activation",
    input.activation ?? "foreground",
    ...(input.relaunchDataDir !== undefined ? ["-RelaunchDataDir", input.relaunchDataDir] : []),
  ];
}

/** JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: every process in the job ends when the job's last handle closes. */
export const WINDOWS_JOB_LIMIT_KILL_ON_JOB_CLOSE = 0x2000;

/**
 * What the helper reports about the job Windows left it in (#5892), before it locks, waits for or installs anything:
 * none at all, its immediate job (limit flags, and whether that job holds GOAT's own process, the first wait pid), or
 * a job it could not read.
 */
export type WindowsHelperJobFacts =
  | { readonly kind: "none" }
  | { readonly kind: "job"; readonly limitFlags: number; readonly holdsApp: boolean }
  | { readonly kind: "unreadable" };

/** The helper's job report, "job <pid> none|unreadable|0x<flags> <1|0>", or null for any other marker. */
export function parseWindowsHelperJobReport(content: string): { readonly pid: number; readonly facts: WindowsHelperJobFacts } | null {
  const match = /^job (\d+) (?:(none)|(unreadable)|0x([0-9a-f]{8}) ([01]))$/u.exec(content);
  if (match === null) return null;
  const pid = Number(match[1]);
  if (!Number.isSafeInteger(pid) || pid <= 0) return null;
  if (match[2] !== undefined) return { pid, facts: { kind: "none" } };
  if (match[3] !== undefined) return { pid, facts: { kind: "unreadable" } };
  return { pid, facts: { kind: "job", limitFlags: Number.parseInt(match[4] as string, 16), holdsApp: match[5] === "1" } };
}

const RUN_THE_INSTALLER = "; quit GOAT and run the new installer from the release page instead";
/** What the helper's own log explains, with the way that needs no helper. */
const HELPER_DID_NOT_START = "the update helper did not start (see " + WINDOWS_HELPER_LOG_FILENAME + ")";

/**
 * Whether the helper outlives GOAT where Windows left it (#5892): null when it may go on, else why not.
 *
 * Breakaway leaves a job only up to the first enclosing job that refuses it (Nested Jobs), so a helper still in a job
 * is in a suffix of the launcher's job chain. Its immediate job either holds GOAT's own process (the process list of a
 * job holds its child jobs' processes too), and then it and every job enclosing it are jobs GOAT itself was started
 * in, made outside GOAT (explorer.exe's own job, say): GOAT's own processes hold none of their handles. Or it does not,
 * and then GOAT's own process tree made it. That one, a job that cannot be read, and a job GOAT runs in that ends its
 * processes when it closes are refused, so GOAT stays open.
 *
 * Limit: only the immediate job's flags can be read. A kill-on-close job further out whose handle a wrapper that
 * exits together with GOAT holds would still end the helper; Windows gives no public way to see enclosing jobs.
 */
export function windowsHelperJobVerdict(facts: WindowsHelperJobFacts): string | null {
  if (facts.kind === "none") return null;
  if (facts.kind === "unreadable") {
    return "Windows did not let the update helper read the job it runs in, so GOAT cannot tell whether it would end with GOAT";
  }
  if (!facts.holdsApp) {
    return "Windows keeps the update helper in a job GOAT's own processes made, so it would end with GOAT";
  }
  if ((facts.limitFlags & WINDOWS_JOB_LIMIT_KILL_ON_JOB_CLOSE) !== 0) {
    return "GOAT runs in a Windows job that ends every process in it when the job closes, so the update helper could end with GOAT";
  }
  return null;
}

type HelperAnswer =
  | { readonly kind: "job"; readonly pid: number; readonly facts: WindowsHelperJobFacts; readonly raw: string }
  | { readonly kind: "ready" }
  | { readonly kind: "busy" }
  | { readonly kind: "timeout" };

/**
 * Reads this helper's marker until it answers or the deadline passes. Before GOAT's go it answers with its job
 * report; after it, with its pid ("ready") or "busy <pid>" (another helper holds the lock; this one exits).
 */
async function waitForHelper(readyPath: string, helperPid: number | undefined, deadline: number, phase: "job" | "ready"): Promise<HelperAnswer> {
  const ours = (pid: string): boolean => helperPid === undefined || pid === String(helperPid);
  for (;;) {
    const content = await readFile(readyPath, "utf8").then((text) => text.trim(), () => "");
    const report = parseWindowsHelperJobReport(content);
    const busy = /^busy (\d+)$/u.exec(content);
    if (phase === "job" && report !== null && ours(String(report.pid))) return { kind: "job", ...report, raw: content };
    if (phase === "ready" && busy !== null && ours(busy[1] as string)) return { kind: "busy" };
    if (phase === "ready" && /^\d+$/u.test(content) && ours(content)) return { kind: "ready" };
    if (Date.now() >= deadline) return { kind: "timeout" };
    await new Promise((resolveDelay) => setTimeout(resolveDelay, READY_POLL_MS));
  }
}

/**
 * Whether a running helper holds install-helper.lock: it keeps the file open with FileShare.None, so opening it here
 * fails with a sharing violation (EBUSY). A missing file or any other answer is not a held lock; the helper's own
 * lock still decides (it answers "busy" instead of its ready marker).
 */
export async function isWindowsHelperLockHeld(lockPath: string): Promise<boolean> {
  try {
    const handle = await open(lockPath, "r");
    await handle.close();
    return false;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EBUSY";
  }
}

const ANOTHER_UPDATE_RUNS =
  "another update is already being installed. Quit GOAT to let it finish, then check for updates again";

/**
 * Writes this start's own helper script, starts it detached and resolves once it wrote its ready marker. Throws (and
 * ends the helper) when it cannot start, never proves it runs or finds another helper running, so the caller does not
 * quit. The script is removed once the helper answered: PowerShell has parsed it by then.
 */
export async function startWindowsUpdateInstall(
  request: WindowsHelperRequest & WindowsOperation,
  deps: WindowsInstallDeps,
): Promise<WindowsInstallStarted> {
  if (!("rollbackOnly" in request) && !/^[a-f0-9]{64}$/iu.test(request.expectedSetupSha256)) fail("invalid installer digest");
  if (!("rollbackOnly" in request) && !request.setupPath.toLowerCase().endsWith(".exe")) fail("the Windows update is not an .exe installer");
  const identity = request.identity ?? resolveWindowsInstallIdentity(request.bundleId, request.execPath);
  const folder = assertDefaultInstallFolder(request.execPath, identity, request.env, deps.paths);
  // The helper compares the folder GOAT runs from with the registered InstallLocation (long form, written by NSIS).
  const currentExe = longWindowsPath(request.execPath, deps.paths ?? DISK_PATH_PROBES);
  // The installer stops (exit 6) at a folder beside the install it did not make, after GOAT quit: say so now, with
  // the folder, and stay open (#4262). In the exit-7 recovery GOAT runs from "<default>.update-old" itself.
  const inspect = deps.inspectUpdateFolder ?? inspectWindowsUpdateFolder;
  const besides = [folder.defaultDir + ".update-new", ...(folder.recovering ? [] : [folder.defaultDir + ".update-old"])];
  for (const beside of "rollbackOnly" in request ? [] : besides) {
    if ((await inspect(beside)) === "foreign") throw new UpdateDiagnostic("updateWindowsLeftover", { path: beside });
  }
  const logPath = join(request.updatesDir, WINDOWS_HELPER_LOG_FILENAME);
  const lockPath = join(request.updatesDir, WINDOWS_HELPER_LOCK_FILENAME);
  const resultPath = join(request.updatesDir, WINDOWS_HELPER_RESULT_FILENAME);
  if (await (deps.isHelperLockHeld ?? isWindowsHelperLockHeld)(lockPath)) fail(ANOTHER_UPDATE_RUNS);
  const files = { currentExe, identity, logPath, lockPath, resultPath };
  const first = await armWindowsHelper(request, files, deps.spawnDetached, deps.killProcess);
  if (first.kind === "started") return first.started;
  // GOAT was started in a job that ends its processes when it closes (by a launcher, a terminal or another program's
  // agent): the update could never install, however often it was tried. Windows starts a second helper outside that job.
  let outside = "";
  if (deps.spawnOutsideJob !== undefined) {
    const second = await armWindowsHelper(request, files, deps.spawnOutsideJob, deps.killProcess).catch((error: unknown) => {
      if (error instanceof HelperNotStarted) return { kind: "refused", reason: error.reason } as const;
      throw error;
    });
    if (second.kind === "started") return second.started;
    outside = "; starting it outside that job failed too: " + second.reason;
  }
  return fail(first.reason + outside + RUN_THE_INSTALLER);
}

/** A helper that never got to work, with the bare reason: a message about both starts says the advice once. */
class HelperNotStarted extends UpdateDiagnostic {
  readonly reason: string;
  constructor(reason: string) {
    super("updateWindowsNotStarted", { reason: reason + RUN_THE_INSTALLER });
    this.reason = reason;
  }
}

interface WindowsHelperFiles {
  readonly currentExe: string;
  readonly identity: WindowsInstallIdentity;
  readonly logPath: string;
  readonly lockPath: string;
  readonly resultPath: string;
}

/**
 * One helper: starts it with spawn, reads its job report and lets it go on. "refused" when Windows would end it with
 * GOAT; that helper is ended and took no lock. Throws when it cannot start or finds another update running.
 */
async function armWindowsHelper(
  request: WindowsHelperRequest & WindowsOperation,
  { currentExe, identity, logPath, lockPath, resultPath }: WindowsHelperFiles,
  spawn: WindowsInstallDeps["spawnDetached"],
  killProcess: WindowsInstallDeps["killProcess"],
): Promise<{ readonly kind: "started"; readonly started: WindowsInstallStarted } | { readonly kind: "refused"; readonly reason: string }> {
  // One script per start (#4764): a second start never rewrites the file an earlier helper is about to read.
  const id = randomBytes(6).toString("hex");
  const scriptPath = join(request.updatesDir, "install-helper-" + id + ".ps1");
  const readyPath = join(request.updatesDir, "install-helper-" + id + ".ready");
  const goPath = join(request.updatesDir, "install-helper-" + id + ".go");
  await mkdir(request.updatesDir, { recursive: true });
  // UTF-8 with BOM and CRLF: what Windows PowerShell 5.1 reads without guessing the code page.
  await writeFile(scriptPath, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"), "utf8");
  const waitPids = [request.processId];
  if (typeof request.hostProcessId === "number") waitPids.push(request.hostProcessId);
  const args = buildWindowsHelperArgs({
    scriptPath,
    ...request,
    waitPids,
    identity,
    currentExe,
    logPath,
    readyPath,
    goPath,
    lockPath,
    resultPath,
    waitSeconds: clampWindowsWaitSeconds(request.waitSeconds),
    activation: request.stayClosed ? "none" : request.relaunchInBackground === true ? "background" : "foreground",
    ...(request.relaunchDataDir !== undefined ? { relaunchDataDir: request.relaunchDataDir } : {}),
  });
  let helperPid: number | undefined;
  try {
    helperPid = await spawn(resolveWindowsPowerShell(request.env), args, request.env);
  } catch (error) {
    await rm(scriptPath, { force: true }).catch(() => undefined);
    throw error instanceof HelperNotStarted ? error : new HelperNotStarted(error instanceof Error ? error.message : String(error));
  }
  const endHelper = (pid: number | undefined): void => {
    if (pid === undefined) return;
    try {
      killProcess?.(pid);
    } catch {
      // Already gone.
    }
  };
  try {
    // Each step gets the whole ready timeout: the job report includes PowerShell's start and the probe's compile.
    const timeoutMs = request.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS;
    const report = await waitForHelper(readyPath, helperPid, Date.now() + timeoutMs, "job");
    if (report.kind !== "job") {
      endHelper(helperPid);
      throw new HelperNotStarted(HELPER_DID_NOT_START);
    }
    // #5892: the helper waits, holding nothing, until GOAT lets it go on; refused, it is ended (it also gives up by
    // itself), the install lock was never taken and GOAT stays open.
    const refused = windowsHelperJobVerdict(report.facts);
    if (refused !== null) {
      endHelper(helperPid ?? report.pid);
      // The helper's own report goes with the reason, so a refusal on a real machine says which job refused it.
      return { kind: "refused", reason: refused + " (" + report.raw + ")" };
    }
    await writeFile(goPath, "go " + String(report.pid), "utf8");
    const answer = await waitForHelper(readyPath, report.pid, Date.now() + timeoutMs, "ready");
    if (answer.kind === "busy") fail(ANOTHER_UPDATE_RUNS);
    if (answer.kind !== "ready") {
      endHelper(helperPid ?? report.pid);
      throw new HelperNotStarted(HELPER_DID_NOT_START);
    }
  } finally {
    await rm(readyPath, { force: true }).catch(() => undefined);
    await rm(goPath, { force: true }).catch(() => undefined);
    await rm(scriptPath, { force: true }).catch(() => undefined);
  }
  return { kind: "started", started: { logPath, helperPid, cancelPath: readyPath + ".cancel" } };
}

/**
 * #4764: what the hidden launcher compiles (Add-Type) to start the helper. CreateProcessW with the helper's standard
 * handles on NUL (PROC_THREAD_ATTRIBUTE_HANDLE_LIST: no other handle, Node's pipe included, is inherited),
 * CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP and CREATE_BREAKAWAY_FROM_JOB. A job that refuses breakaway
 * (ERROR_ACCESS_DENIED) gets one start without it. A helper still in a job after that (an enclosing job that refuses
 * breakaway keeps it, #5892: explorer.exe may run in one) is not ended here: it reports that job and does nothing
 * until GOAT judged it (windowsHelperJobVerdict, in startWindowsUpdateInstall).
 */
export const WINDOWS_HELPER_SPAWNER_SOURCE = String.raw`using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Goat2UpdateSpawn {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct STARTUPINFO {
    public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
    public int dwX; public int dwY; public int dwXSize; public int dwYSize;
    public int dwXCountChars; public int dwYCountChars; public int dwFillAttribute; public int dwFlags;
    public short wShowWindow; public short cbReserved2; public IntPtr lpReserved2;
    public IntPtr hStdInput; public IntPtr hStdOutput; public IntPtr hStdError;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct STARTUPINFOEX { public STARTUPINFO StartupInfo; public IntPtr lpAttributeList; }
  [StructLayout(LayoutKind.Sequential)]
  struct PROCESS_INFORMATION { public IntPtr hProcess; public IntPtr hThread; public int dwProcessId; public int dwThreadId; }
  [StructLayout(LayoutKind.Sequential)]
  struct SECURITY_ATTRIBUTES { public int nLength; public IntPtr lpSecurityDescriptor; public int bInheritHandle; }

  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags,
    IntPtr env, string cwd, ref STARTUPINFOEX si, out PROCESS_INFORMATION pi);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern IntPtr CreateFileW(string name, uint access, uint share, ref SECURITY_ATTRIBUTES sa, uint disposition,
    uint flags, IntPtr template);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size,
    IntPtr previous, IntPtr returnSize);
  [DllImport("kernel32.dll")]
  static extern void DeleteProcThreadAttributeList(IntPtr list);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern uint ResumeThread(IntPtr thread);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool TerminateProcess(IntPtr process, uint code);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool CloseHandle(IntPtr handle);

  const uint CREATE_SUSPENDED = 0x4, CREATE_NEW_PROCESS_GROUP = 0x200, EXTENDED_STARTUPINFO_PRESENT = 0x80000;
  const uint CREATE_BREAKAWAY_FROM_JOB = 0x1000000, CREATE_NO_WINDOW = 0x8000000;
  const int STARTF_USESHOWWINDOW = 0x1, STARTF_USESTDHANDLES = 0x100, ERROR_ACCESS_DENIED = 5;
  static readonly IntPtr PROC_THREAD_ATTRIBUTE_HANDLE_LIST = (IntPtr)0x20002;

  // Starts file with its standard handles on NUL (the only handle it inherits), hidden, in its own process group and
  // out of every job that lets it leave, so quitting GOAT (or a job GOAT made closing) does not end it. Returns its pid.
  public static int Start(string file, string arguments, string workingDirectory) {
    SECURITY_ATTRIBUTES sa = new SECURITY_ATTRIBUTES();
    sa.nLength = Marshal.SizeOf(typeof(SECURITY_ATTRIBUTES));
    sa.bInheritHandle = 1;
    IntPtr nul = CreateFileW("NUL", 0xC0000000, 3, ref sa, 3, 0, IntPtr.Zero);
    if (nul == new IntPtr(-1)) throw new Win32Exception(Marshal.GetLastWin32Error(), "could not open NUL");
    IntPtr size = IntPtr.Zero;
    InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
    IntPtr list = Marshal.AllocHGlobal(size);
    IntPtr handles = Marshal.AllocHGlobal(IntPtr.Size);
    bool listReady = false;
    try {
      if (!InitializeProcThreadAttributeList(list, 1, 0, ref size)) throw new Win32Exception(Marshal.GetLastWin32Error());
      listReady = true;
      Marshal.WriteIntPtr(handles, nul);
      if (!UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles, (IntPtr)IntPtr.Size, IntPtr.Zero, IntPtr.Zero)) {
        throw new Win32Exception(Marshal.GetLastWin32Error());
      }
      STARTUPINFOEX si = new STARTUPINFOEX();
      si.StartupInfo.cb = Marshal.SizeOf(typeof(STARTUPINFOEX));
      si.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
      si.StartupInfo.wShowWindow = 0;
      si.StartupInfo.hStdInput = nul;
      si.StartupInfo.hStdOutput = nul;
      si.StartupInfo.hStdError = nul;
      si.lpAttributeList = list;
      uint flags = CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW;
      PROCESS_INFORMATION pi;
      if (!CreateProcessW(file, new StringBuilder("\"" + file + "\" " + arguments), IntPtr.Zero, IntPtr.Zero, true,
          flags | CREATE_BREAKAWAY_FROM_JOB, IntPtr.Zero, workingDirectory, ref si, out pi)) {
        int error = Marshal.GetLastWin32Error();
        // A job without JOB_OBJECT_LIMIT_BREAKAWAY_OK refuses breakaway; one that allows silent breakaway still frees it.
        if (error != ERROR_ACCESS_DENIED) throw new Win32Exception(error);
        if (!CreateProcessW(file, new StringBuilder("\"" + file + "\" " + arguments), IntPtr.Zero, IntPtr.Zero, true,
            flags, IntPtr.Zero, workingDirectory, ref si, out pi)) {
          throw new Win32Exception(Marshal.GetLastWin32Error());
        }
      }
      try {
        // Started suspended so that a failed resume never leaves a half-started helper. Whether the job Windows left
        // it in (if any) lets it outlive GOAT is the helper's own report to GOAT, before it does anything.
        if (ResumeThread(pi.hThread) == 0xFFFFFFFF) {
          int error = Marshal.GetLastWin32Error();
          TerminateProcess(pi.hProcess, 1);
          throw new Win32Exception(error);
        }
        return pi.dwProcessId;
      } finally {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
      }
    } finally {
      if (listReady) DeleteProcThreadAttributeList(list);
      Marshal.FreeHGlobal(list);
      Marshal.FreeHGlobal(handles);
      CloseHandle(nul);
    }
  }
}
`;

/** The launcher: no data in its source (program, arguments and the spawner reach it through the environment). */
export const WINDOWS_HELPER_LAUNCHER_SCRIPT = [
  "$ErrorActionPreference='Stop'",
  "$program=$env:GOAT_UPDATE_PROGRAM",
  "$arguments=$env:GOAT_UPDATE_ARGUMENTS",
  "$spawner=$env:GOAT_UPDATE_SPAWNER",
  "Remove-Item Env:GOAT_UPDATE_PROGRAM,Env:GOAT_UPDATE_ARGUMENTS,Env:GOAT_UPDATE_SPAWNER",
  "try {",
  "  Add-Type -TypeDefinition $spawner",
  "  $id=[Goat2UpdateSpawn]::Start($program,$arguments,[IO.Path]::GetTempPath())",
  "  [Console]::WriteLine('pid '+$id)",
  "} catch {",
  "  $e=$_.Exception",
  "  if ($null -ne $e.InnerException) { $e=$e.InnerException }",
  "  [Console]::WriteLine('error '+(($e.Message -split '[\\r\\n]')[0]))",
  "  exit 1",
  "}",
].join("\n");

/** Windows argv quoting (CommandLineToArgvW), one quoted element per argument. */
export function quoteWindowsArguments(args: readonly string[]): string {
  return args.map((arg) => '"' + arg.replace(/(\\*)"/gu, '$1$1\\"').replace(/(\\+)$/u, "$1$1") + '"').join(" ");
}

/** What the launcher printed: the helper's pid, or why it could not start it. */
export function parseWindowsLauncherLine(line: string): { readonly pid: number } | { readonly error: string } {
  const text = line.trim();
  const pid = /^pid (\d+)$/u.exec(text);
  if (pid !== null) {
    const value = Number(pid[1]);
    if (Number.isSafeInteger(value) && value > 0) return { pid: value };
  }
  if (text.startsWith("error ")) return { error: text.slice("error ".length).trim() || "unknown error" };
  return { error: "invalid update helper PID" };
}

/**
 * Starts the helper outside GOAT: a short-lived hidden powershell.exe (a normal libuv child, so it gets a hidden
 * console and no window) starts it through WINDOWS_HELPER_SPAWNER_SOURCE and prints its pid.
 */
export function startIndependentWindowsHelper(
  file: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
  spawnProcess: typeof nodeSpawn = nodeSpawn,
): Promise<number> {
  return runWindowsLauncher(WINDOWS_HELPER_LAUNCHER_SCRIPT, { GOAT_UPDATE_SPAWNER: WINDOWS_HELPER_SPAWNER_SOURCE }, file, args, env, spawnProcess);
}

/**
 * The launcher for a helper Windows would end with GOAT: Win32_Process.Create, so the process service starts it and no
 * job of GOAT's holds it. It gets this environment, less the launcher's own variables, and a hidden window. No data and
 * no double quote in the source, as in WINDOWS_HELPER_LAUNCHER_SCRIPT.
 */
export const WINDOWS_HELPER_OUTSIDE_JOB_SCRIPT = [
  "$ErrorActionPreference='Stop'",
  "$program=$env:GOAT_UPDATE_PROGRAM",
  "$arguments=$env:GOAT_UPDATE_ARGUMENTS",
  "Remove-Item Env:GOAT_UPDATE_PROGRAM,Env:GOAT_UPDATE_ARGUMENTS",
  "try {",
  "  $variables=[string[]]@(Get-ChildItem Env: | ForEach-Object { $_.Name+'='+$_.Value })",
  "  $startup=New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ShowWindow=[uint16]0;EnvironmentVariables=$variables}",
  "  $command=[char]34+$program+[char]34+' '+$arguments",
  "  $made=Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{CommandLine=$command;CurrentDirectory=[IO.Path]::GetTempPath();ProcessStartupInformation=$startup}",
  "  if ($made.ReturnValue -ne 0) { throw ('Windows did not start it (Win32_Process.Create returned '+$made.ReturnValue+')') }",
  "  [Console]::WriteLine('pid '+$made.ProcessId)",
  "} catch {",
  "  $e=$_.Exception",
  "  if ($null -ne $e.InnerException) { $e=$e.InnerException }",
  "  [Console]::WriteLine('error '+(($e.Message -split '[\\r\\n]')[0]))",
  "  exit 1",
  "}",
].join("\n");

/** [startIndependentWindowsHelper] outside every job GOAT runs in. */
export function startWindowsHelperOutsideJob(
  file: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
  spawnProcess: typeof nodeSpawn = nodeSpawn,
): Promise<number> {
  return runWindowsLauncher(WINDOWS_HELPER_OUTSIDE_JOB_SCRIPT, {}, file, args, env, spawnProcess);
}

function runWindowsLauncher(
  script: string,
  extraEnv: NodeJS.ProcessEnv,
  file: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
  spawnProcess: typeof nodeSpawn,
): Promise<number> {
  return new Promise((resolvePid, reject) => {
    const launcher = spawnProcess(resolveWindowsPowerShell(env), ["-NoProfile", "-NonInteractive", "-Command", script], {
      windowsHide: true,
      timeout: 60_000,
      stdio: ["ignore", "pipe", "ignore"],
      env: { ...env, GOAT_UPDATE_PROGRAM: file, GOAT_UPDATE_ARGUMENTS: quoteWindowsArguments(args), ...extraEnv },
    });
    const outputChunks: string[] = [];
    let settled = false;
    const settle = (line: string): void => {
      if (settled) return;
      settled = true;
      const parsed = parseWindowsLauncherLine(line);
      if ("pid" in parsed) resolvePid(parsed.pid);
      else reject(new HelperNotStarted("could not start the update helper: " + parsed.error));
    };
    launcher.stdout?.setEncoding("utf8").on("data", (chunk: string) => {
      outputChunks.push(chunk);
      if (!chunk.includes("\n")) return;
      const output = outputChunks.join("");
      const end = output.indexOf("\n");
      if (end < 0) return;
      settle(output.slice(0, end));
      launcher.stdout?.destroy();
    });
    launcher.once("error", (error) => {
      if (settled) return;
      settled = true;
      reject(error);
    });
    launcher.once("close", () => {
      if (!settled) {
        const output = outputChunks.join("");
        if (output.trim().length > 0 && !output.includes("\n")) settle(output);
      }
      if (settled) return;
      settled = true;
      reject(new HelperNotStarted("the Windows launcher exited without reporting an update helper PID"));
    });
  });
}


