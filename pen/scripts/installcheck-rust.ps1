# install-rust.ps1 check on Windows (Phase 4a-2) against the relay stand-in serving build-rust.sh output, the Windows twin
# of installcheck-rust.sh: a bare install only installs goat2-pen-rust.exe (stamped, next step named), --join and --login
# are refused before anything is downloaded, --up founds a mesh with every relay (GOAT_PEN_IMPL=rust) and leaves no
# download in TEMP, and a corrupted SHA256SUMS-rust stops the install.
#   pwsh pen/scripts/installcheck-rust.ps1   (needs go, cargo, and bash for the build scripts: Git Bash on Windows)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$here = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent $here
$go = if ($env:GO) { $env:GO } else { 'go' }
$version = '0.0.0-check'
# GOAT 2 AGENTS.md: builds go to a fixed scratch folder, never a random one in TEMP.
$work = if ($env:GOAT2_PEN_CHECK_DIR) { $env:GOAT2_PEN_CHECK_DIR } else { Join-Path $HOME '.cache\goat2\scratch\pen\icrw' }
if (Test-Path -LiteralPath $work) { Remove-Item -Recurse -Force -LiteralPath $work }
New-Item -ItemType Directory -Path $work -Force | Out-Null
$relayProcs = @()
$savedTemp = @{ TMP = $env:TMP; TEMP = $env:TEMP }
$cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($cpu) { 'AMD64' { 'amd64' } 'ARM64' { 'arm64' } default { throw "FAIL: unsupported CPU $cpu" } }

function Fail([string]$msg) { throw "FAIL: $msg" }

function Free-Port {
	$l = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, 0)
	$l.Start()
	$p = $l.LocalEndpoint.Port
	$l.Stop()
	return $p
}

