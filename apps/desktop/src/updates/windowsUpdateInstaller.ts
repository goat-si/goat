import { randomBytes } from "node:crypto";
import { mkdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { join, win32 } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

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
  /** Ends a helper that never proved it started. */
  readonly killProcess?: (pid: number) => void;
  /** Whether a folder beside the install is missing, the installer's own, or one it refuses (default: the disk). */
  readonly inspectUpdateFolder?: (folder: string) => Promise<WindowsUpdateFolderState>;
}

export interface WindowsInstallRequest {
  readonly setupPath: string;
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
  /** Seconds the helper waits for GOAT to exit; clamped to [120, 3600], default 300. */
  readonly waitSeconds?: number;
  /** How long to wait for the helper's ready marker before giving up (default 30 s). */
  readonly readyTimeoutMs?: number;
}

export interface WindowsInstallStarted {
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

/**
 * The helper. A constant: every value reaches it as a separate `-File` parameter, so names such as
 * "GOAT 2 (Nightly).exe" are bound as plain strings and never parsed as PowerShell code.
 */
export const WINDOWS_INSTALL_HELPER_SCRIPT = String.raw`param(
  [Parameter(Mandatory = $true)][string]$SetupPath,
  [Parameter(Mandatory = $true)][string]$WaitPids,
  [Parameter(Mandatory = $true)][string]$RegKey,
  [Parameter(Mandatory = $true)][string]$AppName,
  [Parameter(Mandatory = $true)][string]$ExeName,
  [Parameter(Mandatory = $true)][string]$CurrentExe,
  [Parameter(Mandatory = $true)][string]$LogPath,
  [Parameter(Mandatory = $true)][string]$ReadyPath,
  [Parameter(Mandatory = $true)][string]$LockPath,
  [Parameter(Mandatory = $true)][string]$ResultPath,
  [Parameter(Mandatory = $true)][int]$TimeoutSeconds,
  [int]$InstallerTimeoutSeconds = 3600
)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

function Write-Log([string]$Message) {
  try {
    $stamp = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    [IO.File]::AppendAllText($LogPath, "$stamp goat2-update-helper: $Message" + [Environment]::NewLine)
  } catch { }
}

# Never hold the install folder open: the app may have started us with its own folder as the working directory,
# and the installer renames that folder.
$neutralDir = [IO.Path]::GetTempPath()
[IO.Directory]::SetCurrentDirectory($neutralDir)
Set-Location -LiteralPath $neutralDir

function Get-InstallDir {
  try {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\' + $RegKey
    $location = (Get-ItemProperty -LiteralPath $key -Name InstallLocation -ErrorAction Stop).InstallLocation
    if ($location -and (Test-Path -LiteralPath ([IO.Path]::Combine($location, $ExeName)) -PathType Leaf)) {
      return $location
    }
  } catch { }
  return [IO.Path]::Combine([IO.Path]::Combine($env:LOCALAPPDATA, 'Programs'), $AppName)
}

function Start-App([string]$Path) {
  try {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($Path)
    $started = [System.Diagnostics.Process]::Start($info)
    Write-Log "started $Path (pid $($started.Id))"
  } catch {
    Write-Log ('could not start ' + $Path + ': ' + $_.Exception.Message)
  }
}

function Start-Previous {
  if (Test-Path -LiteralPath $CurrentExe -PathType Leaf) { Start-App $CurrentExe; return }
  $installed = [IO.Path]::Combine((Get-InstallDir), $ExeName)
  if (Test-Path -LiteralPath $installed -PathType Leaf) { Start-App $installed; return }
  Write-Log 'no installed app to start again'
}

# One helper at a time. Returns the open lock, 'busy' while another helper holds it, or $null on any other error.
function Open-Lock {
  try {
    return [IO.File]::Open($LockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
  } catch {
    $hresult = 0
    if ($null -ne $_.Exception.InnerException) { $hresult = $_.Exception.InnerException.HResult } else { $hresult = $_.Exception.HResult }
    # ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION: another helper has it open.
    if ($hresult -eq -2147024864 -or $hresult -eq -2147024863) { return 'busy' }
    Write-Log ('could not open the helper lock: ' + $_.Exception.Message)
    return $null
  }
}
$lock = Open-Lock
if ($null -eq $lock) { exit 11 }
# Before the ready marker (GOAT quits as soon as it appears): remember when each watched process started, so a
# reused PID is never mistaken for the app. The first PID is the app.
$watched = @()
$appPid = 0
foreach ($token in ($WaitPids -split ',')) {
  $id = 0
  if ([int]::TryParse($token.Trim(), [ref]$id) -and $id -gt 0) {
    if ($appPid -eq 0) { $appPid = $id }
    $proc = Get-Process -Id $id -ErrorAction SilentlyContinue
    if ($null -ne $proc) {
      $start = $null
      try { $start = $proc.StartTime } catch { }
      $watched += [pscustomobject]@{ Id = $id; Start = $start }
    }
  }
}

try {
  [IO.File]::WriteAllText($ReadyPath, [string]$PID)
} catch {
  Write-Log 'could not write the ready marker; nothing installed'
  exit 10
}
if ($lock -is [string]) {
  # A second install click while an earlier helper still runs: GOAT quits now, so this helper takes over if the
  # earlier one ends without installing (it gave up or was killed), and otherwise finds the update already done.
  Write-Log 'another update helper is running; waiting for it to finish'
  $lockDeadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds + $InstallerTimeoutSeconds + 60)
  while ($lock -is [string] -and [DateTime]::UtcNow -lt $lockDeadline) {
    Start-Sleep -Seconds 1
    $lock = Open-Lock
    if ($null -eq $lock) { exit 11 }
  }
  if ($lock -is [string]) {
    Write-Log 'the other update helper is still running; leaving the install to it'
    exit 12
  }
}

function Test-Watched([int]$Id) {
  foreach ($w in $watched) {
    if ($w.Id -ne $Id) { continue }
    $p = Get-Process -Id $w.Id -ErrorAction SilentlyContinue
    if ($null -eq $p) { return $false }
    if ($null -eq $w.Start) { return $true }
    try { return ($p.StartTime -eq $w.Start) } catch { return $true }
  }
  return $false
}

function Get-Blocker([string]$Dir) {
  foreach ($w in $watched) {
    if (Test-Watched $w.Id) {
      $name = 'process'
      try { $name = (Get-Process -Id $w.Id -ErrorAction Stop).ProcessName } catch { }
      return "$name (pid $($w.Id))"
    }
  }
  # Any process still running from the install folder (host, helpers, crash handler) keeps files locked.
  $prefix = $Dir.TrimEnd('\') + '\'
  foreach ($p in (Get-Process)) {
    $path = $null
    try { $path = $p.Path } catch { }
    if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
      return "$($p.ProcessName) (pid $($p.Id))"
    }
  }
  return $null
}

# One line without control characters, at most 300 characters: what GOAT shows of a process name or an error.
function Format-Line([string]$Text) {
  if ([string]::IsNullOrEmpty($Text)) { return '' }
  $parts = @($Text -split '[\r\n]', 2)
  $line = ([string]$parts[0]) -replace '[\x00-\x1F\x7F]', ''
  if ($line.Length -gt 300) { $line = $line.Substring(0, 300) }
  return $line
}

# What GOAT shows once it runs again (windowsUpdateInstaller.ts readWindowsInstallResult), for every exit after GOAT
# quit: the helper's exit code and reason, the process that kept the install folder busy or the error, and for an
# installer failure its exit code and the folder its message names (package-platform-release.ts buildWindowsNsisScript).
function Write-Result([int]$HelperExitCode, [string]$Reason, [string]$Dir = '', [int]$InstallerExitCode = 0, [string]$Blocker = '', [string]$Detail = '') {
  $folder = ''
  $installerCode = $null
  if ($InstallerExitCode -ne 0) {
    $installerCode = $InstallerExitCode
    $Code = $InstallerExitCode
    $base = $Dir.TrimEnd('\')
    if ($Code -eq 6) {
      foreach ($suffix in @('.update-new', '.update-old')) {
        if (Test-Path -LiteralPath ($base + $suffix) -PathType Container) { $folder = $base + $suffix; break }
      }
    } elseif ($Code -eq 7) {
      $folder = $base + '.update-old'
    } elseif ($Code -eq 8) {
      $folder = $base
    }
    if ($folder -ne '') { Write-Log "the installer names the folder $folder" }
  }
  try {
    $record = @{
      folder = $folder
      helperExitCode = $HelperExitCode
      reason = $Reason
      blocker = (Format-Line $Blocker)
      detail = (Format-Line $Detail)
    }
    # Only the installer's own failure has an installer exit code; the key is left out otherwise.
    if ($null -ne $installerCode) { $record['installerExitCode'] = $installerCode }
    $json = ConvertTo-Json -Compress -InputObject $record
    [IO.File]::WriteAllText($ResultPath, $json)
  } catch {
    Write-Log ('could not write the result: ' + $_.Exception.Message)
  }
}

# A result left by an earlier helper describes an earlier attempt.
try { [IO.File]::Delete($ResultPath) } catch { }

$installDir = ''
try {
  $installDir = Get-InstallDir
  Write-Log "waiting up to $TimeoutSeconds s for GOAT to exit (install folder: $installDir)"
  $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
  $blocker = Get-Blocker $installDir
  while ($null -ne $blocker -and [DateTime]::UtcNow -lt $deadline) {
    Start-Sleep -Milliseconds 500
    $blocker = Get-Blocker $installDir
  }
  if ($null -ne $blocker) {
    Write-Log "$blocker still runs after $TimeoutSeconds s; installed app left unchanged"
    Write-Result -HelperExitCode 2 -Reason 'blocked' -Blocker $blocker
    # GOAT itself never quit: it still runs, so starting it again would only open a second copy.
    if (-not (Test-Watched $appPid)) { Start-Previous }
    exit 2
  }
  Start-Sleep -Seconds 1
  if (-not (Test-Path -LiteralPath $SetupPath -PathType Leaf)) {
    Write-Log 'the verified installer is missing; installed app left unchanged'
    Write-Result -HelperExitCode 3 -Reason 'setup-missing'
    Start-Previous
    exit 3
  }
  Write-Log 'running the installer silently'
  $info = New-Object System.Diagnostics.ProcessStartInfo
  $info.FileName = $SetupPath
  $info.Arguments = '/S'
  $info.UseShellExecute = $false
  $info.CreateNoWindow = $true
  $info.WorkingDirectory = $neutralDir
  $installer = [System.Diagnostics.Process]::Start($info)
  if (-not $installer.WaitForExit($InstallerTimeoutSeconds * 1000)) {
    Write-Log "the installer still runs after $InstallerTimeoutSeconds s; not starting GOAT while it runs"
    Write-Result -HelperExitCode 4 -Reason 'installer-timeout'
    exit 4
  }
  $code = $installer.ExitCode
  if ($code -ne 0) {
    Write-Log "the installer failed with exit code $code; the previous version stays installed"
    Write-Result -HelperExitCode 5 -Reason 'installer' -Dir $installDir -InstallerExitCode $code
    Start-Previous
    exit 5
  }
  $installedExe = [IO.Path]::Combine((Get-InstallDir), $ExeName)
  if (-not (Test-Path -LiteralPath $installedExe -PathType Leaf)) {
    Write-Log "the installer finished but $installedExe is missing"
    Write-Result -HelperExitCode 6 -Reason 'installed-missing'
    Start-Previous
    exit 6
  }
  Write-Log 'update installed; starting the new version'
  Start-App $installedExe
  exit 0
} catch {
  Write-Log ('update helper failed: ' + $_.Exception.Message)
  Write-Result -HelperExitCode 9 -Reason 'helper-error' -Detail $_.Exception.Message
  Start-Previous
  exit 9
}
`;


const IDENTITY_BY_BUNDLE_ID: Readonly<Record<string, WindowsInstallIdentity>> = {
  "si.goat.goat2.nightly": { appName: "GOAT 2 (Nightly)", exeName: "GOAT 2 (Nightly).exe", regKey: "GOAT2Nightly" },
  "si.goat.goat2": { appName: "GOAT 2", exeName: "GOAT 2.exe", regKey: "GOAT2" },
};

function fail(detail: string): never {
  throw new UpdateDiagnostic("updateDiagnostic77", { v1: detail });
}

export type WindowsUpdateFolderState = "missing" | "owned" | "foreign";

/**
 * How the installer will treat a folder beside the install: it removes one whose marker holds its text (or is empty,
 * the marker of the first swap installer) and stops with exit 6 at any other folder.
 */
export async function inspectWindowsUpdateFolder(folder: string): Promise<WindowsUpdateFolderState> {
  const info = await stat(folder).catch(() => null);
  if (info === null || !info.isDirectory()) return "missing";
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

/**
 * The installer can only swap the default per-user folder (%LOCALAPPDATA%\Programs\<appName>); a folder chosen
 * with /D= may hold other files, and the installer refuses to update it (exit 8). Refuse here too, before GOAT quits.
 */
export function assertDefaultInstallFolder(
  execPath: string,
  identity: WindowsInstallIdentity,
  env: Readonly<Record<string, string | undefined>>,
): void {
  const localAppData = env["LOCALAPPDATA"];
  const installDir = win32.normalize(win32.dirname(execPath)).toLowerCase();
  const expected =
    typeof localAppData === "string" && localAppData.length > 0
      ? win32.normalize(win32.join(localAppData, "Programs", identity.appName)).toLowerCase()
      : null;
  if (expected === null || installDir !== expected) {
    fail(
      "GOAT is installed in " +
        win32.dirname(execPath) +
        ", not in its default folder, so it cannot update itself. Uninstall it and run the new installer.",
    );
  }
}

export interface WindowsHelperArgsInput {
  readonly scriptPath: string;
  readonly setupPath: string;
  readonly waitPids: readonly number[];
  readonly identity: WindowsInstallIdentity;
  readonly currentExe: string;
  readonly logPath: string;
  readonly readyPath: string;
  readonly lockPath: string;
  readonly resultPath: string;
  readonly waitSeconds: number;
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
    "-SetupPath",
    input.setupPath,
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
    "-LockPath",
    input.lockPath,
    "-ResultPath",
    input.resultPath,
    "-TimeoutSeconds",
    String(input.waitSeconds),
  ];
}

async function waitForReady(readyPath: string, helperPid: number | undefined, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const content = await readFile(readyPath, "utf8").then((text) => text.trim(), () => "");
    if (content.length > 0 && (helperPid === undefined || content === String(helperPid))) return true;
    if (Date.now() >= deadline) return false;
    await new Promise((resolveDelay) => setTimeout(resolveDelay, READY_POLL_MS));
  }
}

