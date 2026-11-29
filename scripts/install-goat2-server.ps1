# Sets up this machine's GOAT 2 server on Windows: goat2-host.exe (no desktop app, Electron or
# Node), a Task Scheduler logon task for this user (as Pen does; no admin rights), and prints its
# status. One server per machine and data dir (PRD /lifecycle).
#
#   irm https://raw.githubusercontent.com/goat-si/goat/goat2/scripts/install-goat2-server.ps1 | iex
#   .\install-goat2-server.ps1 -Archive .\goat2-host-windows-x64.zip
#
# Parameters:
#   -Archive FILE   install goat2-host.exe from this zip (goat2-host-windows-<arch>.zip); a SHA256SUMS
#                   file beside it is checked
#   -FromSource     build goat2-host with cargo even if GOAT2_RELEASE_BASE_URL is set
#   -Ref REF        git branch, tag or commit to build (default goat2)
#   -DataDir DIR    the server's data dir (default %USERPROFILE%\.goat2)
#   -Port PORT      fixed port (default: a free one, named in <data dir>\host.json)
#   -NoService      skip the logon task; run goat2-host serve yourself
#
# Where goat2-host.exe comes from, first that applies: -Archive; GOAT2_RELEASE_BASE_URL
# (<url>/goat2-host-windows-<arch>.zip and <url>/SHA256SUMS); otherwise a cargo build of
# https://github.com/goat-si/goat (needs git, cargo and the MSVC build tools). Running the script
# again updates the binary and restarts the task.
#
# Environment: GOAT2_INSTALL_BIN_DIR (default %LOCALAPPDATA%\goat2\bin), GOAT2_RELEASE_BASE_URL,
# GOAT2_REPO_URL. Shape lifted from install-goat2-server.sh (GOAT v1 scripts/install-goat-server.sh).
param(
  [string]$Archive = "",
  [switch]$FromSource,
  [string]$Ref = "goat2",
  [string]$DataDir = "",
  [int]$Port = 0,
  [switch]$NoService
)
$ErrorActionPreference = "Stop"

function Fail([string]$Message) {
  Write-Error "goat2 server install: $Message"
  exit 1
}

$binDir = if ($env:GOAT2_INSTALL_BIN_DIR) { $env:GOAT2_INSTALL_BIN_DIR } else { Join-Path $env:LOCALAPPDATA "goat2\bin" }
$repoUrl = if ($env:GOAT2_REPO_URL) { $env:GOAT2_REPO_URL } else { "https://github.com/goat-si/goat.git" }
$releaseUrl = $env:GOAT2_RELEASE_BASE_URL
$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
  "AMD64" { "x64" }
  "ARM64" { "arm64" }
  default { Fail "unsupported architecture $($env:PROCESSOR_ARCHITECTURE)" }
}
$asset = "goat2-host-windows-$arch.zip"
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("goat2-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $work | Out-Null

function Test-Sum([string]$File, [string]$Sums) {
  $name = Split-Path $File -Leaf
  $line = Get-Content $Sums | Where-Object { $_ -match ("\s\*?" + [regex]::Escape($name) + "$") } | Select-Object -First 1
  if (-not $line) { Fail "$name is not listed in $Sums" }
  $expected = ($line -split "\s+")[0].ToLower()
  $actual = (Get-FileHash -Algorithm SHA256 $File).Hash.ToLower()
  if ($actual -ne $expected) { Fail "checksum mismatch for $name" }
}

function Expand-Host([string]$Zip) {
  if ((Split-Path $Zip -Leaf) -ne $asset) { Fail "$(Split-Path $Zip -Leaf) is not built for windows-$arch ($asset)" }
  $out = Join-Path $work "unpacked"
  Expand-Archive -Path $Zip -DestinationPath $out -Force
  $found = Get-ChildItem -Path $out -Recurse -Filter "goat2-host.exe" | Select-Object -First 1
  if (-not $found) { Fail "no goat2-host.exe in $(Split-Path $Zip -Leaf)" }
  return $found.FullName
}

try {
  if ($Archive) {
    if (-not (Test-Path $Archive)) { Fail "$Archive does not exist" }
    $sums = Join-Path (Split-Path (Resolve-Path $Archive) -Parent) "SHA256SUMS"
    if (Test-Path $sums) { Test-Sum (Resolve-Path $Archive).Path $sums }
    $built = Expand-Host (Resolve-Path $Archive).Path
  } elseif ($releaseUrl -and -not $FromSource) {
    $base = $releaseUrl.TrimEnd("/")
    Write-Host "Downloading $asset..."
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $work $asset)
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $work "SHA256SUMS")
    Test-Sum (Join-Path $work $asset) (Join-Path $work "SHA256SUMS")
    $built = Expand-Host (Join-Path $work $asset)
  } else {
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Fail "git is required to build goat2-host from source" }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
      Fail "cargo is required to build goat2-host from source: install Rust from https://rustup.rs (with the MSVC build tools), or pass -Archive"
    }
    Write-Host "Building goat2-host from $repoUrl $Ref (a few minutes)..."
    $src = Join-Path $work "src"
    git init -q $src
    git -C $src fetch -q --depth 1 $repoUrl $Ref
    if ($LASTEXITCODE -ne 0) { Fail "could not fetch $Ref from $repoUrl" }
    git -C $src checkout -q FETCH_HEAD
    $env:GOAT2_BUILD_COMMIT = (git -C $src rev-parse HEAD).Trim()
    Push-Location $src
    cargo build --release --locked -p goat2-host
    $code = $LASTEXITCODE
    Pop-Location
    if ($code -ne 0) { Fail "cargo build failed" }
    $built = Join-Path $src "target\release\goat2-host.exe"
  }

  & $built version | Out-Null
  if ($LASTEXITCODE -ne 0) { Fail "the goat2-host binary does not run on this machine" }

  # A running task keeps its binary open: stop it before replacing the file.
  New-Item -ItemType Directory -Path $binDir -Force | Out-Null
  $goat2 = Join-Path $binDir "goat2-host.exe"
  $hostArgs = @()
  if ($DataDir) { $hostArgs += @("--data-dir", $DataDir) }
  if ($Port -ne 0) { $hostArgs += @("--port", "$Port") }
  if ((Test-Path $goat2) -and -not $NoService) {
    & $goat2 service uninstall @hostArgs | Out-Null
  }
  Copy-Item -Force $built $goat2
  Copy-Item -Force $built (Join-Path $binDir "goat2.exe")
  Write-Host "Installed $(& $goat2 version) at $goat2 (also: goat2.exe)."

  $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
  if (-not (($userPath -split ";") -contains $binDir)) {
    [Environment]::SetEnvironmentVariable("Path", ($userPath.TrimEnd(";") + ";" + $binDir), "User")
    Write-Host "Added $binDir to your user PATH (new shells)."
  }

  if ($NoService) {
    Write-Host "Skipping the logon task. Start the server with: $goat2 serve $($hostArgs -join ' ')"
  } else {
    Write-Host "Starting GOAT 2 as a logon task..."
    & $goat2 service install @hostArgs
    if ($LASTEXITCODE -ne 0) { Fail "the task did not start; $goat2 service status shows why, or run $goat2 serve" }
  }

  Write-Host ""
  Write-Host "GOAT 2 server on $($env:COMPUTERNAME):"
  & $goat2 status @hostArgs
} finally {
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