function Start-Relay([int]$port, [string]$public) {
	$psi = New-Object Diagnostics.ProcessStartInfo
	$psi.FileName = Join-Path $work 'relaytest.exe'
	$psi.Arguments = "-addr 127.0.0.1:$port"
	if ($public) { $psi.Arguments += " -public `"$public`"" }
	$psi.UseShellExecute = $false
	$psi.RedirectStandardOutput = $true
	$p = [Diagnostics.Process]::Start($psi)
	$line = $p.StandardOutput.ReadLineAsync()
	if (-not $line.Wait(30000) -or $null -eq $line.Result) {
		if (-not $p.HasExited) { $p.Kill() }
		Fail "relaytest on port $port did not start"
	}
	return $p
}

function Inst([string]$n, [string[]]$rest) {
	$dir = Join-Path $work $n
	New-Item -ItemType Directory -Force -Path (Join-Path $dir 'tmp') | Out-Null
	$env:TMP = Join-Path $dir 'tmp'
	$env:TEMP = $env:TMP
	$env:GOAT2_PEN_HOME = Join-Path $dir '.pen'
	$env:GOAT2_PEN_INSTALL_DIR = Join-Path $dir 'bin'
	$env:GOAT2_PEN_HOSTKEYS = 'none'
	$env:GOAT2_PEN_SSH_DIR = Join-Path $dir 'ssh'
	$script = Invoke-RestMethod -UseBasicParsing "$relay/install-rust.ps1"
	& ([scriptblock]::Create($script)) --no-service @rest
}

function No-Tmp([string]$n, [string]$how) {
	$left = @(Get-ChildItem -Force (Join-Path (Join-Path $work $n) 'tmp'))
	if ($left.Count -gt 0) { Fail "install-rust.ps1 $how left its download behind: $($left.Name -join ', ')" }
}

function Pen([string]$n, [string[]]$rest) {
	$env:GOAT2_PEN_HOME = Join-Path (Join-Path $work $n) '.pen'
	& (Join-Path $work "$n\bin\goat2-pen-rust.exe") @rest
}

try {
	# Git's bash: a bare "bash" may resolve to WSL's launcher in System32.
	$bash = 'bash'
	$git = Get-Command git -ErrorAction SilentlyContinue
	if ($git) {
		$candidate = Join-Path (Split-Path (Split-Path $git.Source)) 'bin\bash.exe'
		if (Test-Path $candidate) { $bash = $candidate }
	}
	$bins = Join-Path $work 'bins'
	New-Item -ItemType Directory -Path $bins | Out-Null
	Push-Location $repo
	try { & $bash scripts/release/build-pen-rust.sh --target host --version $version --out (Join-Path $bins "goat2-pen-rust-windows-$arch.exe").Replace('\', '/') | Out-Null } finally { Pop-Location }
	if ($LASTEXITCODE -ne 0) { Fail 'build-pen-rust.sh' }
	Push-Location $here
	try { & $go build -o (Join-Path $work 'relaytest.exe') ./internal/relaytest/cmd/relaytest } finally { Pop-Location }
	if ($LASTEXITCODE -ne 0) { Fail 'building relaytest' }
	$port = Free-Port
	$port2 = Free-Port
	$relay = "http://127.0.0.1:$port"
	$relay2 = "http://127.0.0.1:$port2"
	$public = Join-Path $work 'public'
	New-Item -ItemType Directory -Path $public | Out-Null
	$env:GOAT2_PEN_PUBLIC = $public -replace '\\', '/'
	$env:GOAT2_PEN_RUST_BINS = $bins -replace '\\', '/'
	$env:GOAT2_PEN_RUST_TARGETS = "windows/$arch"
	& $bash (Join-Path $here 'scripts/build-rust.sh').Replace('\', '/') $version $relay $relay2 | Out-Null
	if ($LASTEXITCODE -ne 0) { Fail 'build-rust.sh' }
	foreach ($v in @('GOAT2_PEN_PUBLIC', 'GOAT2_PEN_RUST_BINS', 'GOAT2_PEN_RUST_TARGETS')) { Remove-Item "Env:$v" }
	$relayProcs += Start-Relay $port $public
	$relayProcs += Start-Relay $port2 ''

	$out = Inst 'z' @() | Out-String
	if ($out -notmatch 'Next: .*GOAT_PEN_IMPL=.rust.*goat2-pen-rust.* up') { Fail "a bare install did not say what to run next: $out" }
	$v = (Pen 'z' @('version') | Out-String).Trim()
	if ($v -ne "pen $version") { Fail "the installed goat2-pen-rust.exe says $v" }
	if (Test-Path (Join-Path $work 'z\.pen\mesh.json')) { Fail 'a bare install founded a mesh' }
	if (Test-Path (Join-Path $work 'z\bin\goat2-pen.exe')) { Fail 'install-rust.ps1 installed a goat2-pen.exe' }
	Write-Output 'ok: a bare install-rust.ps1 installs goat2-pen-rust.exe and founds nothing'

	foreach ($flag in @('--join', '--login')) {
		$refused = $false
		try { Inst 'r' @($flag, 'x') | Out-Null } catch { $refused = "$_" -match 'is not supported yet' }
		if (-not $refused) { Fail "install-rust.ps1 did not refuse $flag" }
		if (Test-Path (Join-Path $work 'r\bin\goat2-pen-rust.exe')) { Fail "install-rust.ps1 $flag installed a binary before refusing" }
	}
	Write-Output 'ok: install-rust.ps1 refuses --join and --login before it downloads anything'

	Inst 'a' @('--name', 'a', '--up') | Out-Null
	No-Tmp 'a' '--up'
	if (-not (Test-Path (Join-Path $work 'a\.pen\mesh.json'))) { Fail 'install-rust.ps1 --up founded no mesh' }
	$relays = Pen 'a' @('relay', 'ls') | Out-String
	foreach ($r in @($relay, $relay2)) {
		if ($relays -notmatch [regex]::Escape($r)) { Fail "a's relays lack $($r): $relays" }
	}
	$dl = (Pen 'a' @('relay', 'download') | Out-String).Trim()
	if ($dl -ne $relay) { Fail "a's download relay is $dl, want $relay" }
	Write-Output 'ok: install-rust.ps1 --up started goat2-pen-rust with both relays and kept the download relay'

	$zero = '0' * 64
	Set-Content -Path (Join-Path $public "dl\$version\SHA256SUMS-rust") -Value @("$zero  goat2-pen-rust-windows-amd64.exe.gz", "$zero  goat2-pen-rust-windows-arm64.exe.gz")
	$refused = $false
	try { Inst 'c' @('--name', 'c') | Out-Null } catch { $refused = "$_" -match 'checksum mismatch' }
	if (-not $refused) { Fail 'install-rust.ps1 accepted a bad checksum' }
	if (Test-Path (Join-Path $work 'c\bin\goat2-pen-rust.exe')) { Fail 'a binary was installed despite the mismatch' }
	Write-Output 'ok: a corrupted SHA256SUMS-rust stops install-rust.ps1 before anything is installed'
} finally {
	$exe = Join-Path $work 'a\bin\goat2-pen-rust.exe'
	if (Test-Path $exe) {
		$env:GOAT2_PEN_HOME = Join-Path $work 'a\.pen'
		try { & $exe down *> $null } catch { Write-Output "goat2-pen-rust down: $_" }
	}
	foreach ($p in $relayProcs) { if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() } }
	foreach ($v in @('GOAT2_PEN_HOME', 'GOAT2_PEN_INSTALL_DIR', 'GOAT2_PEN_HOSTKEYS', 'GOAT2_PEN_SSH_DIR')) { Remove-Item "Env:$v" -ErrorAction SilentlyContinue }
	$env:TMP = $savedTemp.TMP
	$env:TEMP = $savedTemp.TEMP
	Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