/**
 * Writes the helper script, starts it detached and resolves once it wrote its ready marker. Throws (and ends the
 * helper) when it cannot start or never proves it runs, so the caller does not quit.
 */
export async function startWindowsUpdateInstall(
  request: WindowsInstallRequest,
  deps: WindowsInstallDeps,
): Promise<WindowsInstallStarted> {
  if (!request.setupPath.toLowerCase().endsWith(".exe")) fail("the Windows update is not an .exe installer");
  const identity = request.identity ?? resolveWindowsInstallIdentity(request.bundleId, request.execPath);
  assertDefaultInstallFolder(request.execPath, identity, request.env);
  // The installer stops (exit 6) at a folder beside the install it did not make, after GOAT quit: say so now, with
  // the folder, and stay open (#4262).
  const installDir = win32.dirname(request.execPath);
  const inspect = deps.inspectUpdateFolder ?? inspectWindowsUpdateFolder;
  for (const folder of [installDir + ".update-new", installDir + ".update-old"]) {
    if ((await inspect(folder)) === "foreign") throw new UpdateDiagnostic("updateWindowsLeftover", { path: folder });
  }
  const scriptPath = join(request.updatesDir, WINDOWS_HELPER_SCRIPT_FILENAME);
  const logPath = join(request.updatesDir, WINDOWS_HELPER_LOG_FILENAME);
  const lockPath = join(request.updatesDir, WINDOWS_HELPER_LOCK_FILENAME);
  const resultPath = join(request.updatesDir, WINDOWS_HELPER_RESULT_FILENAME);
  const readyPath = join(request.updatesDir, "install-helper-" + randomBytes(6).toString("hex") + ".ready");
  await mkdir(request.updatesDir, { recursive: true });
  // UTF-8 with BOM and CRLF: what Windows PowerShell 5.1 reads without guessing the code page.
  await writeFile(scriptPath, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"), "utf8");
  const waitPids = [request.processId];
  if (typeof request.hostProcessId === "number") waitPids.push(request.hostProcessId);
  const args = buildWindowsHelperArgs({
    scriptPath,
    setupPath: request.setupPath,
    waitPids,
    identity,
    currentExe: request.execPath,
    logPath,
    readyPath,
    lockPath,
    resultPath,
    waitSeconds: clampWindowsWaitSeconds(request.waitSeconds),
  });
  let helperPid: number | undefined;
  try {
    helperPid = await deps.spawnDetached(resolveWindowsPowerShell(request.env), args, request.env);
  } catch (error) {
    if (error instanceof UpdateDiagnostic) throw error;
    fail("could not start the update helper: " + (error instanceof Error ? error.message : String(error)));
  }
  try {
    if (!(await waitForReady(readyPath, helperPid, request.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS))) {
      if (helperPid !== undefined) {
        try {
          deps.killProcess?.(helperPid);
        } catch {
          // Already gone.
        }
      }
      fail("the update helper did not start (see " + WINDOWS_HELPER_LOG_FILENAME + ")");
    }
  } finally {
    await rm(readyPath, { force: true }).catch(() => undefined);
  }
  return { logPath, helperPid };
}

