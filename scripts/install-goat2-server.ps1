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
# A strict caller's Set-StrictMode would turn the checks for a missing property (feed tag, host status running) into
# PropertyNotFoundStrict; this scope only (docs/design/windows-landmine-audit.md strictmode-missing-property).
Set-StrictMode -Off
function Fail([string]$message) { throw "goat2 install: $message" }
# Windows PowerShell 5.1 passes a native argument holding a space as "value", so goat2-host.exe reads 'C:\a b\' as
# C:\a b" (docs/design/windows-landmine-audit.md backslash-quote-ends-span): -DataDir goes without trailing separators
# unless only a drive or device prefix (C:, \\?\C:) would stay. goat2-host's SSH commands trim the same way.
$trimmedDataDir = $DataDir.TrimEnd('\', '/')
if ($trimmedDataDir -and $trimmedDataDir -notmatch ':$') { $DataDir = $trimmedDataDir }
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
$windowsServerPieces = @('goat2-host.exe', 'goat2.exe', 'goat2-acp-mcp-bridge.exe', 'goat2-screen-cell.exe', 'goat2-pen.exe', 'onnxruntime.dll', 'LICENSE', 'NOTICE', 'runtime-manifest.json', 'release-public-key.pem', 'hc.exe', 'conpty/conpty.dll', 'conpty/x64/OpenConsole.exe', 'herdr-core/LICENSE', 'herdr-core/THIRD-PARTY-NOTICES/', 'cua-driver.exe', 'cua-cursor-theme.exe', 'cua-driver-uia.exe')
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
  # A version without goat2.exe has no goat2 launcher (#5546): goat2-host.exe answers none of the goat2 CLI's commands.
  if (-not $hasCli -and (Test-Path -LiteralPath (Join-Path $dir 'bin\goat2.cmd'))) { Fail "a goat2 shim exists, but version $v has no goat2.exe" }
  $names = if ($hasCli) { @('goat2-host', 'goat2') } else { @('goat2-host') }
  foreach ($name in $names) {
    $shim = Join-Path $dir "bin\$name.cmd"
    $exe = if ($name -eq 'goat2') { $cliExe } else { $hostExe }
    $probeArg = if ($name -eq 'goat2') { '--help' } else { 'version' }
    if (-not (Test-Path -LiteralPath $shim) -or -not (Test-Path -LiteralPath $exe)) { Fail 'shim or version executable is missing' }
    $expected = & $exe $probeArg
    if ($LASTEXITCODE -ne 0) { Fail 'version executable failed' }
    $actual = & $shim $probeArg
    if ($LASTEXITCODE -ne 0 -or (($actual | Out-String) -cne ($expected | Out-String))) { Fail "$name shim did not run the expected executable" }
  }
  if ($hasCli) { Write-Host 'Both shims ran the selected binaries successfully.' }
  else { Write-Host "The goat2-host shim ran the selected binary successfully; version $v has no goat2.exe and no goat2 shim." }
}
if ($SelfCheckShim) { Test-InstalledShim $Prefix $Version; return }
if ($Archive -and $Binary) { Fail 'choose either -Archive or -Binary' }
if ($Channel -notin @('stable', 'nightly')) { Fail "invalid -Channel '$Channel' (expected stable or nightly)" }
if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' -or $Repo.Contains('..')) { Fail "invalid -Repo '$Repo' (expected owner/repo)" }
function Assert-SafeAssetName([string]$name) {
  if ($name -notmatch '^[A-Za-z0-9._-]+$' -or $name -in @('.', '..') -or $name.Contains('..')) { Fail "unsafe asset name: $name" }
}
# Ed25519 release keys this installer trusts (raw 32-byte public keys, base64), so a SHA256SUMS is believed only when one
# of them signed it (issue #4762). The first is apps/desktop/resources/release-public-key.pem, the key the release signs
# with and goat2-host compiles in (crates/goat2-host-service/src/update/signature.rs EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS);
# a new key is added here beside it before releases are signed with it. scripts/release/install-script-trust.test.ts
# keeps the first equal to that file.
$releaseEd25519Keys = @('FLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=')
# RFC 8032 Ed25519 verification in plain PowerShell (System.Numerics.BigInteger and SHA-512): Windows PowerShell 5.1 has
# no Ed25519 of its own, and Add-Type may be blocked where this runs.
Add-Type -AssemblyName System.Numerics -ErrorAction SilentlyContinue
$edBI = [Numerics.BigInteger]
$edP = $edBI::Subtract($edBI::Pow(2, 255), 19)
$edL = $edBI::Add($edBI::Pow(2, 252), $edBI::Parse('27742317777372353535851937790883648493'))
$edD = $edBI::Parse('37095705934669439343138083508754565189542113879843219016388785533085940283555')
$edD2 = $edBI::Remainder($edBI::Multiply($edD, 2), $edP)
$edI = $edBI::Parse('19681161376707505956807079304988542015446066515923890162744021073123829784752')
$edBx = $edBI::Parse('15112221349535400772501151409588531511454012693041857206046113283949847762202')
$edBy = $edBI::Parse('46316835694926478169428394003475163141307993866256225615783033603165251855960')
function EdMod($x) { $r = [Numerics.BigInteger]::Remainder($x, $edP); if ($r.Sign -lt 0) { $r = [Numerics.BigInteger]::Add($r, $edP) }; return $r }
function EdMul($a, $b) { return EdMod ([Numerics.BigInteger]::Multiply($a, $b)) }
function EdFromLE([byte[]]$bytes) { $buf = New-Object byte[] ($bytes.Length + 1); [Array]::Copy($bytes, $buf, $bytes.Length); return New-Object Numerics.BigInteger (,$buf) }
function EdAdd($P1, $P2) {
  $a = EdMul (EdMod ([Numerics.BigInteger]::Subtract($P1[1], $P1[0]))) (EdMod ([Numerics.BigInteger]::Subtract($P2[1], $P2[0])))
  $b = EdMul ([Numerics.BigInteger]::Add($P1[1], $P1[0])) ([Numerics.BigInteger]::Add($P2[1], $P2[0]))
  $c = EdMul (EdMul $P1[3] $edD2) $P2[3]
  $d = EdMul ([Numerics.BigInteger]::Multiply($P1[2], 2)) $P2[2]
  $e = EdMod ([Numerics.BigInteger]::Subtract($b, $a)); $f = EdMod ([Numerics.BigInteger]::Subtract($d, $c))
  $g = EdMod ([Numerics.BigInteger]::Add($d, $c)); $h = EdMod ([Numerics.BigInteger]::Add($b, $a))
  return ,@((EdMul $e $f), (EdMul $g $h), (EdMul $f $g), (EdMul $e $h))
}
function EdScalarMul($point, $k) {
  $q = @([Numerics.BigInteger]::Zero, [Numerics.BigInteger]::One, [Numerics.BigInteger]::One, [Numerics.BigInteger]::Zero)
  while ($k.Sign -gt 0) {
    if (-not $k.IsEven) { $q = EdAdd $q $point }
    $point = EdAdd $point $point
    $k = [Numerics.BigInteger]::Divide($k, 2)
  }
  return ,$q
}
# A point from its 32-byte encoding, or $null when it is not a canonical point on the curve.
function EdDecode([byte[]]$enc) {
  $bytes = [byte[]]$enc.Clone(); $sign = ($bytes[31] -shr 7) -band 1; $bytes[31] = $bytes[31] -band 0x7f
  $y = EdFromLE $bytes
  if ($y.CompareTo($edP) -ge 0) { return $null }
  $y2 = EdMul $y $y
  $u = EdMod ([Numerics.BigInteger]::Subtract($y2, 1)); $v = EdMod ([Numerics.BigInteger]::Add((EdMul $edD $y2), 1))
  $v3 = EdMul (EdMul $v $v) $v; $v7 = EdMul (EdMul $v3 $v3) $v
  $exp = [Numerics.BigInteger]::Divide([Numerics.BigInteger]::Subtract($edP, 5), 8)
  $x = EdMul (EdMul $u $v3) ([Numerics.BigInteger]::ModPow((EdMul $u $v7), $exp, $edP))
  $vx2 = EdMul $v (EdMul $x $x)
  if (-not $vx2.Equals($u)) {
    if ($vx2.Equals((EdMod ([Numerics.BigInteger]::Negate($u))))) { $x = EdMul $x $edI } else { return $null }
  }
  if ($x.IsZero -and $sign -eq 1) { return $null }
  if ([int]$(if ($x.IsEven) { 0 } else { 1 }) -ne $sign) { $x = EdMod ([Numerics.BigInteger]::Subtract($edP, $x)) }
  return ,@($x, $y, [Numerics.BigInteger]::One, (EdMul $x $y))
}
function Test-Ed25519Signature([byte[]]$Message, [byte[]]$Signature, [byte[]]$PublicKey) {
  if ($null -eq $Message) { $Message = [byte[]]@() }
  if ($null -eq $Signature -or $null -eq $PublicKey -or $Signature.Length -ne 64 -or $PublicKey.Length -ne 32) { return $false }
  $rBytes = [byte[]]$Signature[0..31]; $sBytes = [byte[]]$Signature[32..63]
  $s = EdFromLE $sBytes
  if ($s.CompareTo($edL) -ge 0) { return $false }
  $A = EdDecode $PublicKey; $R = EdDecode $rBytes
  if ($null -eq $A -or $null -eq $R) { return $false }
  $sha = [Security.Cryptography.SHA512]::Create()
  try { $hash = $sha.ComputeHash([byte[]]($rBytes + $PublicKey + $Message)) } finally { $sha.Dispose() }
  $k = [Numerics.BigInteger]::Remainder((EdFromLE $hash), $edL)
  $B = @($edBx, $edBy, [Numerics.BigInteger]::One, (EdMul $edBx $edBy))
  $left = EdScalarMul $B $s
  $right = EdAdd $R (EdScalarMul $A $k)
  $sameX = (EdMod ([Numerics.BigInteger]::Subtract((EdMul $left[0] $right[2]), (EdMul $right[0] $left[2])))).IsZero
  $sameY = (EdMod ([Numerics.BigInteger]::Subtract((EdMul $left[1] $right[2]), (EdMul $right[1] $left[2])))).IsZero
  return ($sameX -and $sameY)
}
# Refuses a SHA256SUMS no trusted release key signed: its SHA256SUMS.sig is the base64 Ed25519 signature of its exact bytes.
function Assert-SignedSums([string]$sumsPath, [string]$sigPath) {
  if (-not (Test-Path -LiteralPath $sigPath -PathType Leaf)) { Fail 'SHA256SUMS.sig is missing: the release checksums are not signed' }
  try { $signature = [Convert]::FromBase64String(([IO.File]::ReadAllText($sigPath)).Trim()) } catch { Fail 'SHA256SUMS.sig is not a valid signature' }
  $message = [IO.File]::ReadAllBytes($sumsPath)
  foreach ($key in $releaseEd25519Keys) {
    if (Test-Ed25519Signature $message $signature ([Convert]::FromBase64String($key))) { return }
  }
  Fail 'SHA256SUMS signature verification failed: these checksums were not signed by a GOAT 2 release key'
}
# This machine, as the host updater counts it (crates/goat2-host-service/src/update/release_source.rs is_local).
function Test-LocalHost([string]$hostName) {
  $name = $hostName.Trim('[', ']').TrimEnd('.').ToLowerInvariant()
  if ($name -eq 'localhost' -or $name.EndsWith('.localhost')) { return $true }
  $ip = $null
  if (-not [Net.IPAddress]::TryParse($name, [ref]$ip)) { return $false }
  if ($ip.IsIPv4MappedToIPv6) { $ip = $ip.MapToIPv4() }
  return [Net.IPAddress]::IsLoopback($ip) -or $ip.Equals([Net.IPAddress]::Any) -or $ip.Equals([Net.IPAddress]::IPv6Any)
}
# What a release source at $origin may lead to, a feed entry or a redirect (release_source.rs target_allowed): from a
# remote origin only https to a host that is not this machine; from a local mirror also this machine over http. file://
# only for the installer's own tests (GOAT2_RELEASE_FEED_BASE_URL or GOAT2_GITHUB_API_BASE set), and only to file://.
function Test-AllowedTarget([Uri]$origin, [Uri]$target) {
  if (-not $target.IsAbsoluteUri -or $target.UserInfo) { return $false }
  if ($target.Scheme -eq 'file' -or $origin.Scheme -eq 'file') {
    return ($target.Scheme -eq 'file' -and $origin.Scheme -eq 'file' -and [bool]($env:GOAT2_RELEASE_FEED_BASE_URL -or $env:GOAT2_GITHUB_API_BASE))
  }
  if (-not $target.Host) { return $false }
  if (Test-LocalHost $origin.DnsSafeHost) { return $target.Scheme -eq 'https' -or ($target.Scheme -eq 'http' -and (Test-LocalHost $target.DnsSafeHost)) }
  return $target.Scheme -eq 'https' -and -not (Test-LocalHost $target.DnsSafeHost)
}
function Assert-SafeDownloadUrl([string]$url, [string]$origin = $url) {
  $parsed = $null; $from = $null
  if (-not [Uri]::TryCreate($url, [UriKind]::Absolute, [ref]$parsed) -or -not [Uri]::TryCreate($origin, [UriKind]::Absolute, [ref]$from) -or -not (Test-AllowedTarget $from $parsed)) {
    Fail "unsafe or non-HTTPS download URL: $url"
  }
}
# Downloads $url to $outFile, following at most 3 redirects by hand and checking each one against $origin first, so a
# release URL can never lead to plain http or to a service on this machine.
function Invoke-ReleaseDownload([string]$url, [string]$outFile, [string]$origin = $url) {
  Assert-SafeDownloadUrl $origin
  Assert-SafeDownloadUrl $url $origin
  $from = [Uri]$origin; $current = [Uri]$url
  for ($hop = 0; $hop -lt 4; $hop++) {
    if ($current.Scheme -eq 'file') { Copy-Item -LiteralPath $current.LocalPath -Destination $outFile; return }
    $request = [Net.WebRequest]::Create($current)
    $request.AllowAutoRedirect = $false
    # GitHub (api.github.com in particular) refuses a request without one.
    if ($request -is [Net.HttpWebRequest]) { $request.UserAgent = 'goat2-installer' }
    try { $response = $request.GetResponse() } catch [Net.WebException] {
      $response = $_.Exception.Response
      if ($null -eq $response) { Fail "download of $current failed: $($_.Exception.Message)" }
    }
    try {
      $code = [int]$response.StatusCode
      if ($code -ge 300 -and $code -lt 400) {
        $location = $response.Headers['Location']
        if (-not $location) { Fail "download of $current redirected without a target" }
        $next = [Uri]::new($current, $location)
        if (-not (Test-AllowedTarget $from $next)) { Fail "download of $current redirected to a URL that is not https on another host: $next" }
        $current = $next
        continue
      }
      if ($code -lt 200 -or $code -ge 300) { Fail "download of $current answered HTTP $code" }
      $body = $response.GetResponseStream(); $file = [IO.File]::Create($outFile)
      try { $body.CopyTo($file) } finally { $file.Dispose(); $body.Dispose() }
      return
    } finally { $response.Close() }
  }
  Fail "too many redirects downloading $url"
}
function Get-ReleaseText([string]$url, [string]$origin = $url) {
  $path = Join-Path $work ('.dl-' + [Guid]::NewGuid().ToString('N'))
  Invoke-ReleaseDownload $url $path $origin
  try { return [IO.File]::ReadAllText($path) } finally { Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue }
}
$cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
switch ($cpu) { 'AMD64' { $arch = 'x64' } 'ARM64' { $arch = 'arm64' } default { Fail "unsupported CPU $cpu" } }
$speechServerPieces = @('speech-engine/contract.json', 'speech-engine/transcribe.dll')
if ($arch -eq 'x64') { $windowsServerPieces += $speechServerPieces }
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
function Enter-PrefixLock {
  $until = [DateTime]::UtcNow.AddSeconds(60)
  while ($true) {
    $file = [IO.File]::Open((Join-Path $Prefix 'update.lock'), 'OpenOrCreate', 'ReadWrite', 'ReadWrite, Delete')
    try { $file.Lock(0, [long]::MaxValue); return $file } catch { $file.Dispose() }
    if ([DateTime]::UtcNow -gt $until) { Fail 'another update is running; try again when it ends' }
    Start-Sleep -Milliseconds 200
  }
}
$versions = Join-Path $Prefix 'versions'
# Folders are made through .NET: -Path treats [ and ] in a user path as wildcards.
[IO.Directory]::CreateDirectory($versions) | Out-Null
$work = Join-Path $versions ('.i-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
[IO.Directory]::CreateDirectory($work) | Out-Null
$prefixLock = $null
try {
  if (-not ($Archive -or $Binary)) {
    if ($BaseUrl) {
      $base = $BaseUrl.TrimEnd('/')
      Assert-SafeDownloadUrl $base
      if ($base -match '\.json$') {
        $feedObj = (Get-ReleaseText $base) | ConvertFrom-Json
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
        if ($Version -eq 'latest' -or $Version -eq $feedVersion) {
          $Version = $feedVersion
          $Archive = Join-Path $work $asset
          Invoke-ReleaseDownload $assetUrl $Archive $base
          Invoke-ReleaseDownload $sumsUrl (Join-Path $work 'SHA256SUMS') $base
          Invoke-ReleaseDownload "$sumsUrl.sig" (Join-Path $work 'SHA256SUMS.sig') $base
        } else {
          if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
          $suffix = "/$feedVersion/SHA256SUMS"
          if (-not $sumsUrl.EndsWith($suffix)) { Fail "release feed ($base) names $feedVersion, not $Version" }
          $dlBase = $sumsUrl.Substring(0, $sumsUrl.Length - $suffix.Length) + "/$Version"
          $asset = "goat2-host-windows-$arch.zip"
          $Archive = Join-Path $work $asset
          Invoke-ReleaseDownload "$dlBase/$asset" $Archive $base
          Invoke-ReleaseDownload "$dlBase/SHA256SUMS" (Join-Path $work 'SHA256SUMS') $base
          Invoke-ReleaseDownload "$dlBase/SHA256SUMS.sig" (Join-Path $work 'SHA256SUMS.sig') $base
        }
      } else {
        if ($Version -eq 'latest') { $Version = (Get-ReleaseText "$base/latest").Trim() }
        if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
        if ($base.EndsWith('/releases/latest/download')) {
          $dlBase = $base.Substring(0, $base.Length - '/releases/latest/download'.Length) + "/releases/download/$Version"
        } else {
          $dlBase = "$base/$Version"
        }
        $asset = "goat2-host-windows-$arch.zip"
        $Archive = Join-Path $work $asset
        Invoke-ReleaseDownload "$dlBase/$asset" $Archive $base
        Invoke-ReleaseDownload "$dlBase/SHA256SUMS" (Join-Path $work 'SHA256SUMS') $base
        Invoke-ReleaseDownload "$dlBase/SHA256SUMS.sig" (Join-Path $work 'SHA256SUMS.sig') $base
      }
    } elseif ($Version -eq 'latest') {
      $feedChannel = if ($Channel -eq 'nightly') { 'nightly' } else { 'latest' }
      $feedBase = if ($env:GOAT2_RELEASE_FEED_BASE_URL) { $env:GOAT2_RELEASE_FEED_BASE_URL.TrimEnd('/') } else { "https://raw.githubusercontent.com/$Repo/main/feeds" }
      $feedUrl = "$feedBase/host-$feedChannel.json"
      $feedObj = (Get-ReleaseText $feedUrl) | ConvertFrom-Json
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
      $Archive = Join-Path $work $asset
      Invoke-ReleaseDownload $assetUrl $Archive $feedUrl
      Invoke-ReleaseDownload $sumsUrl (Join-Path $work 'SHA256SUMS') $feedUrl
      Invoke-ReleaseDownload "$sumsUrl.sig" (Join-Path $work 'SHA256SUMS.sig') $feedUrl
    } else {
      if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
      $apiBase = if ($env:GOAT2_GITHUB_API_BASE) { $env:GOAT2_GITHUB_API_BASE.TrimEnd('/') } else { 'https://api.github.com' }
      $apiUrl = "$apiBase/repos/$Repo/releases/tags/$Version"
      $relObj = (Get-ReleaseText $apiUrl) | ConvertFrom-Json
      $exact = "goat2-host-windows-$arch.zip"
      $suffix = "-windows-$arch.zip"
      $matched = @($relObj.assets | Where-Object { $_.name -eq $exact -or ($_.name -like "goat2-host*$suffix") })
      $sumsAssets = @($relObj.assets | Where-Object { $_.name -eq 'SHA256SUMS' })
      $sigAssets = @($relObj.assets | Where-Object { $_.name -eq 'SHA256SUMS.sig' })
      if ($matched.Count -eq 0) { Fail "platform windows-$arch asset is not published in release $Version" }
      if ($matched.Count -ne 1 -or $sumsAssets.Count -ne 1) { Fail "invalid or ambiguous assets in release $Version" }
      if ($sigAssets.Count -ne 1) { Fail "release $Version has no signed checksums (SHA256SUMS.sig)" }
      $asset = [string]$matched[0].name
      Assert-SafeAssetName $asset
      $Archive = Join-Path $work $asset
      Invoke-ReleaseDownload ([string]$matched[0].browser_download_url) $Archive $apiUrl
      Invoke-ReleaseDownload ([string]$sumsAssets[0].browser_download_url) (Join-Path $work 'SHA256SUMS') $apiUrl
      Invoke-ReleaseDownload ([string]$sigAssets[0].browser_download_url) (Join-Path $work 'SHA256SUMS.sig') $apiUrl
    }
  }
  if ($Version -notmatch '^[A-Za-z0-9_+.-]+$' -or $Version -in @('.', '..')) { Fail 'invalid version' }
  $file = if ($Archive) { $Archive } else { $Binary }
  $file = (Resolve-Path -LiteralPath $file).Path
  $sums = Join-Path (Split-Path $file -Parent) 'SHA256SUMS'
  if (-not $Sha256 -and (Test-Path -LiteralPath $sums)) {
    # A checksum read from SHA256SUMS counts only once a GOAT 2 release key signed that SHA256SUMS. An explicit -Sha256
    # is the caller's own trust decision (goat2-host's SSH install passes the hash of the archive it verified and sent).
    Assert-SignedSums $sums "$sums.sig"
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
    foreach ($binName in @('goat2.exe', 'goat2-acp-mcp-bridge.exe', 'aside-acp.exe', 'goat2-screen-cell.exe', 'goat2-pen.exe', 'goat2-pen-rust.exe')) {
      $extra = @(Get-ChildItem -LiteralPath $unpack -Recurse -File -Filter $binName)
      if ($extra.Count -gt 1) { Fail "multiple $binName binaries in archive" }
    }
    # The archive folder is the version: hc and the Pen 2 node sit beside goat2-host.exe, where it looks for them.
    Get-ChildItem -LiteralPath $root -Force | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $stage -Recurse -Force }
  } else { Copy-Item -LiteralPath $built -Destination (Join-Path $stage 'goat2-host.exe') }
  # An update removes old versions that nothing names, so this waits for it and keeps the next one out until the launchers
  # name this version (crates/goat2-host-service/src/update/activation.rs).
  $prefixLock = Enter-PrefixLock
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
  # goat2.cmd runs goat2.exe only: goat2-host.exe answers none of the goat2 CLI's commands (#5546). A version without
  # goat2.exe (-Binary installs goat2-host.exe alone) gets no goat2 launcher, and the one this installer wrote goes.
  $shimNames = if ($hasCliExe) { @('goat2-host', 'goat2') } else { @('goat2-host') }
  foreach ($name in $shimNames) {
    $shim = Join-Path $bin "$name.cmd"; $new = Join-Path $bin ('.' + $name + '-' + [Guid]::NewGuid().ToString('N') + '.cmd')
    # The validated version is ASCII, while %~dp0 expands the Unicode prefix at runtime.
    [IO.File]::WriteAllText($new, "$marker`r`n@echo off`r`n`"%~dp0..\versions\$Version\$name.exe`" %*`r`n", [Text.Encoding]::ASCII)
    try {
      Assert-OwnedShim $shim
      Invoke-LockRetry { if (Test-Path -LiteralPath $shim) { [IO.File]::Replace($new, $shim, [NullString]::Value) } else { [IO.File]::Move($new, $shim) } }
    } finally { if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force } }
  }
  if (-not $hasCliExe) {
    $cliShim = Join-Path $bin 'goat2.cmd'
    if (Test-Path -LiteralPath $cliShim) {
      Assert-OwnedShim $cliShim
      Invoke-LockRetry { [IO.File]::Delete($cliShim) }
    }
    Write-Host "No goat2 command: version $Version has no goat2.exe (the goat2 CLI comes with a GOAT 2 server archive)."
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
  # The service command below takes the same lock.
  $prefixLock.Dispose()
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
      # Removing a user variable broadcasts the settings change (WM_SETTINGCHANGE "Environment") even when there is no
      # such variable, so new consoles see the Path; a fresh name changes no variable the user has. [NullString]::Value,
      # not $null: PowerShell passes $null to a .NET string as "", which PowerShell 7 stores as an empty variable.
      [Environment]::SetEnvironmentVariable('GOAT2_INSTALL_PATH_CHANGED_' + [Guid]::NewGuid().ToString('N'), [NullString]::Value, 'User')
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
      # A surplus positional identity argument prints usage on stderr before opening or creating state. Windows
      # PowerShell 5.1 turns each native stderr line into an error record, and a 2> file redirect writes that record
      # formatted ("goat2-pen.exe : usage: ... NativeCommandError", #5567), so both streams are captured here and only
      # the error records (stderr) are read back as their lines, as pen_join_command does
      # (crates/goat2-host-service/src/ssh/host_prepare_windows.rs). Under Stop the first stderr line would throw.
      $oldErrorPreference = $ErrorActionPreference
      $oldNativePreference = $PSNativeCommandUseErrorActionPreference
      try {
        $ErrorActionPreference = 'Continue'
        # PowerShell 7.3+: with a caller's $PSNativeCommandUseErrorActionPreference on, the probe's exit 2 adds an error
        # record of its own, and the genuine usage line would no longer match.
        $PSNativeCommandUseErrorActionPreference = $false
        $probeOutput = @(& $penPath identity --json goat2-installer-probe 2>&1)
        $probeCode = $LASTEXITCODE
      } finally { $ErrorActionPreference = $oldErrorPreference; $PSNativeCommandUseErrorActionPreference = $oldNativePreference }
      $probe = (($probeOutput | Where-Object { $_ -is [Management.Automation.ErrorRecord] } | ForEach-Object { "$_" }) -join "`n").Trim()
      $verified = $probeCode -eq 2 -and $probe -ceq 'usage: goat2-pen identity [--json]'
    }
    if ($verified) {
      # The node goat2-host supervises is <data dir>\pen (crates/goat2-host-peer/src/pen.rs pen_node), so join that one.
      Write-Host "Joining with $penPath"
      $oldPenHome = $env:GOAT2_PEN_HOME
      $oldPenSshDir = $env:GOAT2_PEN_SSH_DIR
      try {
        $env:GOAT2_PEN_HOME = Join-Path $DataDir 'pen'
        # join starts the node's daemon. An older goat2-pen (one on PATH) writes ~\.ssh\goat2-pen whatever its folder is,
        # so a node outside ~\.goat2 (also not reached through a link) gets an ssh folder of its own, as goat2-host gives it.
        $resolveFolder = {
          param($Path)
          for ($hop = 0; $hop -lt 16; $hop++) {
            $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
            if (-not $item -or -not $item.Target) { break }
            $linkTarget = @($item.Target)[0]
            if (-not [IO.Path]::IsPathRooted($linkTarget)) { $linkTarget = Join-Path (Split-Path -Parent $Path) $linkTarget }
            $Path = $linkTarget
          }
          [IO.Path]::GetFullPath($Path).TrimEnd('\')
        }
        if ((& $resolveFolder $DataDir) -ine (& $resolveFolder (Join-Path $env:USERPROFILE '.goat2'))) {
          $env:GOAT2_PEN_SSH_DIR = Join-Path $env:GOAT2_PEN_HOME 'ssh'
        }
        & $penPath join $Join
        $joinCode = $LASTEXITCODE
      } finally { $env:GOAT2_PEN_HOME = $oldPenHome; $env:GOAT2_PEN_SSH_DIR = $oldPenSshDir }
      if ($joinCode -ne 0) { Fail 'Pen join failed; host is installed' }
    }
    else {
      Write-Host 'Join skipped: verified Pen 2 (goat2-pen) is absent or could not be identified. This machine is not joined.'
      Write-Host 'After installing Pen 2, run: goat2-pen join <code>'
    }
  }
} finally {
  if ($prefixLock) { $prefixLock.Dispose() }
  Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
