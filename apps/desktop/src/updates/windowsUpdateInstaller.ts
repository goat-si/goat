import { randomBytes } from "node:crypto";
import { spawn as nodeSpawn } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { mkdir, open, readFile, rm, stat, writeFile } from "node:fs/promises";
import { join, win32 } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";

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
  /** Whether another helper holds install-helper.lock (default: opening it answers EBUSY, a share-none holder). */
  readonly isHelperLockHeld?: (lockPath: string) => Promise<boolean>;
  /** Long-path resolution and existence checks for the install folder (default: the disk). */
  readonly paths?: WindowsInstallPathProbes;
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
  /** Automatic installs: start the new version with BACKGROUND_RELAUNCH_FLAG so it does not take focus. */
  readonly relaunchInBackground?: boolean;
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
  [int]$InstallerTimeoutSeconds = 3600,
  [string]$Activation = 'foreground'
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

# The folder the installer will update (its InstallDirRegKey), or '' when none is registered.
function Get-RegisteredDir {
  try {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\' + $RegKey
    $location = (Get-ItemProperty -LiteralPath $key -Name InstallLocation -ErrorAction Stop).InstallLocation
    if ($location) { return [string]$location }
  } catch { }
  return ''
}

function Start-App([string]$Path) {
  try {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    # An automatic install relaunches without taking focus (main.ts shows the first window inactive).
    if ($Activation -eq 'background') { $info.Arguments = '@@BACKGROUND_RELAUNCH_FLAG@@' }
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
if ($lock -is [string]) {
  # #4764: another helper runs. Say so instead of the ready marker, so GOAT stays open and tells the person, and
  # never quit GOAT into a helper that would wait behind the other one and then for the app that one starts.
  Write-Log 'another update helper is running; this one leaves the install to it'
  try { [IO.File]::WriteAllText($ReadyPath, 'busy ' + [string]$PID) } catch { }
  exit 12
}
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
      # The installer registered the old app where it stayed; a recovery run that failed again leaves it there too.
      $registered = (Get-RegisteredDir).TrimEnd('\')
      if ($registered.EndsWith('.update-old', [StringComparison]::OrdinalIgnoreCase)) { $folder = $registered } else { $folder = $base + '.update-old' }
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
  # #4764: the installer updates the folder the registry names (InstallDirRegKey). It must be the one GOAT ran from,
  # or "setup.exe /S" would update (or freshly install into) another folder.
  $registered = Get-RegisteredDir
  $runningDir = [IO.Path]::GetDirectoryName($CurrentExe)
  $registeredOk = ($registered -eq '') -or [string]::Equals($registered.TrimEnd('\'), $runningDir.TrimEnd('\'), [StringComparison]::OrdinalIgnoreCase)
  # An exit-7 recovery killed after it moved the app back still names the missing "<folder>.update-old": the installer
  # adopts the folder GOAT runs from (windows-nsis-script.ts goat2_recover_adopt).
  if (-not $registeredOk -and [string]::Equals($registered.TrimEnd('\'), $runningDir.TrimEnd('\') + '.update-old', [StringComparison]::OrdinalIgnoreCase) -and -not (Test-Path -LiteralPath $registered)) {
    $registeredOk = $true
  }
  if (-not $registeredOk) {
    Write-Log "the installer would update $registered, not $runningDir; installed app left unchanged"
    Write-Result -HelperExitCode 7 -Reason 'helper-error' -Detail ('Windows lists GOAT as installed in ' + $registered + ', not in ' + $runningDir)
    Start-Previous
    exit 7
  }
  # #4764: a release signed with Authenticode only updates to a validly signed installer (any trusted signer, so a
  # renewed or changed certificate still updates); unsigned builds keep updating through the Ed25519 check alone.
  $currentSignature = $null
  try { $currentSignature = Get-AuthenticodeSignature -LiteralPath $CurrentExe } catch { Write-Log ('could not read the signature of ' + $CurrentExe + ': ' + $_.Exception.Message) }
  if ($null -ne $currentSignature -and $currentSignature.Status -eq 'Valid') {
    $setupStatus = 'unreadable'
    try { $setupStatus = [string](Get-AuthenticodeSignature -LiteralPath $SetupPath).Status } catch { }
    if ($setupStatus -ne 'Valid') {
      Write-Log "the installer's Authenticode signature is $setupStatus; installed app left unchanged"
      Write-Result -HelperExitCode 8 -Reason 'helper-error' -Detail ('the installer is not validly signed (' + $setupStatus + ')')
      Start-Previous
      exit 8
    }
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
`.replace("@@BACKGROUND_RELAUNCH_FLAG@@", BACKGROUND_RELAUNCH_FLAG);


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
  /** "background": the relaunched app does not take focus. */
  readonly activation?: "foreground" | "background";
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
    "-Activation",
    input.activation ?? "foreground",
  ];
}

/** "ready", "busy" (another helper holds the lock; this one exits) or "timeout". */
async function waitForReady(readyPath: string, helperPid: number | undefined, timeoutMs: number): Promise<"ready" | "busy" | "timeout"> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const content = await readFile(readyPath, "utf8").then((text) => text.trim(), () => "");
    const busy = /^busy (\d+)$/u.exec(content);
    if (busy !== null && (helperPid === undefined || busy[1] === String(helperPid))) return "busy";
    if (busy === null && content.length > 0 && (helperPid === undefined || content === String(helperPid))) return "ready";
    if (Date.now() >= deadline) return "timeout";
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
  request: WindowsInstallRequest,
  deps: WindowsInstallDeps,
): Promise<WindowsInstallStarted> {
  if (!request.setupPath.toLowerCase().endsWith(".exe")) fail("the Windows update is not an .exe installer");
  const identity = request.identity ?? resolveWindowsInstallIdentity(request.bundleId, request.execPath);
  const folder = assertDefaultInstallFolder(request.execPath, identity, request.env, deps.paths);
  // The helper compares the folder GOAT runs from with the registered InstallLocation (long form, written by NSIS).
  const currentExe = longWindowsPath(request.execPath, deps.paths ?? DISK_PATH_PROBES);
  // The installer stops (exit 6) at a folder beside the install it did not make, after GOAT quit: say so now, with
  // the folder, and stay open (#4262). In the exit-7 recovery GOAT runs from "<default>.update-old" itself.
  const inspect = deps.inspectUpdateFolder ?? inspectWindowsUpdateFolder;
  const besides = [folder.defaultDir + ".update-new", ...(folder.recovering ? [] : [folder.defaultDir + ".update-old"])];
  for (const beside of besides) {
    if ((await inspect(beside)) === "foreign") throw new UpdateDiagnostic("updateWindowsLeftover", { path: beside });
  }
  const logPath = join(request.updatesDir, WINDOWS_HELPER_LOG_FILENAME);
  const lockPath = join(request.updatesDir, WINDOWS_HELPER_LOCK_FILENAME);
  const resultPath = join(request.updatesDir, WINDOWS_HELPER_RESULT_FILENAME);
  if (await (deps.isHelperLockHeld ?? isWindowsHelperLockHeld)(lockPath)) fail(ANOTHER_UPDATE_RUNS);
  // One script per start (#4764): a second start never rewrites the file an earlier helper is about to read.
  const id = randomBytes(6).toString("hex");
  const scriptPath = join(request.updatesDir, "install-helper-" + id + ".ps1");
  const readyPath = join(request.updatesDir, "install-helper-" + id + ".ready");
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
    currentExe,
    logPath,
    readyPath,
    lockPath,
    resultPath,
    waitSeconds: clampWindowsWaitSeconds(request.waitSeconds),
    activation: request.relaunchInBackground === true ? "background" : "foreground",
  });
  let helperPid: number | undefined;
  try {
    helperPid = await deps.spawnDetached(resolveWindowsPowerShell(request.env), args, request.env);
  } catch (error) {
    await rm(scriptPath, { force: true }).catch(() => undefined);
    if (error instanceof UpdateDiagnostic) throw error;
    fail("could not start the update helper: " + (error instanceof Error ? error.message : String(error)));
  }
  try {
    const answer = await waitForReady(readyPath, helperPid, request.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS);
    if (answer === "busy") fail(ANOTHER_UPDATE_RUNS);
    if (answer === "timeout") {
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
    await rm(scriptPath, { force: true }).catch(() => undefined);
  }
  return { logPath, helperPid };
}

/**
 * #4764: what the hidden launcher compiles (Add-Type) to start the helper. CreateProcessW with the helper's standard
 * handles on NUL (PROC_THREAD_ATTRIBUTE_HANDLE_LIST: no other handle, Node's pipe included, is inherited),
 * CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP and CREATE_BREAKAWAY_FROM_JOB. A job that refuses breakaway
 * (ERROR_ACCESS_DENIED) gets one start without it. Either way the helper starts suspended, and if it is still in any job
 * (an outer nested job may keep it after a partial breakaway) it is ended and the start fails, so GOAT stays open: the
 * job might be KILL_ON_JOB_CLOSE.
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
  static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool result);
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
  // outside every Job Object, so quitting GOAT (or the job it runs in closing) never ends it. Returns its pid.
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
        // Breakaway from nested jobs can be partial (an outer job that refuses it keeps the child): whichever start
        // worked, the helper runs only when it is in no job at all.
        bool inJob;
        if (!IsProcessInJob(pi.hProcess, IntPtr.Zero, out inJob) || inJob) {
          TerminateProcess(pi.hProcess, 1);
          throw new InvalidOperationException("Windows keeps the update helper in the job GOAT runs in, so it would end with GOAT");
        }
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
  return new Promise((resolvePid, reject) => {
    const launcher = spawnProcess(resolveWindowsPowerShell(env), ["-NoProfile", "-NonInteractive", "-Command", WINDOWS_HELPER_LAUNCHER_SCRIPT], {
      windowsHide: true,
      timeout: 60_000,
      stdio: ["ignore", "pipe", "ignore"],
      env: { ...env, GOAT_UPDATE_PROGRAM: file, GOAT_UPDATE_ARGUMENTS: quoteWindowsArguments(args), GOAT_UPDATE_SPAWNER: WINDOWS_HELPER_SPAWNER_SOURCE },
    });
    let output = "";
    let settled = false;
    const settle = (line: string): void => {
      if (settled) return;
      settled = true;
      const parsed = parseWindowsLauncherLine(line);
      if ("pid" in parsed) resolvePid(parsed.pid);
      else reject(new UpdateDiagnostic("updateDiagnostic77", { v1: "could not start the update helper: " + parsed.error }));
    };
    launcher.stdout?.setEncoding("utf8").on("data", (chunk: string) => {
      output += chunk;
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
      if (output.trim().length > 0 && !output.includes("\n")) settle(output);
      if (settled) return;
      settled = true;
      reject(new UpdateDiagnostic("updateDiagnostic77", { v1: "the Windows launcher exited without reporting an update helper PID" }));
    });
  });
}


