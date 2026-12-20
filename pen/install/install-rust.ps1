# Rust pen installer for Windows (Phase 4a-2, docs/design/devlog/2026-12-19-pen-rust-phase4a-2-packaging.md): downloads
# goat2-pen-rust.exe for this machine from the relay and verifies it against SHA256SUMS-rust, as install.ps1 does for Go
# goat2-pen.exe. Opt-in: Go goat2-pen stays the default, and the two never share an executable or a folder.
#   & ([scriptblock]::Create((irm <relay>/install-rust.ps1)))                 (install only; prints what to run next)
#   & ([scriptblock]::Create((irm <relay>/install-rust.ps1))) --up            (then start a new mesh here, GOAT_PEN_IMPL=rust)
# --join and --login are refused: goat2-pen-rust joins and signs in only with its daemon running, and starting one on a
# fresh home founds a mesh, so use install.ps1 (Go) for those until goat2-pen-rust starts its daemon itself.
# --name N names this machine for --up. The node uses every relay in GOAT2_PEN_RELAYS; one or more --relay URL replace
# that list. pen downloads from GOAT2_PEN_RELAY.
# goat2-pen-rust.exe (goat2-dev-pen-rust.exe) goes to %LOCALAPPDATA%\Programs\goat2-pen-rust (goat2-dev-pen-rust)
# (GOAT2_PEN_INSTALL_DIR overrides it and then leaves PATH alone, as GOAT2_PEN_NO_MODIFY_PATH=1 does).
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# The one-liner runs this as a script block in the user's own PowerShell, where exit would close it:
# errors throw and the end returns.
function Fail([string]$msg) { throw "install-rust.ps1: $msg" }

$PenRelay = if ($env:GOAT2_PEN_RELAY) { $env:GOAT2_PEN_RELAY } else { '__PEN_RELAY__' }
$PenRelays = if ($env:GOAT2_PEN_RELAYS) { $env:GOAT2_PEN_RELAYS } else { '__PEN_RELAYS__' }
$Version = if ($env:GOAT2_PEN_VERSION) { $env:GOAT2_PEN_VERSION } else { '__PEN_VERSION__' }
# goat2-pen-rust, or goat2-dev-pen-rust for a GOAT 2 (Dev) build: the two never share an executable or a folder.
$Bin = '__PEN_BIN__'
$Up = $false; $Name = ''; $NoService = $false; $Relays = @()

for ($i = 0; $i -lt $args.Count; $i++) {
	$a = [string]$args[$i]
	$needsValue = @('--name', '--relay') -contains $a
	if ($needsValue -and $i + 1 -ge $args.Count) { Fail "$a needs a value" }
	switch ($a) {
		{ $_ -in @('--join', '--login') } { Fail "$a is not supported yet: $Bin joins and signs in only with its daemon running, and starting one on a fresh home founds a new mesh. Use install.ps1 (Go goat2-pen) to join or sign in." }
		'--name' { $i++; $Name = [string]$args[$i] }
		'--no-service' { $NoService = $true }
		'--relay' { $i++; $Relays += [string]$args[$i] }
		'--up' { $Up = $true }
		default { Fail "unknown argument $a" }
	}
}
if ($Relays.Count -gt 0) { $PenRelays = $Relays -join ' ' }
$relayFlags = @()
foreach ($r in ($PenRelays -split '\s+' | Where-Object { $_ })) { $relayFlags += @('--relay', $r) }

$cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
switch ($cpu) {
	'AMD64' { $arch = 'amd64' }
	'ARM64' { $arch = 'arm64' }
	default { Fail "unsupported CPU $cpu" }
}

