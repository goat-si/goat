import { randomBytes } from "node:crypto";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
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
    if (Test-Watched $w.Id) { return "pid $($w.Id)" }
  }
  # Any process still running from the install folder (host, helpers, crash handler) keeps files locked.
  $prefix = $Dir.TrimEnd('\') + '\'
  foreach ($p in (Get-Process)) {
    $path = $null
    try { $path = $p.Path } catch { }
    if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
      return "pid $($p.Id) ($($p.ProcessName))"
    }
  }
  return $null
}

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
    # GOAT itself never quit: it still runs, so starting it again would only open a second copy.
    if (-not (Test-Watched $appPid)) { Start-Previous }
    exit 2
  }
  Start-Sleep -Seconds 1
  if (-not (Test-Path -LiteralPath $SetupPath -PathType Leaf)) {
    Write-Log 'the verified installer is missing; installed app left unchanged'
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
    exit 4
  }
  $code = $installer.ExitCode
  if ($code -ne 0) {
    Write-Log "the installer failed with exit code $code; the previous version stays installed"
    Start-Previous
    exit 5
  }
  $installedExe = [IO.Path]::Combine((Get-InstallDir), $ExeName)
  if (-not (Test-Path -LiteralPath $installedExe -PathType Leaf)) {
    Write-Log "the installer finished but $installedExe is missing"
    Start-Previous
    exit 6
  }
  Write-Log 'update installed; starting the new version'
  Start-App $installedExe
  exit 0
} catch {
  Write-Log ('update helper failed: ' + $_.Exception.Message)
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
  const scriptPath = join(request.updatesDir, WINDOWS_HELPER_SCRIPT_FILENAME);
  const logPath = join(request.updatesDir, WINDOWS_HELPER_LOG_FILENAME);
  const lockPath = join(request.updatesDir, WINDOWS_HELPER_LOCK_FILENAME);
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

