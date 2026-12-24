// The PowerShell helper packed beside the Windows app (resources\goat2-uninstall-close.ps1). Setup and the uninstaller run
// it to close GOAT, because NSIS cannot match processes by their path.

/**
 * programs are the .exe files this installer installs, relative to the install folder (windowsInstalledPrograms). Only
 * those exact paths are closed: an independently installed server, another channel, or a program of the person's own in
 * a folder chosen with /D= is never touched. The helper only helps: it may be blocked by policy or not see a process of
 * another session, so the callers check the files themselves afterwards (goat2_wait_free).
 */
export function buildWindowsUninstallCloseScript(exeName: string, programs: readonly string[]): string {
  const quote = (value: string): string => "'" + value.replaceAll("'", "''") + "'";
  return [
    "param(",
    "  [Parameter(Mandatory = $true)][string]$InstallDir,",
    "  [Parameter(Mandatory = $true)][ValidateSet('scan', 'close')][string]$Mode,",
    "  [string]$ProofPath = ''",
    ")",
    "$ErrorActionPreference = 'SilentlyContinue'",
    "$root = $InstallDir.TrimEnd('\\')",
    "$appExe = [IO.Path]::Combine($root, " + quote(exeName) + ")",
    "$programs = @(" + programs.map(quote).join(", ") + ")",
    "$paths = @($programs | ForEach-Object { [IO.Path]::Combine($root, $_) })",
    "function Test-Owned([string]$Path) {",
    "  foreach ($candidate in $paths) {",
    "    if ([string]::Equals($candidate, $Path, [StringComparison]::OrdinalIgnoreCase)) { return $true }",
    "  }",
    "  return $false",
    "}",
    "function Get-OwnedGoatProcess([switch]$AppOnly) {",
    "  foreach ($process in (Get-Process)) {",
    "    $path = $null",
    "    try { $path = $process.Path } catch { }",
    "    if (-not $path -or -not (Test-Owned $path)) { continue }",
    "    if ($AppOnly -and -not [string]::Equals($path, $appExe, [StringComparison]::OrdinalIgnoreCase)) { continue }",
    "    $process",
    "  }",
    "}",
    // Windows PowerShell 5.1 gives a single process no Count: every result is wrapped in @() before it is counted.
    "function Wait-Gone([int]$Milliseconds, [switch]$AppOnly) {",
    "  $deadline = [DateTime]::UtcNow.AddMilliseconds($Milliseconds)",
    "  while (@(Get-OwnedGoatProcess -AppOnly:$AppOnly).Count -gt 0) {",
    "    if ([DateTime]::UtcNow -ge $deadline) { return }",
    "    Start-Sleep -Milliseconds 200",
    "  }",
    "}",
    "if ($Mode -eq 'scan') {",
    "  if ($ProofPath -ne '' -and @(Get-OwnedGoatProcess).Count -gt 0) { New-Item -ItemType File -Path $ProofPath -Force | Out-Null }",
    "  exit 0",
    "}",
    // The app closes its windows and stops its host itself; a helper that outlives both gets a moment, then is ended.
    "$asked = $false",
    "foreach ($process in @(Get-OwnedGoatProcess -AppOnly)) {",
    "  try { if ($process.CloseMainWindow()) { $asked = $true } } catch { }",
    "}",
    "if ($asked) { Wait-Gone 8000 -AppOnly }",
    "if (@(Get-OwnedGoatProcess -AppOnly).Count -eq 0) { Wait-Gone 3000 }",
    "foreach ($process in @(Get-OwnedGoatProcess)) {",
    "  try {",
    // The handle keeps the pid from being reused while the path is read again; Kill ends the process through it.
    "    [void]$process.Handle",
    "    if (Test-Owned $process.MainModule.FileName) { $process.Kill() }",
    "  } catch { }",
    "}",
    "Wait-Gone 5000",
    "exit 0",
    "",
  ].join("\r\n");
}