# Windows PowerShell 5.1 may still default to TLS 1.0.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$file = "$Bin-windows-$arch.exe.gz"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("$Bin-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
	Invoke-WebRequest -UseBasicParsing -Uri "$PenRelay/dl/$Version/$file" -OutFile (Join-Path $tmp $file)
	# The Rust archives have a checksum file of their own, so the Go SHA256SUMS (and check-public.ts) stay as they are.
	Invoke-WebRequest -UseBasicParsing -Uri "$PenRelay/dl/$Version/SHA256SUMS-rust" -OutFile (Join-Path $tmp 'SHA256SUMS-rust')
	# The one line ending in " <archive>", compared as text, as install-rust.sh reads it.
	$suffix = " $file"
	$lines = @([IO.File]::ReadAllText((Join-Path $tmp 'SHA256SUMS-rust')).Split([char]10) |
		Where-Object { $_.Length -gt $suffix.Length -and $_.EndsWith($suffix, [StringComparison]::Ordinal) })
	$want = if ($lines.Count -eq 1) { $lines[0].Substring(0, $lines[0].IndexOf(' ')) } else { '' }
	$got = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $file)).Hash
	if (-not $want -or $want -ne $got) { Fail "checksum mismatch for $file" }

	$dir = if ($env:GOAT2_PEN_INSTALL_DIR) { $env:GOAT2_PEN_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA ("Programs\" + $Bin) }
	New-Item -ItemType Directory -Force -Path $dir | Out-Null
	$new = Join-Path $dir "$Bin.exe.new"
	$in = [IO.File]::OpenRead((Join-Path $tmp $file))
	try {
		$gz = New-Object IO.Compression.GZipStream($in, [IO.Compression.CompressionMode]::Decompress)
		$out = [IO.File]::Create($new)
		try { $gz.CopyTo($out) } finally { $out.Dispose(); $gz.Dispose() }
	} finally { $in.Dispose() }
	$pen = Join-Path $dir "$Bin.exe"
	# A running goat2-pen.exe cannot be overwritten, but it can be renamed; the old copy goes once it exits.
	if (Test-Path $pen) { Move-Item -Force $pen (Join-Path $dir ("$Bin.exe.old-" + [Guid]::NewGuid().ToString('N'))) }
	Move-Item $new $pen
	Get-ChildItem $dir -Filter "$Bin.exe.old-*" | Remove-Item -ErrorAction SilentlyContinue
} finally {
	Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
# Nothing below may run pen while the download is still there (install.sh removes it the same way).
if (Test-Path -LiteralPath $tmp) { Fail "could not remove its download $tmp; pen is installed but was not started" }
Write-Output "installed $pen ($Version)"

$cmd = $Bin
if (-not $env:GOAT2_PEN_INSTALL_DIR -and $env:GOAT2_PEN_NO_MODIFY_PATH -ne '1') {
	# The user Path is read and written raw, as scripts/install-goat2-server.ps1 does (#5569): [Environment]::GetEnvironmentVariable
	# expands %VAR% entries and SetEnvironmentVariable writes REG_SZ, which froze every %USERPROFILE%-style entry. A
	# REG_EXPAND_SZ value (the default for a new one) stays REG_EXPAND_SZ and a REG_SZ value stays REG_SZ. The entries are
	# an array even when there is one, so the folder is never glued onto it.
	$envKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
	try {
		$userPath = [string]$envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
		$pathKind = if ($envKey.GetValueNames() -contains 'Path') { $envKey.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
		if ($pathKind -notin @([Microsoft.Win32.RegistryValueKind]::ExpandString, [Microsoft.Win32.RegistryValueKind]::String)) { Fail "the user Path is not a string value ($pathKind); add $dir to it by hand" }
		$parts = @($userPath -split ';' | Where-Object { $_ })
		if ($parts -notcontains $dir) {
			$envKey.SetValue('Path', (($parts + $dir) -join ';'), $pathKind)
			# Removing a user variable broadcasts the settings change (WM_SETTINGCHANGE "Environment") even when there is
			# no such variable, so new terminals see the Path; a fresh name changes no variable the user has. [NullString]::Value,
			# not $null: PowerShell passes $null to a .NET string as "", which PowerShell 7 stores as an empty variable.
			[Environment]::SetEnvironmentVariable('GOAT2_PEN_PATH_CHANGED_' + [Guid]::NewGuid().ToString('N'), [NullString]::Value, 'User')
			Write-Output "added $dir to your PATH (new terminals see it)"
		}
	} finally { $envKey.Close() }
	if (($env:Path -split ';') -notcontains $dir) { $env:Path = "$env:Path;$dir" }
} else {
	$cmd = $pen
}

& $pen relay download $PenRelay | Out-Null
if ($LASTEXITCODE -ne 0) { Fail "pen relay download $PenRelay failed" }

$extra = @()
if ($Name) { $extra += @('--name', $Name) }
if ($NoService) { $extra += '--no-service' }
# The person chose the Rust node: up runs it with the opt-in that lets it install its logon task (or replace a Go one).
if ($Up) {
	$previousImpl = $env:GOAT_PEN_IMPL
	$env:GOAT_PEN_IMPL = 'rust'
	try { & $pen up @relayFlags @extra } finally { $env:GOAT_PEN_IMPL = $previousImpl }
	if ($LASTEXITCODE -ne 0) { Fail "$Bin up failed (exit $LASTEXITCODE)" }
	return
}
Write-Output "Next: `$env:GOAT_PEN_IMPL='rust'; $cmd up $($relayFlags -join ' ') (start a new mesh on this machine). To join a mesh or sign in, use install.ps1 (Go goat2-pen)."
