import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";

export const WINDOWS_DEFAULT_INSTALLER_TIMEOUT_SECONDS = 240;

/**
 * The programs in the install folder that GOAT itself starts and that can outlive the app. The helper ends these, by
 * their whole path, and waits for every other program there, so a shipped program missing here can hold an update back
 * until the helper gives up. The packager refuses a program in neither this list nor the one of the programs a person
 * runs (scripts/release/windows-update-programs.ts).
 */
export const WINDOWS_HELPER_OWNED_PROGRAMS: readonly string[] = [
  "resources\\bin\\goat2-host.exe",
  "resources\\bin\\goat2-screen-cell.exe",
  "resources\\bin\\goat2-acp-mcp-bridge.exe",
  "resources\\bin\\aside-acp.exe",
  "resources\\bin\\goat2-pen.exe",
  "resources\\bin\\goat2-pen-rust.exe",
  "resources\\bin\\cua-driver.exe",
  "resources\\bin\\cua-driver-uia.exe",
  "resources\\bin\\cua-cursor-theme.exe",
  "resources\\bin\\hc.exe",
  "resources\\bin\\conpty\\x64\\OpenConsole.exe",
];

/**
 * The Windows update helper. A constant: every value reaches it as a separate `-File` parameter,
 * so names such as "GOAT 2 (Nightly).exe" are bound as plain strings and never parsed as PowerShell code.
 */
