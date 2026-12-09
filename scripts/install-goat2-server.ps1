# Headless GOAT 2 installer, adapted from v1 scripts/install-goat-server.sh:1-20,64-179
# and scripts/install.sh:197-368 @ 916b5ccc1b2, and pen/install/install.ps1.
# A running host or task is left running. The service task starts <Prefix>\current\<unit>\goat2-host.exe,
# a junction to the active version folder; goat2-host service install --data-dir D (or goat2-host update)
# restarts it on this version without changing the task.
param(
  [string]$Archive = '', [string]$Binary = '', [string]$Sha256 = '',
  [string]$BaseUrl = $env:GOAT2_RELEASE_BASE_URL, [string]$Version = 'latest',
  [string]$Repo = $(if ($env:GOAT2_RELEASE_REPO) { $env:GOAT2_RELEASE_REPO } else { 'goat-si/goat2-releases' }),
  [string]$Channel = $(if ($env:GOAT2_RELEASE_CHANNEL) { $env:GOAT2_RELEASE_CHANNEL } else { 'stable' }),
  [string]$DataDir = (Join-Path $env:USERPROFILE '.goat2'),
  [string]$Prefix = (Join-Path $env:LOCALAPPDATA 'goat2-host'),
  [switch]$NoService, [switch]$AllowUnverified, [switch]$EnableServicePreview, [switch]$SelfCheckShim, [string]$Join = '', [switch]$Yes
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
function Fail([string]$message) { throw "goat2 install: $message" }
# Windows Defender and other scanners briefly open a file just written or run without sharing it; a move or
# replace then fails with access denied (0x80070005), a sharing violation (0x80070020) or a lock violation
# (0x80070021). Those are retried on a short backoff (about 11.5 s in all); anything else fails at once.
function Invoke-LockRetry([scriptblock]$op) {
  $waits = @(50, 100, 200, 400, 800) + @(1000) * 10
  for ($i = 0; ; $i++) {
    try { & $op; return } catch {
      $lock = $false; $e = $_.Exception
      while ($e) { if ($e.HResult -in @(-2147024891, -2147024864, -2147024863)) { $lock = $true }; $e = $e.InnerException }
      if (-not $lock -or $i -ge $waits.Count) { throw }
      Start-Sleep -Milliseconds $waits[$i]
    }
  }
}
# Every piece a Windows server archive must hold, relative to its folder (scripts/release/release-types.ts
# requiredServerArchiveEntries; scripts/release/fetch-server-runtime.test.ts keeps the lists equal). goat2-host.exe finds
# each one beside itself, so the whole archive folder becomes the version folder.
$windowsServerPieces = @('goat2-host.exe', 'goat2.exe', 'goat2-acp-mcp-bridge.exe', 'goat2-screen-cell.exe', 'goat2-pen.exe', 'onnxruntime.dll', 'LICENSE', 'NOTICE', 'runtime-manifest.json', 'release-public-key.pem', 'node/node.exe', 'node/LICENSE', 'engine-helper/package.json', 'engine-helper/dist/main.js', 'engine-helper/node_modules/', 'forge-helper/package.json', 'forge-helper/dist/main.js', 'forge-helper/node_modules/', 'browser-helper/package.json', 'browser-helper/dist/main.js', 'browser-helper/node_modules/', 'hc.exe', 'conpty/conpty.dll', 'conpty/x64/OpenConsole.exe', 'herdr-core/LICENSE', 'herdr-core/THIRD-PARTY-NOTICES/', 'cua-driver.exe', 'cua-cursor-theme.exe', 'cua-driver-uia.exe')
function Test-ServerPiece([string]$dir, [string]$piece) {
  $path = Join-Path $dir ($piece.TrimEnd('/').Replace('/', '\'))
  if ($piece.EndsWith('/')) { return Test-Path -LiteralPath $path -PathType Container }
  return Test-Path -LiteralPath $path -PathType Leaf
}
# Run after installing with a non-ASCII -Prefix: -SelfCheckShim -Prefix <dir> -Version <v>.
# This exercises cmd.exe's actual relative-path resolution and compares the host's version output.
function Test-InstalledShim([string]$dir, [string]$v) {
  if ($v -notmatch '^[A-Za-z0-9_+.-]+$' -or $v -in @('.', '..')) { Fail 'invalid version' }
  $hostExe = Join-Path $dir "versions\$v\goat2-host.exe"
  $cliExe = Join-Path $dir "versions\$v\goat2.exe"
  $hasCli = Test-Path -LiteralPath $cliExe
  foreach ($name in @('goat2-host', 'goat2')) {
    $shim = Join-Path $dir "bin\$name.cmd"
    $exe = if ($name -eq 'goat2' -and $hasCli) { $cliExe } else { $hostExe }
    $probeArg = if ($name -eq 'goat2' -and $hasCli) { '--help' } else { 'version' }
    if (-not (Test-Path -LiteralPath $shim) -or -not (Test-Path -LiteralPath $exe)) { Fail 'shim or version executable is missing' }
    $expected = & $exe $probeArg
    if ($LASTEXITCODE -ne 0) { Fail 'version executable failed' }
    $actual = & $shim $probeArg
    if ($LASTEXITCODE -ne 0 -or (($actual | Out-String) -cne ($expected | Out-String))) { Fail "$name shim did not run the expected executable" }
  }
  Write-Host 'Both shims ran the selected binaries successfully.'
}
if ($SelfCheckShim) { Test-InstalledShim $Prefix $Version; return }
if ($Archive -and $Binary) { Fail 'choose either -Archive or -Binary' }
if ($Channel -notin @('stable', 'nightly')) { Fail "invalid -Channel '$Channel' (expected stable or nightly)" }
if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' -or $Repo.Contains('..')) { Fail "invalid -Repo '$Repo' (expected owner/repo)" }
function Assert-SafeDownloadUrl([string]$url) {
  if ($url -match '^https://') { return }
  if (($env:GOAT2_RELEASE_FEED_BASE_URL -or $env:GOAT2_GITHUB_API_BASE) -and $url -match '^(http://(127\.0\.0\.1|localhost)(:|/)|file://)') { return }
  Fail "unsafe or non-HTTPS download URL: $url"
}
function Assert-SafeAssetName([string]$name) {
  if ($name -notmatch '^[A-Za-z0-9._-]+$' -or $name -in @('.', '..') -or $name.Contains('..')) { Fail "unsafe asset name: $name" }
}
$cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
switch ($cpu) { 'AMD64' { $arch = 'x64' } 'ARM64' { $arch = 'arm64' } default { Fail "unsupported CPU $cpu" } }
$speechServerPieces = @('speech-helper/package.json', 'speech-helper/dist/main.js', 'speech-helper/node_modules/')
if ($arch -eq 'x64') { $windowsServerPieces += $speechServerPieces }
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$versions = Join-Path $Prefix 'versions'
# Folders are made through .NET: -Path treats [ and ] in a user path as wildcards.
[IO.Directory]::CreateDirectory($versions) | Out-Null
$work = Join-Path $versions ('.i-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
[IO.Directory]::CreateDirectory($work) | Out-Null
try {
  if (-not ($Archive -or $Binary)) {
    if ($BaseUrl) {
      $base = $BaseUrl.TrimEnd('/')
      if ($base -match '\.json$') {
        $feedObj = (Invoke-WebRequest -UseBasicParsing -Uri $base).Content | ConvertFrom-Json
        if (-not $feedObj.tag -or -not $feedObj.sha256sumsUrl -or -not $feedObj.archives) { Fail "invalid release feed JSON ($base)" }
        $platformKey = "windows-$arch"
        $entry = $feedObj.archives.$platformKey
        if (-not $entry) { Fail "platform $platformKey is not published in release feed ($base)" }
        $feedVersion = [string]$feedObj.tag
        $asset = [string]$entry.fileName
        $assetUrl = [string]$entry.url
        $sumsUrl = [string]$feedObj.sha256sumsUrl
        if ($feedVersion -notmatch '^[A-Za-z0-9_+.-]+$' -or $feedVersion -in @('.', '..')) { Fail 'invalid version in release feed' }
        Assert-SafeAssetName $asset
        $localFeed = $base -match '^(http://(127\.0\.0\.1|localhost)(:|/)|file://)'
        if ($Version -eq 'latest' -or $Version -eq $feedVersion) {
          $Version = $feedVersion
          if (-not $localFeed) { Assert-SafeDownloadUrl $assetUrl; Assert-SafeDownloadUrl $sumsUrl }
          $Archive = Join-Path $work $asset
          Invoke-WebRequest -UseBasicParsing -Uri $assetUrl -OutFile $Archive
          Invoke-WebRequest -UseBasicParsing -Uri $sumsUrl -OutFile (Join-Path $work 'SHA256SUMS')
        } else {
          if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
          $suffix = "/$feedVersion/SHA256SUMS"
          if (-not $sumsUrl.EndsWith($suffix)) { Fail "release feed ($base) names $feedVersion, not $Version" }
          $dlBase = $sumsUrl.Substring(0, $sumsUrl.Length - $suffix.Length) + "/$Version"
          $asset = "goat2-host-windows-$arch.zip"
          if (-not $localFeed) { Assert-SafeDownloadUrl "$dlBase/$asset"; Assert-SafeDownloadUrl "$dlBase/SHA256SUMS" }
          $Archive = Join-Path $work $asset
          Invoke-WebRequest -UseBasicParsing -Uri "$dlBase/$asset" -OutFile $Archive
          Invoke-WebRequest -UseBasicParsing -Uri "$dlBase/SHA256SUMS" -OutFile (Join-Path $work 'SHA256SUMS')
        }
      } else {
        if ($Version -eq 'latest') { $Version = (Invoke-WebRequest -UseBasicParsing -Uri "$base/latest").Content.Trim() }
        if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
        if ($base.EndsWith('/releases/latest/download')) {
          $dlBase = $base.Substring(0, $base.Length - '/releases/latest/download'.Length) + "/releases/download/$Version"
        } else {
          $dlBase = "$base/$Version"
        }
        $asset = "goat2-host-windows-$arch.zip"
        $Archive = Join-Path $work $asset
        Invoke-WebRequest -UseBasicParsing -Uri "$dlBase/$asset" -OutFile $Archive
        Invoke-WebRequest -UseBasicParsing -Uri "$dlBase/SHA256SUMS" -OutFile (Join-Path $work 'SHA256SUMS')
      }
    } elseif ($Version -eq 'latest') {
      $feedChannel = if ($Channel -eq 'nightly') { 'nightly' } else { 'latest' }
      $feedBase = if ($env:GOAT2_RELEASE_FEED_BASE_URL) { $env:GOAT2_RELEASE_FEED_BASE_URL.TrimEnd('/') } else { "https://raw.githubusercontent.com/$Repo/main/feeds" }
      $feedUrl = "$feedBase/host-$feedChannel.json"
      $feedObj = (Invoke-WebRequest -UseBasicParsing -Uri $feedUrl).Content | ConvertFrom-Json
      if (-not $feedObj.tag -or -not $feedObj.sha256sumsUrl -or -not $feedObj.archives) { Fail "invalid release feed JSON ($feedUrl)" }
      $platformKey = "windows-$arch"
      $entry = $feedObj.archives.$platformKey
      if (-not $entry) { Fail "platform $platformKey is not published in $Channel feed ($feedUrl)" }
      $Version = [string]$feedObj.tag
      $asset = [string]$entry.fileName
      $assetUrl = [string]$entry.url
      $sumsUrl = [string]$feedObj.sha256sumsUrl
      if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version in release feed' }
      Assert-SafeAssetName $asset
      Assert-SafeDownloadUrl $assetUrl
      Assert-SafeDownloadUrl $sumsUrl
      $Archive = Join-Path $work $asset
      Invoke-WebRequest -UseBasicParsing -Uri $assetUrl -OutFile $Archive
      Invoke-WebRequest -UseBasicParsing -Uri $sumsUrl -OutFile (Join-Path $work 'SHA256SUMS')
    } else {
      if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
      $apiBase = if ($env:GOAT2_GITHUB_API_BASE) { $env:GOAT2_GITHUB_API_BASE.TrimEnd('/') } else { 'https://api.github.com' }
      $relObj = (Invoke-WebRequest -UseBasicParsing -Uri "$apiBase/repos/$Repo/releases/tags/$Version").Content | ConvertFrom-Json
      $exact = "goat2-host-windows-$arch.zip"
      $suffix = "-windows-$arch.zip"
      $matched = @($relObj.assets | Where-Object { $_.name -eq $exact -or ($_.name -like "goat2-host*$suffix") })
      $sumsAssets = @($relObj.assets | Where-Object { $_.name -eq 'SHA256SUMS' })
      if ($matched.Count -eq 0) { Fail "platform windows-$arch asset is not published in release $Version" }
      if ($matched.Count -ne 1 -or $sumsAssets.Count -ne 1) { Fail "invalid or ambiguous assets in release $Version" }
      $asset = [string]$matched[0].name
      $assetUrl = [string]$matched[0].browser_download_url
      $sumsUrl = [string]$sumsAssets[0].browser_download_url
      Assert-SafeAssetName $asset
      Assert-SafeDownloadUrl $assetUrl
      Assert-SafeDownloadUrl $sumsUrl
      $Archive = Join-Path $work $asset
      Invoke-WebRequest -UseBasicParsing -Uri $assetUrl -OutFile $Archive
      Invoke-WebRequest -UseBasicParsing -Uri $sumsUrl -OutFile (Join-Path $work 'SHA256SUMS')
    }
  }
  if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
  $file = if ($Archive) { $Archive } else { $Binary }
  $file = (Resolve-Path -LiteralPath $file).Path
  $sums = Join-Path (Split-Path $file -Parent) 'SHA256SUMS'
  if (-not $Sha256 -and (Test-Path -LiteralPath $sums)) {
    $name = [regex]::Escape((Split-Path $file -Leaf))
    $lines = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match "^([0-9a-fA-F]{64})\s+\*?$name\s*$" })
    if ($lines.Count -ne 1) { Fail 'missing or duplicate checksum' }
    $Sha256 = ($lines[0] -split '\s+')[0]
  }
  if (-not $Sha256) {
    if (-not ($Binary -and $AllowUnverified)) { Fail 'SHA256SUMS or -Sha256 is required' }
    Write-Warning 'Installing an unverified binary.'
  } elseif ($Sha256 -notmatch '^[0-9a-fA-F]{64}$' -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $Sha256) { Fail 'checksum mismatch or invalid SHA256' }
  $stage = Join-Path $work 'stage'; [IO.Directory]::CreateDirectory($stage) | Out-Null
  if ($Archive) {
    # Reject traversal, links, alternate data streams (a ':' in a name) and reparse points (attribute 0x400)
    # before extraction; the extraction itself is not a trust boundary.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
      foreach ($entry in $zip.Entries) {
        $name = $entry.FullName.Replace('\','/')
        if ($name.StartsWith('/') -or $name -match '(^|/)\.\.(/|$)' -or $entry.FullName.Contains(':') -or ($entry.ExternalAttributes -band 0x400) -or (($entry.ExternalAttributes -shr 16) -band 61440) -eq 40960) { Fail 'unsafe zip entry' }
      }
    } finally { $zip.Dispose() }
    $unpack = Join-Path $work 'u'; [IO.Compression.ZipFile]::ExtractToDirectory($file, $unpack)
    $found = @(Get-ChildItem -LiteralPath $unpack -Recurse -File -Filter 'goat2-host.exe')
    if ($found.Count -ne 1) { Fail 'archive must contain one goat2-host.exe' }
    $built = $found[0].FullName
    $root = Split-Path $built -Parent
    foreach ($piece in $windowsServerPieces) {
      if (-not (Test-ServerPiece $root $piece)) { Fail "archive lacks $piece; it is not a complete GOAT 2 server archive" }
    }
  } else { $built = $file }
  & $built version | Out-Null
  if ($LASTEXITCODE -ne 0) { Fail 'host binary does not run' }
  if ($Archive) {
    foreach ($binName in @('goat2.exe', 'goat2-acp-mcp-bridge.exe', 'goat2-screen-cell.exe', 'goat2-pen.exe')) {
      $extra = @(Get-ChildItem -LiteralPath $unpack -Recurse -File -Filter $binName)
      if ($extra.Count -gt 1) { Fail "multiple $binName binaries in archive" }
    }
    # The archive folder is the version: helpers, Node, hc and the Pen 2 node sit beside goat2-host.exe, where it looks for them.
    Get-ChildItem -LiteralPath $root -Force | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $stage -Recurse -Force }
    & (Join-Path $stage 'node\node.exe') --version | Out-Null
    if ($LASTEXITCODE -ne 0) { Fail 'the bundled Node (node\node.exe) does not run on this machine' }
  } else { Copy-Item -LiteralPath $built -Destination (Join-Path $stage 'goat2-host.exe') }
  $target = Join-Path $versions $Version
  if (Test-Path -LiteralPath $target) {
    if ($Archive) {
      foreach ($piece in $windowsServerPieces) {
        if (-not (Test-ServerPiece $target $piece)) { Fail "version $Version already exists with different contents; choose a new version" }
      }
      # Compared whole: a changed, missing or extra file anywhere (helper node_modules included) is a different install.
      $stagedFiles = @(Get-ChildItem -LiteralPath $stage -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($stage.Length).TrimStart('\') } | Sort-Object)
      $targetFiles = @(Get-ChildItem -LiteralPath $target -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($target.Length).TrimStart('\') } | Sort-Object)
      if (($stagedFiles -join "`n") -cne ($targetFiles -join "`n")) { Fail "version $Version already exists with different contents; choose a new version" }
      foreach ($rel in $stagedFiles) {
        if ((Get-FileHash -LiteralPath (Join-Path $target $rel) -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath (Join-Path $stage $rel) -Algorithm SHA256).Hash) {
          Fail "version $Version already exists with different contents; choose a new version"
        }
      }
    }
    foreach ($binName in @('goat2-host.exe', 'goat2.exe', 'goat2-acp-mcp-bridge.exe', 'goat2-screen-cell.exe')) {
      $stagedBin = Join-Path $stage $binName
      $existingBin = Join-Path $target $binName
      $hasStaged = Test-Path -LiteralPath $stagedBin
      $hasExisting = Test-Path -LiteralPath $existingBin
      if ($hasStaged -ne $hasExisting) {
        Fail "version $Version already exists with different contents; choose a new version"
      }
      if ($hasStaged -and (Get-FileHash -LiteralPath $existingBin -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $stagedBin -Algorithm SHA256).Hash) {
        Fail "version $Version already exists with different contents; choose a new version"
      }
    }
  } else { Invoke-LockRetry { Move-Item -LiteralPath $stage -Destination $target } }
  $hostExe = Join-Path $target 'goat2-host.exe'
  $hasCliExe = Test-Path -LiteralPath (Join-Path $target 'goat2.exe')
  $bin = Join-Path $Prefix 'bin'; [IO.Directory]::CreateDirectory($bin) | Out-Null
  # Only our marked regular shims may be replaced. Check both slots first so a
  # foreign second launcher cannot leave the first launcher switched on refusal.
  $marker = '@rem GOAT2-HOST INSTALLER SHIM v1'
  function Assert-OwnedShim([string]$path) {
    if (Test-Path -LiteralPath $path) {
      $item = Get-Item -LiteralPath $path -Force
      if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Fail "another launcher is already at $path; it was left unchanged" }
      $first = Get-Content -LiteralPath $path -TotalCount 1
      if ($first -cne $marker) { Fail "another launcher is already at $path; it was left unchanged" }
    }
  }
  foreach ($name in @('goat2-host', 'goat2')) { Assert-OwnedShim (Join-Path $bin "$name.cmd") }
  foreach ($name in @('goat2-host', 'goat2')) {
    $shim = Join-Path $bin "$name.cmd"; $new = Join-Path $bin ('.' + $name + '-' + [Guid]::NewGuid().ToString('N') + '.cmd')
    $targetExeName = if ($name -eq 'goat2' -and $hasCliExe) { 'goat2.exe' } else { 'goat2-host.exe' }
    # The validated version is ASCII, while %~dp0 expands the Unicode prefix at runtime.
    [IO.File]::WriteAllText($new, "$marker`r`n@echo off`r`n`"%~dp0..\versions\$Version\$targetExeName`" %*`r`n", [Text.Encoding]::ASCII)
    try {
      Assert-OwnedShim $shim
      Invoke-LockRetry { if (Test-Path -LiteralPath $shim) { [IO.File]::Replace($new, $shim, [NullString]::Value) } else { [IO.File]::Move($new, $shim) } }
    } finally { if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force } }
  }
  if (Test-Path -LiteralPath (Join-Path $target 'goat2-pen.exe')) {
    $penShim = Join-Path $bin 'goat2-pen.cmd'
    $penOwned = -not (Test-Path -LiteralPath $penShim)
    if (-not $penOwned) {
      $penItem = Get-Item -LiteralPath $penShim -Force
      if (-not $penItem.PSIsContainer -and -not ($penItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        $penOwned = (Get-Content -LiteralPath $penShim -TotalCount 1) -ceq $marker
      }
    }
    if ($penOwned) {
      $new = Join-Path $bin ('.goat2-pen-' + [Guid]::NewGuid().ToString('N') + '.cmd')
      [IO.File]::WriteAllText($new, "$marker`r`n@echo off`r`n`"%~dp0..\versions\$Version\goat2-pen.exe`" %*`r`n", [Text.Encoding]::ASCII)
      try {
        Invoke-LockRetry { if (Test-Path -LiteralPath $penShim) { [IO.File]::Replace($new, $penShim, [NullString]::Value) } else { [IO.File]::Move($new, $penShim) } }
      } finally { if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force } }
    }
  }
  # The user Path is read and written raw: [Environment]::GetEnvironmentVariable expands %VAR% entries and
  # SetEnvironmentVariable writes REG_SZ, which froze every %USERPROFILE%-style entry. A REG_EXPAND_SZ value
  # (the default for a new one) stays REG_EXPAND_SZ and a REG_SZ value stays REG_SZ.
  $envKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
  try {
    $userPath = [string]$envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $pathKind = if ($envKey.GetValueNames() -contains 'Path') { $envKey.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
    if ($pathKind -notin @([Microsoft.Win32.RegistryValueKind]::ExpandString, [Microsoft.Win32.RegistryValueKind]::String)) { Fail "the user Path is not a string value ($pathKind); add $bin to it by hand" }
    if (($userPath -split ';') -notcontains $bin) {
      $envKey.SetValue('Path', (($userPath, $bin | Where-Object { $_ }) -join ';'), $pathKind)
      # Setting and clearing a user variable broadcasts the settings change, so new consoles see the Path.
      [Environment]::SetEnvironmentVariable('GOAT2_INSTALL_PATH_CHANGED', '1', 'User')
      [Environment]::SetEnvironmentVariable('GOAT2_INSTALL_PATH_CHANGED', $null, 'User')
    }
  } finally { $envKey.Close() }
  if (($env:Path -split ';') -notcontains $bin) { $env:Path = ($env:Path, $bin | Where-Object { $_ }) -join ';' }
  Write-Host "Installed $Version at $target; $bin added to user PATH."
  if (-not $NoService) {
    $previousPreview = $env:GOAT2_SERVICE_MUTATE
    try {
      if ($EnableServicePreview) { $env:GOAT2_SERVICE_MUTATE = '1' }
      & $hostExe service install --no-start --data-dir $DataDir
      $code = $LASTEXITCODE
    } finally { $env:GOAT2_SERVICE_MUTATE = $previousPreview }
    if ($code -eq 2) { Write-Host 'Service is not supported on this OS yet or is not enabled in this build.' }
    elseif ($code -ne 0) { Fail "service install failed (exit $code); binary is installed" }
    else {
      # A registration alone must not stop a host. Check its JSON and exit code
      # before asking the service manager to start anything.
      $hostStatusFile = Join-Path $work 'host-status-error.txt'
      $oldErrorPreference = $ErrorActionPreference
      try {
        $ErrorActionPreference = 'Continue'
        $hostStatus = & $hostExe status --data-dir $DataDir 2> $hostStatusFile
        $hostCode = $LASTEXITCODE
      } finally { $ErrorActionPreference = $oldErrorPreference }
      try { $hostState = ($hostStatus | Out-String) | ConvertFrom-Json } catch { Fail 'cannot parse host status; service registered but not started' }
      if (($hostState.running -isnot [bool]) -or
          -not (($hostCode -eq 0 -and $hostState.running) -or ($hostCode -eq 1 -and -not $hostState.running))) {
        Fail 'inconsistent host status; service registered but not started'
      }
      if ($hostState.running) {
        Write-Host 'Service registered but not started because a host is already running for this data directory.'
      } else {
        $previousPreview = $env:GOAT2_SERVICE_MUTATE
        try {
          if ($EnableServicePreview) { $env:GOAT2_SERVICE_MUTATE = '1' }
          & $hostExe service install --data-dir $DataDir
          $startCode = $LASTEXITCODE
        } finally { $env:GOAT2_SERVICE_MUTATE = $previousPreview }
        if ($startCode -ne 0) { Fail 'service start failed; binary is installed' }
        $confirmed = $false
        $deadline = [DateTime]::UtcNow.AddSeconds(20)
        while ([DateTime]::UtcNow -lt $deadline) {
          $serviceStatusFile = Join-Path $work 'service-status-error.txt'
          $oldErrorPreference = $ErrorActionPreference
          try {
            $ErrorActionPreference = 'Continue'
            $status = & $hostExe service status --data-dir $DataDir 2> $serviceStatusFile
            $statusCode = $LASTEXITCODE
          } finally { $ErrorActionPreference = $oldErrorPreference }
          if ($statusCode -eq 0) {
            try { $statusObject = ($status | Out-String) | ConvertFrom-Json } catch { $statusObject = $null }
            if ($statusObject -and $statusObject.running -eq $true -and $statusObject.server.owner -eq 'service') { $confirmed = $true; break }
          }
          Start-Sleep -Seconds 1
        }
        if (-not $confirmed) { Fail 'service did not report a running service-owned host within 20 seconds' }
        Write-Host 'Service status confirms a running service-owned host.'
      }
    }
  } else { Write-Host 'Service installation skipped.' }
  Write-Host "A running host or task is left running. To switch the service to this version later, run goat2-host service install --data-dir `"$DataDir`" (it restarts the service)."
  Write-Host "Manual start: `"$hostExe`" serve --data-dir `"$DataDir`""
  if ($Join) {
    # The Pen 2 node this archive installed beside goat2-host.exe comes first (goat2-host runs that one too), then PATH.
    $bundledPen = Join-Path $target 'goat2-pen.exe'
    if (Test-Path -LiteralPath $bundledPen -PathType Leaf) { $pen = Get-Item -LiteralPath $bundledPen; $penPath = $pen.FullName }
    else {
      $pen = Get-Command goat2-pen.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
      $penPath = if ($pen) { $pen.Source } else { $null }
    }
    $verified = $false
    if ($pen) {
      # A surplus positional identity argument prints usage before opening or creating state.
      # Redirect to a file because native stderr is an error record in Windows PowerShell 5.1.
      $probeFile = Join-Path $work 'pen-probe.txt'
      $oldErrorPreference = $ErrorActionPreference
      try {
        $ErrorActionPreference = 'Continue'
        & $penPath identity --json goat2-installer-probe 2> $probeFile | Out-Null
        $probeCode = $LASTEXITCODE
      } finally { $ErrorActionPreference = $oldErrorPreference }
      $probe = [string](Get-Content -LiteralPath $probeFile -Raw)
      $probe = $probe.Trim()
      $verified = $probeCode -eq 2 -and $probe -ceq 'usage: goat2-pen identity [--json]'
    }
    if ($verified) {
      # The node goat2-host supervises is <data dir>\pen (crates/goat2-host-peer/src/pen.rs pen_node), so join that one.
      Write-Host "Joining with $penPath"
      $oldPenHome = $env:GOAT2_PEN_HOME
      try {
        $env:GOAT2_PEN_HOME = Join-Path $DataDir 'pen'
        & $penPath join $Join
        $joinCode = $LASTEXITCODE
      } finally { $env:GOAT2_PEN_HOME = $oldPenHome }
      if ($joinCode -ne 0) { Fail 'Pen join failed; host is installed' }
    }
    else {
      Write-Host 'Join skipped: verified Pen 2 (goat2-pen) is absent or could not be identified. This machine is not joined.'
      Write-Host 'After installing Pen 2, run: goat2-pen join <code>'
    }
  }
} finally { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