export const WINDOWS_INSTALL_HELPER_SCRIPT = String.raw`param(
  [Parameter(Mandatory = $true)][string]$SetupPath,
  [Parameter(Mandatory = $true)][string]$ExpectedSetupSha256,
  [Parameter(Mandatory = $true)][string]$WaitPids,
  [Parameter(Mandatory = $true)][string]$RegKey,
  [Parameter(Mandatory = $true)][string]$AppName,
  [Parameter(Mandatory = $true)][string]$ExeName,
  [Parameter(Mandatory = $true)][string]$CurrentExe,
  [Parameter(Mandatory = $true)][string]$LogPath,
  [Parameter(Mandatory = $true)][string]$ReadyPath,
  [Parameter(Mandatory = $true)][string]$GoPath,
  [Parameter(Mandatory = $true)][string]$LockPath,
  [Parameter(Mandatory = $true)][string]$ResultPath,
  [Parameter(Mandatory = $true)][int]$TimeoutSeconds,
  [int]$InstallerTimeoutSeconds = 240,
  [string]$Activation = 'foreground',
  [string]$RelaunchDataDir = ''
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

function Get-RegisteredDir {
  try {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\' + $RegKey
    $location = (Get-ItemProperty -LiteralPath $key -Name InstallLocation -ErrorAction Stop).InstallLocation
    if ($location) { return [string]$location }
  } catch { }
  return ''
}

function Start-App([string]$Path) {
  if ($Activation -eq 'none') { return }
  try {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    if ($Activation -eq 'background') { $info.Arguments = '@@BACKGROUND_RELAUNCH_FLAG@@' }
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($Path)
    if ($RelaunchDataDir) { $info.EnvironmentVariables['GOAT2_DATA_DIR'] = $RelaunchDataDir }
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

function Open-Lock {
  try {
    return [IO.File]::Open($LockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
  } catch {
    $hresult = 0
    if ($null -ne $_.Exception.InnerException) { $hresult = $_.Exception.InnerException.HResult } else { $hresult = $_.Exception.HResult }
    if ($hresult -eq -2147024864 -or $hresult -eq -2147024863) { return 'busy' }
    Write-Log ('could not open the helper lock: ' + $_.Exception.Message)
    return $null
  }
}

function Release-Lock {
  if ($null -ne $script:lock -and -not ($script:lock -is [string])) {
    try { $script:lock.Dispose() } catch { }
    $script:lock = $null
  }
}

# #5892: where Windows left this helper. Explorer itself may run in a job that allows no breakaway, and then the helper
# stays in a job GOAT was started in. The helper reports its job and GOAT decides (windowsHelperJobVerdict): it writes
# 'go <pid>' to GoPath only for a helper that will outlive it. Nothing is locked, waited for or installed before.
$jobProbeSource = @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class Goat2HelperJob {
  [StructLayout(LayoutKind.Sequential)]
  struct BASIC_LIMIT {
    public long PerProcessUserTimeLimit; public long PerJobUserTimeLimit; public uint LimitFlags;
    public UIntPtr MinimumWorkingSetSize; public UIntPtr MaximumWorkingSetSize; public uint ActiveProcessLimit;
    public UIntPtr Affinity; public uint PriorityClass; public uint SchedulingClass;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct IO_COUNTERS {
    public ulong ReadOperationCount; public ulong WriteOperationCount; public ulong OtherOperationCount;
    public ulong ReadTransferCount; public ulong WriteTransferCount; public ulong OtherTransferCount;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct EXTENDED_LIMIT {
    public BASIC_LIMIT BasicLimitInformation; public IO_COUNTERS IoInfo; public UIntPtr ProcessMemoryLimit;
    public UIntPtr JobMemoryLimit; public UIntPtr PeakProcessMemoryUsed; public UIntPtr PeakJobMemoryUsed;
  }

  [DllImport("kernel32.dll")]
  static extern IntPtr GetCurrentProcess();
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool result);
  [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "QueryInformationJobObject")]
  static extern bool QueryLimits(IntPtr job, int infoClass, out EXTENDED_LIMIT info, int length, IntPtr returned);
  [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "QueryInformationJobObject")]
  static extern bool QueryList(IntPtr job, int infoClass, IntPtr info, int length, IntPtr returned);

  const int JobObjectBasicProcessIdList = 3, JobObjectExtendedLimitInformation = 9, ERROR_MORE_DATA = 234;

  // "none" outside every job. Else "0x<limit flags> <1|0>": the limit flags of this process's immediate job (a NULL
  // job handle names it) and whether that job's process list, which holds the processes of its child jobs too,
  // holds appPid. Throws when the job cannot be read.
  public static string Facts(int appPid) {
    bool inJob;
    if (!IsProcessInJob(GetCurrentProcess(), IntPtr.Zero, out inJob)) throw new Win32Exception(Marshal.GetLastWin32Error());
    if (!inJob) return "none";
    EXTENDED_LIMIT limits;
    if (!QueryLimits(IntPtr.Zero, JobObjectExtendedLimitInformation, out limits, Marshal.SizeOf(typeof(EXTENDED_LIMIT)), IntPtr.Zero)) {
      throw new Win32Exception(Marshal.GetLastWin32Error());
    }
    int capacity = 1024;
    for (int attempt = 0; attempt < 4; attempt++) {
      int size = 8 + capacity * IntPtr.Size;
      IntPtr list = Marshal.AllocHGlobal(size);
      try {
        Marshal.WriteInt64(list, 0);
        bool ok = QueryList(IntPtr.Zero, JobObjectBasicProcessIdList, list, size, IntPtr.Zero);
        int error = ok ? 0 : Marshal.GetLastWin32Error();
        if (!ok && error != ERROR_MORE_DATA) throw new Win32Exception(error);
        int assigned = Marshal.ReadInt32(list, 0);
        int listed = Marshal.ReadInt32(list, 4);
        if (ok && listed >= assigned && listed <= capacity) {
          bool holdsApp = false;
          for (int i = 0; i < listed; i++) {
            if (Marshal.ReadIntPtr(list, 8 + i * IntPtr.Size).ToInt64() == appPid) { holdsApp = true; break; }
          }
          return String.Format("0x{0:x8} {1}", limits.BasicLimitInformation.LimitFlags, holdsApp ? 1 : 0);
        }
        capacity = Math.Max(capacity * 2, assigned + 64);
      } finally {
        Marshal.FreeHGlobal(list);
      }
    }
    throw new InvalidOperationException("the job's process list kept changing");
  }
}
'@
$jobAppPid = 0
[void][int]::TryParse(([string](($WaitPids -split ',')[0])).Trim(), [ref]$jobAppPid)
$jobFacts = 'unreadable'
try {
  Add-Type -TypeDefinition $jobProbeSource
  $jobFacts = [Goat2HelperJob]::Facts($jobAppPid)
} catch {
  Write-Log ('could not read the job this helper runs in: ' + $_.Exception.Message)
}
try {
  [IO.File]::WriteAllText($ReadyPath, 'job ' + [string]$PID + ' ' + $jobFacts)
} catch {
  Write-Log 'could not report the job this helper runs in; nothing installed'
  exit 14
}
$goDeadline = [DateTime]::UtcNow.AddSeconds(60)
$go = ''
while ($go -ne ('go ' + [string]$PID)) {
  if ([DateTime]::UtcNow -ge $goDeadline) {
    Write-Log ('GOAT did not let this helper go on (job: ' + $jobFacts + '); nothing installed')
    exit 13
  }
  Start-Sleep -Milliseconds 100
  try { $go = ([IO.File]::ReadAllText($GoPath)).Trim() } catch { $go = '' }
}

$lock = Open-Lock
if ($null -eq $lock) { exit 11 }
if ($lock -is [string]) {
  Write-Log 'another update helper is running; this one leaves the install to it'
  try { [IO.File]::WriteAllText($ReadyPath, 'busy ' + [string]$PID) } catch { }
  exit 12
}

# W6: Capture live Process handles early (before GOAT quits) so WaitForExit uses SYNCHRONIZE handles
# rather than PID polling alone, eliminating PID-reuse races. Dispose all handles before setup.exe /S.
$watched = @()
$appPid = 0
foreach ($token in ($WaitPids -split ',')) {
  $id = 0
  if ([int]::TryParse($token.Trim(), [ref]$id) -and $id -gt 0) {
    if ($appPid -eq 0) { $appPid = $id }
    try {
      $proc = [System.Diagnostics.Process]::GetProcessById($id)
      $start = $null
      try { $start = $proc.StartTime } catch { }
      $watched += [pscustomobject]@{ Id = $id; Start = $start; Proc = $proc }
    } catch { }
  }
}

function Dispose-Watched {
  foreach ($w in $watched) {
    if ($null -ne $w.Proc) {
      try { $w.Proc.Dispose() } catch { }
      $w.Proc = $null
    }
  }
}

try {
  [IO.File]::WriteAllText($ReadyPath, [string]$PID)
} catch {
  Dispose-Watched
  Release-Lock
  Write-Log 'could not write the ready marker; nothing installed'
  exit 10
}

function Test-Watched([int]$Id) {
  foreach ($w in $watched) {
    if ($w.Id -ne $Id) { continue }
    if ($null -ne $w.Proc) {
      try { return (-not $w.Proc.HasExited) } catch { }
    }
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
      try { $name = $w.Proc.ProcessName } catch { }
      return "$name (pid $($w.Id))"
    }
  }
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

# W4 (strictly bounded): once, after appPid exited and the grace expired, end what GOAT itself starts from its
# resources\bin and what can outlive the app, matched by whole path (ordinal, ignoring case) in $Dir: a same-named process
# of a nested install, a data dir inside the folder or the system OpenConsole.exe is never touched and keeps blocking, and
# so does anything else (the goat2.exe CLI a person runs too). Ending the host closes the jobs its screen cells and MCP
# bridges run in; cua-driver starts cua-driver-uia and cua-cursor-theme. hc.exe is herdr-core (#4766): its core and
# holders run that file and the holders start conpty\x64\OpenConsole.exe. Since #4766 a core runs from the data dir; one
# started before that, or from the bundled hc when its data-dir copy failed, would block every update. Its terminals end
# with it.
function Test-OwnedPath([string[]]$Paths, [string]$Path) {
  foreach ($candidate in $Paths) {
    if ([string]::Equals($candidate, $Path, [StringComparison]::OrdinalIgnoreCase)) { return $true }
  }
  return $false
}

function Stop-OwnedInstallSidecars([string]$Dir) {
  $root = $Dir.TrimEnd('\')
  $owned = @(@@OWNED_PROGRAMS@@)
  $paths = @($owned | ForEach-Object { [IO.Path]::Combine($root, $_) })
  foreach ($p in (Get-Process)) {
    $path = $null
    try { $path = $p.Path } catch { }
    if (-not $path -or -not (Test-OwnedPath $paths $path)) { continue }
    try {
      # Pin the process first: the handle the Process object opens and keeps stops its pid from being reused while the
      # path is read again, and Kill() ends the process through that same handle.
      [void]$p.Handle
      $handlePath = $p.MainModule.FileName
      if ($handlePath -and (Test-OwnedPath $paths $handlePath)) {
        Write-Log "stopping lingering owned sidecar $handlePath (pid $($p.Id))"
        $p.Kill()
        [void]$p.WaitForExit(3000)
      }
    } catch { } finally { $p.Dispose() }
  }
}

# W3: Non-destructive FileShare.None probe absorbing transient Defender scans, strictly disposed in finally.
function Wait-FileShareProbe([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $true }
  for ($attempt = 0; $attempt -lt 10; $attempt++) {
    $stream = $null
    try {
      $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::None)
      return $true
    } catch {
      Start-Sleep -Milliseconds 250
    } finally {
      if ($null -ne $stream) { try { $stream.Dispose() } catch { } }
    }
  }
  return $false
}

function Format-Line([string]$Text) {
  if ([string]::IsNullOrEmpty($Text)) { return '' }
  $parts = @($Text -split '[\r\n]', 2)
  $line = ([string]$parts[0]) -replace '[\x00-\x1F\x7F]', ''
  if ($line.Length -gt 300) { $line = $line.Substring(0, 300) }
  return $line
}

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
    if ($null -ne $installerCode) { $record['installerExitCode'] = $installerCode }
    $json = ConvertTo-Json -Compress -InputObject $record
    [IO.File]::WriteAllText($ResultPath, $json)
  } catch {
    Write-Log ('could not write the result: ' + $_.Exception.Message)
  }
}

try { [IO.File]::Delete($ResultPath) } catch { }

# A busy host may refuse the atomic idle-stop after this helper signaled ready.
# The unique ready name binds cancellation to just this install attempt.
function Exit-IfCancelled {
  $cancel = $ReadyPath + '.cancel'
  if ([IO.File]::Exists($cancel)) {
    Dispose-Watched
    Release-Lock
    try { [IO.File]::Delete($cancel) } catch { }
    Write-Log 'cancelled before install; keeping the running version'
    exit 0
  }
}

$installDir = ''
try {
  $installDir = Get-InstallDir
  $registeredAtStart = Get-RegisteredDir
  Write-Log "waiting up to $TimeoutSeconds s for GOAT to exit (install folder: $installDir)"
  $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)

  # W6: Wait directly on captured SYNCHRONIZE handles first.
  foreach ($w in $watched) {
    if ($null -ne $w.Proc) {
      $remainingMs = [int][Math]::Max(0, ($deadline - [DateTime]::UtcNow).TotalMilliseconds)
      if ($remainingMs -gt 0) {
        try {
          while (-not $w.Proc.WaitForExit([Math]::Min(250, $remainingMs))) {
            Exit-IfCancelled
            $remainingMs = [int][Math]::Max(0, ($deadline - [DateTime]::UtcNow).TotalMilliseconds)
            if ($remainingMs -eq 0) { break }
          }
        } catch { }
        Exit-IfCancelled
      }
    }
  }

  $sidecarGraceDone = $false
  $blocker = Get-Blocker $installDir
  while ($null -ne $blocker -and [DateTime]::UtcNow -lt $deadline) {
    Exit-IfCancelled
    if (-not $sidecarGraceDone -and -not (Test-Watched $appPid)) {
      Start-Sleep -Milliseconds 1500
      Stop-OwnedInstallSidecars $installDir
      $sidecarGraceDone = $true
    } else {
      Start-Sleep -Milliseconds 500
    }
    $blocker = Get-Blocker $installDir
  }
  if ($null -ne $blocker) {
    $appStillAlive = Test-Watched $appPid
    Dispose-Watched
    Write-Log "$blocker still runs after $TimeoutSeconds s; installed app left unchanged"
    Write-Result -HelperExitCode 2 -Reason 'blocked' -Blocker $blocker
    Release-Lock
    if (-not $appStillAlive) { Start-Previous }
    exit 2
  }
  Dispose-Watched
  Start-Sleep -Milliseconds 250

  if (-not (Test-Path -LiteralPath $SetupPath -PathType Leaf)) {
    Write-Log 'the verified installer is missing; installed app left unchanged'
    Write-Result -HelperExitCode 3 -Reason 'setup-missing'
    Release-Lock
    Start-Previous
    exit 3
  }

  # A person uninstalled GOAT while this helper waited for it to quit: installing now would bring it back.
  if ((Get-RegisteredDir) -eq '' -and ($registeredAtStart -ne '' -or -not (Test-Path -LiteralPath $CurrentExe -PathType Leaf))) {
    Write-Log 'GOAT was uninstalled while the update waited; nothing installed'
    Release-Lock
    exit 0
  }
  $registered = Get-RegisteredDir
  $runningDir = [IO.Path]::GetDirectoryName($CurrentExe)
  $registeredOk = ($registered -eq '') -or [string]::Equals($registered.TrimEnd('\'), $runningDir.TrimEnd('\'), [StringComparison]::OrdinalIgnoreCase)
  if (-not $registeredOk -and [string]::Equals($registered.TrimEnd('\'), $runningDir.TrimEnd('\') + '.update-old', [StringComparison]::OrdinalIgnoreCase) -and -not (Test-Path -LiteralPath $registered)) {
    $registeredOk = $true
  }
  if (-not $registeredOk) {
    Write-Log "the installer would update $registered, not $runningDir; installed app left unchanged"
    Write-Result -HelperExitCode 7 -Reason 'helper-error' -Detail ('Windows lists GOAT as installed in ' + $registered + ', not in ' + $runningDir)
    Release-Lock
    Start-Previous
    exit 7
  }

  # W1 second-line TOCTOU defense (primary check already ran pre-quit during background staging).
  $currentSignature = $null
  try { $currentSignature = Get-AuthenticodeSignature -LiteralPath $CurrentExe } catch { Write-Log ('could not read the signature of ' + $CurrentExe + ': ' + $_.Exception.Message) }
  if ($null -ne $currentSignature -and $currentSignature.Status -eq 'Valid') {
    $setupStatus = 'unreadable'
    try { $setupStatus = [string](Get-AuthenticodeSignature -LiteralPath $SetupPath).Status } catch { }
    if ($setupStatus -ne 'Valid') {
      Write-Log "the installer's Authenticode signature is $setupStatus; installed app left unchanged"
      Write-Result -HelperExitCode 8 -Reason 'helper-error' -Detail ('the installer is not validly signed (' + $setupStatus + ')')
      Release-Lock
      Start-Previous
      exit 8
    }
  }

  # W3: Non-destructive FileShare.None lock probe on main exe and bundled host before invoking setup.exe /S.
  [void](Wait-FileShareProbe ([IO.Path]::Combine($installDir, $ExeName)))
  [void](Wait-FileShareProbe ([IO.Path]::Combine($installDir, 'resources\bin\goat2-host.exe')))

  Exit-IfCancelled

  # Recheck the prepared installer after the app exits, through one handle that denies writes, deletes and renames
  # and stays open until the installer process exists, so the file that runs is the file that was hashed.
  $setupHash = ''
  $setupLock = $null
  try {
    $setupLock = [System.IO.File]::Open($SetupPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try { $setupHash = [BitConverter]::ToString($sha.ComputeHash($setupLock)).Replace('-', '') } finally { $sha.Dispose() }
  } catch { }
  if ($setupHash -ne $ExpectedSetupSha256) {
    if ($null -ne $setupLock) { $setupLock.Dispose() }
    Write-Log 'the installer digest changed; installed app left unchanged'
    Write-Result -HelperExitCode 8 -Reason 'helper-error' -Detail 'the installer digest could not be verified'
    Release-Lock
    Start-Previous
    exit 8
  }
  Write-Log 'running the installer silently'
  $info = New-Object System.Diagnostics.ProcessStartInfo
  $info.FileName = $SetupPath
  $info.Arguments = '/S'
  $info.UseShellExecute = $false
  $info.CreateNoWindow = $true
  $info.WorkingDirectory = $neutralDir
  try { $installer = [System.Diagnostics.Process]::Start($info) } finally { $setupLock.Dispose() }
  if (-not $installer.WaitForExit($InstallerTimeoutSeconds * 1000)) {
    # W7 + transactional recovery proof (C-Gate Round 2 P1 #4 & #6): kill stalled installer tree,
    # require taskkill exit 0/128, verify parent exit AND zero remaining descendant/install-tree
    # processes, and only restore a backup carrying NSIS's .goat2-update-folder marker.
    Write-Log "the installer stalled after $InstallerTimeoutSeconds s; terminating process tree pid $($installer.Id)"
    $killExit = -1
    try {
      & taskkill.exe /PID $installer.Id /T /F 2>$null | Out-Null
      $killExit = $LASTEXITCODE
    } catch { }
    $installerExited = $false
    try { $installerExited = $installer.WaitForExit(10000) } catch { }
    if (-not $installerExited) {
      try { $installerExited = $installer.HasExited } catch { }
    }
    $killOk = ($killExit -eq 0 -or $killExit -eq 128)
    $oldDir = $installDir.TrimEnd('\') + '.update-old'
    $newDir = $installDir.TrimEnd('\') + '.update-new'
    $strayFound = $false
    if ($killOk -and $installerExited) {
      try {
        $dirPrefixes = @(
          ($installDir.TrimEnd('\') + '\'),
          ($oldDir + '\'),
          ($newDir + '\')
        )
        $procs = Get-CimInstance -ClassName Win32_Process -ErrorAction Stop
        foreach ($p in $procs) {
          if ([int]$p.ProcessId -eq $PID) { continue }
          if ([int]$p.ParentProcessId -eq $installer.Id) { $strayFound = $true; break }
          $ep = [string]$p.ExecutablePath
          if (-not [string]::IsNullOrWhiteSpace($ep)) {
            foreach ($pfx in $dirPrefixes) {
              if ($ep.StartsWith($pfx, [System.StringComparison]::OrdinalIgnoreCase)) { $strayFound = $true; break }
            }
          }
          if ($strayFound) { break }
        }
      } catch {
        # Cannot prove descendant termination -> fail closed.
        $strayFound = $true
      }
    }
    if (-not $killOk -or -not $installerExited -or $strayFound) {
      Write-Log "stalled installer pid $($installer.Id) teardown unproven (killExit=$killExit exited=$installerExited stray=$strayFound); refusing to relaunch"
      Write-Result -HelperExitCode 4 -Reason 'installer-timeout' -Detail 'installer process tree could not be stopped cleanly; reinstall manually'
      Release-Lock
      exit 4
    }
    $mainExePath = [IO.Path]::Combine($installDir, $ExeName)
    $oldExePath = [IO.Path]::Combine($oldDir, $ExeName)
    # Match NSIS's real marker (WINDOWS_UPDATE_FOLDER_MARKER = '.goat2-update-folder', text empty or 'goat2-update-folder/1').
    $oldMarkerPath = [IO.Path]::Combine($oldDir, '.goat2-update-folder')
    $markerValid = $false
    if (Test-Path -LiteralPath $oldMarkerPath -PathType Leaf) {
      try {
        $markerText = ([IO.File]::ReadAllText($oldMarkerPath)).Trim()
        $markerValid = ($markerText -eq '' -or $markerText -eq 'goat2-update-folder/1')
      } catch { }
    }
    $restored = $false
    if (-not (Test-Path -LiteralPath $installDir) -and (Test-Path -LiteralPath $oldExePath -PathType Leaf) -and $markerValid) {
      if (Wait-FileShareProbe $oldExePath) {
        try {
          [IO.Directory]::Move($oldDir, $installDir)
          $restoredMarker = [IO.Path]::Combine($installDir, '.goat2-update-folder')
          if (Test-Path -LiteralPath $restoredMarker -PathType Leaf) {
            Remove-Item -LiteralPath $restoredMarker -Force -ErrorAction SilentlyContinue
          }
          $restored = (Test-Path -LiteralPath $mainExePath -PathType Leaf)
          if ($restored) { Write-Log "restored verified backup $oldDir to $installDir after installer timeout" }
        } catch {
          Write-Log ('could not restore backup after installer timeout: ' + $_.Exception.Message)
        }
      }
    } elseif ((Test-Path -LiteralPath $mainExePath -PathType Leaf) -and -not (Test-Path -LiteralPath $oldDir)) {
      # NSIS stalled before moving $installDir aside (e.g. during unpack into .update-new); existing install is intact.
      $staleMarker = [IO.Path]::Combine($installDir, '.goat2-update-folder')
      if (Test-Path -LiteralPath $staleMarker -PathType Leaf) {
        Remove-Item -LiteralPath $staleMarker -Force -ErrorAction SilentlyContinue
      }
      $restored = $true
      Write-Log "verified existing install at $installDir stayed intact after installer timeout"
    }
    if ($restored) {
      Write-Result -HelperExitCode 4 -Reason 'installer-timeout'
      Release-Lock
      Start-Previous
    } else {
      Write-Result -HelperExitCode 4 -Reason 'installer-timeout' -Detail 'installer timed out in an indeterminate state; reinstall manually'
      Release-Lock
    }
    exit 4
  }
  $code = $installer.ExitCode
  if ($code -ne 0) {
    Write-Log "the installer failed with exit code $code; the previous version stays installed"
    Write-Result -HelperExitCode 5 -Reason 'installer' -Dir $installDir -InstallerExitCode $code
    Release-Lock
    # 11: another setup or uninstall of this channel runs or just finished. Starting GOAT would hold the files it works on.
    if ($code -ne 11) { Start-Previous }
    exit 5
  }
  $installedExe = [IO.Path]::Combine((Get-InstallDir), $ExeName)
  if (-not (Test-Path -LiteralPath $installedExe -PathType Leaf)) {
    Write-Log "the installer finished but $installedExe is missing"
    Write-Result -HelperExitCode 6 -Reason 'installed-missing'
    Release-Lock
    Start-Previous
    exit 6
  }
  Write-Log 'update installed; starting the new version'
  Release-Lock
  Start-App $installedExe
  exit 0
} catch {
  Dispose-Watched
  Write-Log ('update helper failed: ' + $_.Exception.Message)
  Write-Result -HelperExitCode 9 -Reason 'helper-error' -Detail $_.Exception.Message
  Release-Lock
  Start-Previous
  exit 9
}
`.replace("@@BACKGROUND_RELAUNCH_FLAG@@", BACKGROUND_RELAUNCH_FLAG)
  .replace("@@OWNED_PROGRAMS@@", () => WINDOWS_HELPER_OWNED_PROGRAMS.map((rel) => "'" + rel + "'").join(", "));
