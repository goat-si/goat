//! The two Windows installers, run end to end under Windows PowerShell 5.1 (the in-box powershell.exe):
//! scripts/install-goat2-server.ps1, which SSH Add Machine uploads to a Windows host, and the Pen 2 installer
//! pen/install/install.ps1. One fixture console program, compiled by Add-Type, stands in for goat2-host.exe,
//! goat2.exe, goat2-pen.exe and node.exe by its file name. The user registry the installers write
//! (HKCU\Environment) is redirected to a scratch key for the run (RegOverridePredefKey), so no case reads or changes
//! this machine's own Path, and powershell.exe starts with a cleared environment (AGENTS.md self-hosting isolation).

use std::path::Path;

const HARNESS: &str = r##"param([string]$Case, [string]$Work, [string]$Repo, [string]$Pieces, [string]$JoinCommand)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# HKEY_CURRENT_USER is (HKEY)(LONG)0x80000001; RegOverridePredefKey maps it to another key for this process only.
Add-Type -Namespace Goat2Test -Name Registry -MemberDefinition '[DllImport("advapi32.dll")] public static extern int RegOverridePredefKey(IntPtr key, IntPtr newKey);'
$hkcu = [IntPtr](-2147483647)
# One console program stands in for every executable the installers run, chosen by its file name. goat2-pen.exe
# answers the identity probe as the real one does (usage on stderr, exit 2) unless GOAT2_FAKE_PEN names an impostor
# (another usage line, the usage on stdout, or exit 0). Every call is logged to GOAT2_FAKE_LOG with the GOAT2_PEN_HOME
# it saw.
$fixture = Join-Path $Work 'fixture.exe'
Add-Type -OutputAssembly $fixture -OutputType ConsoleApplication -TypeDefinition @'
using System;
using System.IO;
public static class Fixture {
  public static int Main(string[] args) {
    string self = Path.GetFileName(System.Reflection.Assembly.GetEntryAssembly().Location).ToLowerInvariant();
    string log = Environment.GetEnvironmentVariable("GOAT2_FAKE_LOG");
    if (!String.IsNullOrEmpty(log)) {
      File.AppendAllText(log, self + "\t" + String.Join(" ", args) + "\t" + Environment.GetEnvironmentVariable("GOAT2_PEN_HOME") + "\n");
    }
    string first = args.Length > 0 ? args[0] : "";
    if (self == "goat2-host.exe") {
      if (args.Length == 1 && first == "version") { Console.Out.Write("{\"version\":\"test\"}\n"); return 0; }
      Console.Error.Write("goat2-host: unknown argument " + first + "\n");
      return 2;
    }
    if (self == "goat2.exe") { if (first == "--help") { Console.Out.Write("goat2 help\n"); return 0; } return 2; }
    if (self == "node.exe") { if (first == "--version") { Console.Out.Write("v0.0.0\n"); return 0; } return 1; }
    if (self == "goat2-pen.exe") {
      if (args.Length == 3 && first == "identity" && args[1] == "--json") {
        string mode = Environment.GetEnvironmentVariable("GOAT2_FAKE_PEN") ?? "";
        string usage = mode == "other-usage" ? "usage: goat2-pen join <code>\n" : "usage: goat2-pen identity [--json]\n";
        if (mode == "stdout-usage") { Console.Out.Write(usage); } else { Console.Error.Write(usage); }
        return mode == "exit-0" ? 0 : 2;
      }
      return first == "join" || first == "relay" ? 0 : 1;
    }
    return 1;
  }
}
'@
$env:GOAT2_FAKE_LOG = Join-Path $Work 'calls.log'
$serverInstaller = Join-Path $Repo 'scripts\install-goat2-server.ps1'

function New-Tool([string]$to) {
  [IO.Directory]::CreateDirectory((Split-Path $to)) | Out-Null
  Copy-Item -LiteralPath $fixture -Destination $to
}

# Runs $body with HKCU redirected to a new scratch key whose Environment\Path starts as $seed of $kind ($null: an
# Environment key without a Path value), then prints the Path the body left as "<label> PATH_KIND=" and
# "<label> PATH_RAW=", and every user variable it left as "<label> ENV_NAMES=".
function Invoke-ScratchUser([string]$label, $seed, [string]$kind, [scriptblock]$body) {
  $scratchName = 'Software\goat2-installer-test-' + [Guid]::NewGuid().ToString('N')
  # Volatile keys: a run that is killed before its finally leaves nothing after the next sign-out.
  $volatile = [Microsoft.Win32.RegistryOptions]::Volatile
  $check = [Microsoft.Win32.RegistryKeyPermissionCheck]::Default
  $scratch = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($scratchName, $check, $volatile)
  try {
    $envKey = $scratch.CreateSubKey('Environment', $check, $volatile)
    if ($null -ne $seed) { $envKey.SetValue('Path', $seed, [Microsoft.Win32.RegistryValueKind]$kind) }
    $envKey.Close()
    if ([Goat2Test.Registry]::RegOverridePredefKey($hkcu, $scratch.Handle.DangerousGetHandle()) -ne 0) { throw 'RegOverridePredefKey failed' }
    try { & $body } finally { [Goat2Test.Registry]::RegOverridePredefKey($hkcu, [IntPtr]::Zero) | Out-Null }
    $envKey = $scratch.OpenSubKey('Environment')
    "$label ENV_NAMES=$((@($envKey.GetValueNames()) | Sort-Object) -join ',')"
    if ($envKey -and $envKey.GetValueNames() -contains 'Path') {
      "$label PATH_KIND=$($envKey.GetValueKind('Path'))"
      "$label PATH_RAW=$($envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames))"
    } else { "$label PATH_KIND=none" }
    if ($envKey) { $envKey.Close() }
  } finally {
    $scratch.Close()
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($scratchName)
  }
}

function Show-Shims([string]$label, [string]$shimPrefix) {
  foreach ($shimName in @('goat2-host', 'goat2')) {
    $shim = Join-Path $shimPrefix "bin\$shimName.cmd"
    if (Test-Path -LiteralPath $shim) { "$label $shimName.cmd=$((Get-Content -LiteralPath $shim)[2])" } else { "$label $shimName.cmd=absent" }
  }
}

function Show-Calls([string]$label) {
  if (Test-Path -LiteralPath $env:GOAT2_FAKE_LOG) {
    Get-Content -LiteralPath $env:GOAT2_FAKE_LOG | ForEach-Object { "$label CALL=$_" }
    Remove-Item -LiteralPath $env:GOAT2_FAKE_LOG
  }
}

switch ($Case) {
  'server-join' {
    # A complete server archive (every piece update::required_entries_here names); its executables are the fixture.
    $archiveRoot = Join-Path $Work 'archive\goat2-host-windows'
    foreach ($piece in ($Pieces -split '\|')) {
      $piecePath = Join-Path $archiveRoot $piece.TrimEnd('/').Replace('/', '\')
      if ($piece.EndsWith('/')) { $piecePath = Join-Path $piecePath 'NOTICE' }
      if ($piece -in @('goat2-host.exe', 'goat2.exe', 'goat2-pen.exe')) { New-Tool $piecePath }
      else { [IO.Directory]::CreateDirectory((Split-Path $piecePath)) | Out-Null; [IO.File]::WriteAllText($piecePath, "$piece`n") }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = Join-Path $Work 'archive\goat2-host-windows.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($archiveRoot, $archive)
    $archiveSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash
    foreach ($mode in @('genuine', 'other-usage', 'exit-0', 'stdout-usage')) {
      $env:GOAT2_FAKE_PEN = $mode
      $installPrefix = Join-Path $Work "$mode\prefix"
      $installData = Join-Path $Work "$mode\data"
      Invoke-ScratchUser $mode '%USERPROFILE%\goat2-test-a;C:\goat2-test-b' 'ExpandString' {
        & $serverInstaller -Archive $archive -Sha256 $archiveSha -Version 'test-1' -Prefix $installPrefix -DataDir $installData -NoService -Join 'test-join-code' *>&1 | ForEach-Object { "$mode OUT=$_" }
      }
      Show-Shims $mode $installPrefix
      Show-Calls $mode
    }
    & $serverInstaller -SelfCheckShim -Prefix (Join-Path $Work 'genuine\prefix') -Version 'test-1' *>&1 | ForEach-Object { "selfcheck OUT=$_" }
  }
  'pen-join-command' {
    # The command goat2-host runs over SSH to join an installed, healthy Windows host (pen_join_command, passed as
    # its -EncodedCommand), against the layout the installer leaves under %LOCALAPPDATA%\goat2-host.
    $layout = Join-Path $env:LOCALAPPDATA 'goat2-host'
    New-Tool (Join-Path $layout 'versions\1.0.0\goat2-host.exe')
    New-Tool (Join-Path $layout 'versions\1.0.0\goat2-pen.exe')
    [IO.Directory]::CreateDirectory((Join-Path $layout 'bin')) | Out-Null
    [IO.File]::WriteAllText((Join-Path $layout 'bin\goat2-host.cmd'), "@rem GOAT2-HOST INSTALLER SHIM v1`r`n@echo off`r`n`"%~dp0..\versions\1.0.0\goat2-host.exe`" %*`r`n", [Text.Encoding]::ASCII)
    $windowsPowerShell = Join-Path $PSHOME 'powershell.exe'
    foreach ($mode in @('genuine', 'other-usage', 'exit-0', 'stdout-usage')) {
      $env:GOAT2_FAKE_PEN = $mode
      $ErrorActionPreference = 'Continue'
      & $windowsPowerShell -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand $JoinCommand 2>&1 | ForEach-Object { "$mode OUT=$_" }
      "$mode EXIT=$LASTEXITCODE"
      $ErrorActionPreference = 'Stop'
      Show-Calls $mode
    }
  }
  'server-binary' {
    $hostBinary = Join-Path $Work 'host\goat2-host.exe'
    New-Tool $hostBinary
    $installPrefix = Join-Path $Work 'prefix'
    $shimDir = Join-Path $installPrefix 'bin'
    [IO.Directory]::CreateDirectory($shimDir) | Out-Null
    $goat2Shim = Join-Path $shimDir 'goat2.cmd'
    # The goat2 launcher an earlier full install left for its own goat2.exe.
    [IO.File]::WriteAllText($goat2Shim, "@rem GOAT2-HOST INSTALLER SHIM v1`r`n@echo off`r`n`"%~dp0..\versions\test-0\goat2.exe`" %*`r`n", [Text.Encoding]::ASCII)
    Invoke-ScratchUser 'binary' 'C:\goat2-test-c' 'String' {
      & $serverInstaller -Binary $hostBinary -AllowUnverified -Version 'test-2' -Prefix $installPrefix -DataDir (Join-Path $Work 'data') -NoService *>&1 | ForEach-Object { "binary OUT=$_" }
    }
    Show-Shims 'binary' $installPrefix
    & (Join-Path $shimDir 'goat2-host.cmd') version | ForEach-Object { "binary HOST_VERSION=$_" }
    "binary HOST_EXIT=$LASTEXITCODE"
    & $serverInstaller -SelfCheckShim -Prefix $installPrefix -Version 'test-2' *>&1 | ForEach-Object { "binary SELFCHECK=$_" }
    # A goat2.cmd the installer did not write is never changed.
    $foreign = "@echo off`r`necho another goat2`r`n"
    [IO.File]::WriteAllText($goat2Shim, $foreign, [Text.Encoding]::ASCII)
    try {
      Invoke-ScratchUser 'foreign' 'C:\goat2-test-c' 'String' {
        & $serverInstaller -Binary $hostBinary -AllowUnverified -Version 'test-3' -Prefix $installPrefix -DataDir (Join-Path $Work 'data') -NoService *>&1 | ForEach-Object { "foreign OUT=$_" }
      }
    } catch { "foreign ERROR=$($_.Exception.Message)" }
    "foreign UNCHANGED=$([IO.File]::ReadAllText($goat2Shim) -ceq $foreign)"
  }
  'pen-path' {
    $cpuName = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $penArch = if ($cpuName -eq 'ARM64') { 'arm64' } else { 'amd64' }
    # The relay stand-in, served as file:// URLs: the fixture as goat2-pen-rust.exe, gzipped, and its SHA256SUMS line.
    $fixturePen = Join-Path $Work 'pen-build\goat2-pen-rust.exe'
    New-Tool $fixturePen
    $relayDl = Join-Path $Work 'relay\dl\0.0.0-test'
    [IO.Directory]::CreateDirectory($relayDl) | Out-Null
    $gzName = "goat2-pen-rust-windows-$penArch.exe.gz"
    $plain = [IO.File]::OpenRead($fixturePen)
    $packed = [IO.File]::Create((Join-Path $relayDl $gzName))
    $gzip = New-Object IO.Compression.GZipStream($packed, [IO.Compression.CompressionMode]::Compress)
    try { $plain.CopyTo($gzip) } finally { $gzip.Dispose(); $packed.Dispose(); $plain.Dispose() }
    $gzSha = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $relayDl $gzName)).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $relayDl 'SHA256SUMS'), "$gzSha  $gzName`n")
    $env:GOAT2_PEN_RELAY = ([Uri](Join-Path $Work 'relay')).AbsoluteUri
    $env:GOAT2_PEN_RELAYS = $env:GOAT2_PEN_RELAY
    $env:GOAT2_PEN_VERSION = '0.0.0-test'
    $env:GOAT2_PEN_HOME = Join-Path $Work 'pen-home'
    # The script pen/scripts/build.sh publishes, run as its one-liner runs it: a script block.
    $penInstaller = [IO.File]::ReadAllText((Join-Path $Repo 'pen\install\install.ps1'))
    Invoke-ScratchUser 'expand' '%USERPROFILE%\goat2-test-a;C:\goat2-test-b' 'ExpandString' {
      foreach ($penRun in 1, 2) { & ([scriptblock]::Create($penInstaller)) *>&1 | ForEach-Object { "expand OUT=$_" } }
    }
    Invoke-ScratchUser 'string' 'C:\goat2-test-c' 'String' {
      & ([scriptblock]::Create($penInstaller)) *>&1 | ForEach-Object { "string OUT=$_" }
    }
    Invoke-ScratchUser 'none' $null '' {
      & ([scriptblock]::Create($penInstaller)) *>&1 | ForEach-Object { "none OUT=$_" }
    }
    $penHashes = @('goat2-pen.exe', 'goat2-pen-rust.exe' | ForEach-Object { (Get-FileHash (Join-Path $Work "local\Programs\goat2-pen\$_")).Hash })
    "command IS_A_COPY=$($penHashes[0] -eq $penHashes[1])"
  }
  default { throw "unknown case $Case" }
}"##;

/// What one harness case printed, and the scratch folder it ran in.
struct Run {
    work: tempfile::TempDir,
    out: String,
}

impl Run {
    fn assert_has(&self, line: &str) {
        assert!(
            self.out.lines().any(|l| l.trim_end() == line),
            "missing {line:?} in:\n{}",
            self.out
        );
    }

    fn path(&self, rel: &str) -> String {
        self.work.path().join(rel).display().to_string()
    }
}

fn run(case: &str) -> Run {
    run_in(tempfile::tempdir().unwrap(), case, None)
}

fn run_in(work: tempfile::TempDir, case: &str, join_command: Option<&str>) -> Run {
    let script = work.path().join("harness.ps1");
    // Windows PowerShell 5.1 reads a script without a byte order mark in the ANSI code page.
    std::fs::write(&script, format!("\u{feff}{HARNESS}")).unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap();
    let pieces = crate::update::required_entries_here()
        .expect("server archive pieces for this machine")
        .join("|");
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let system32 = Path::new(&system_root).join("System32");
    let powershell_dir = system32.join(r"WindowsPowerShell\v1.0");
    let mut cmd = std::process::Command::new(powershell_dir.join("powershell.exe"));
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script)
    .arg("-Case")
    .arg(case)
    .arg("-Work")
    .arg(work.path())
    .arg("-Repo")
    .arg(repo)
    .arg("-Pieces")
    .arg(pieces)
    .env_clear()
    .env("SystemRoot", &system_root)
    .env("windir", &system_root)
    // Without SystemDrive Windows writes its shell caches under a literal %SystemDrive% folder in the cwd.
    .env(
        "SystemDrive",
        std::env::var_os("SystemDrive").expect("SystemDrive"),
    )
    .env("ComSpec", system32.join("cmd.exe"))
    .env(
        "PATH",
        std::env::join_paths([system32.clone(), powershell_dir]).unwrap(),
    )
    // Without PATHEXT PowerShell opens an .exe like a document and does not wait for it.
    .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
    .env("TEMP", work.path())
    .env("TMP", work.path())
    .env("USERPROFILE", work.path())
    .env("LOCALAPPDATA", work.path().join("local"))
    .env("APPDATA", work.path().join("roaming"));
    for name in ["PROCESSOR_ARCHITECTURE", "PROCESSOR_ARCHITEW6432"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    if let Some(join_command) = join_command {
        cmd.arg("-JoinCommand").arg(join_command);
    }
    let output = cmd.output().unwrap();
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "harness case {case} failed ({:?}):\n{out}",
        output.status
    );
    Run { work, out }
}

/// #5567: Windows PowerShell 5.1 wraps a native program's stderr in an error record, and the `2> file` redirect the
/// installer used wrote that record formatted ("goat2-pen.exe : usage: ... NativeCommandError"), so a fresh install
/// with -Join never verified the goat2-pen.exe its archive carries and skipped the join. The genuine Pen 2 node joins
/// the data dir's node; a binary with another usage line or exit code is probed but never sees the join code. The
/// installer keeps the user Path REG_EXPAND_SZ with its %VAR% entries, and a full archive gets both launchers.
#[test]
fn a_fresh_install_with_a_join_code_joins_the_bundled_pen_under_windows_powershell() {
    let run = run("server-join");
    let prefix = run.path(r"genuine\prefix");
    run.assert_has(&format!(
        r"genuine OUT=Joining with {prefix}\versions\test-1\goat2-pen.exe"
    ));
    run.assert_has(&format!(
        "genuine CALL=goat2-pen.exe\tjoin test-join-code\t{}",
        run.path(r"genuine\data\pen")
    ));
    for impostor in ["other-usage", "exit-0", "stdout-usage"] {
        run.assert_has(&format!(
            "{impostor} CALL=goat2-pen.exe\tidentity --json goat2-installer-probe"
        ));
        run.assert_has(&format!(
            "{impostor} OUT=Join skipped: verified Pen 2 (goat2-pen) is absent or could not be identified. This machine is not joined."
        ));
        let join = format!("{impostor} CALL=goat2-pen.exe\tjoin ");
        assert!(
            !run.out.lines().any(|l| l.starts_with(&join)),
            "{impostor} received the join code:\n{}",
            run.out
        );
    }
    run.assert_has(r#"genuine goat2-host.cmd="%~dp0..\versions\test-1\goat2-host.exe" %*"#);
    run.assert_has(r#"genuine goat2.cmd="%~dp0..\versions\test-1\goat2.exe" %*"#);
    run.assert_has("genuine PATH_KIND=ExpandString");
    run.assert_has(&format!(
        r"genuine PATH_RAW=%USERPROFILE%\goat2-test-a;C:\goat2-test-b;{prefix}\bin"
    ));
    // The settings-change broadcast leaves no user variable behind.
    run.assert_has("genuine ENV_NAMES=Path");
    run.assert_has("selfcheck OUT=Both shims ran the selected binaries successfully.");
}

/// #5567, the other Windows join path: on an installed, healthy host goat2-host runs pen_join_command over SSH, which
/// probes the goat2-pen.exe beside the host the same way. Only the genuine node gets the join code; a binary with
/// another usage line, exit 0, or the usage line on stdout instead of stderr is refused.
#[test]
fn the_ssh_join_command_joins_only_a_verified_pen() {
    let work = tempfile::tempdir().unwrap();
    let data = work.path().join("data");
    let cmd = super::pen_join_command("test-join-code", data.to_str().unwrap()).unwrap();
    let encoded = cmd.rsplit(' ').next().unwrap().to_owned();
    let run = run_in(work, "pen-join-command", Some(&encoded));
    run.assert_has("genuine EXIT=0");
    run.assert_has(&format!(
        "genuine CALL=goat2-pen.exe\tjoin test-join-code\t{}",
        data.join("pen").display()
    ));
    for impostor in ["other-usage", "exit-0", "stdout-usage"] {
        run.assert_has(&format!(
            "{impostor} CALL=goat2-pen.exe\tidentity --json goat2-installer-probe"
        ));
        run.assert_has(&format!(
            "{impostor} OUT=goat2-pen binary could not be verified"
        ));
        run.assert_has(&format!("{impostor} EXIT=1"));
        let join = format!("{impostor} CALL=goat2-pen.exe\tjoin ");
        assert!(
            !run.out.lines().any(|l| l.starts_with(&join)),
            "{impostor} received the join code:\n{}",
            run.out
        );
    }
}

/// #5546: goat2-host.exe answers none of the goat2 CLI's commands, so the installer writes goat2.cmd only for a
/// version that has goat2.exe. A -Binary install (goat2-host.exe alone) gets a working goat2-host launcher and
/// removes the goat2 launcher an earlier install left; a goat2.cmd the installer did not write stays as it was.
#[test]
fn a_host_only_install_has_no_goat2_launcher() {
    // An update holds the prefix until the installer has its files ready, and a while longer.
    let work = tempfile::tempdir().unwrap();
    let prefix = work.path().join("prefix");
    std::fs::create_dir_all(prefix.join("versions")).unwrap();
    let wait = std::time::Duration::from_millis(1500);
    let held = crate::update::activation::lock_prefix_within(&prefix, wait).unwrap();
    let update = std::thread::spawn(move || {
        let is_ready = || {
            let folders = std::fs::read_dir(prefix.join("versions")).unwrap();
            let mut staged = folders.map(|f| f.unwrap().path().join("stage/goat2-host.exe"));
            staged.any(|exe| exe.exists())
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !is_ready() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(wait);
        let has_waited = is_ready() && !prefix.join("bin/goat2-host.cmd").exists();
        drop(held);
        has_waited
    });
    let run = run_in(work, "server-binary", None);
    assert!(
        update.join().unwrap(),
        "the installer went on beside an update"
    );
    run.assert_has(r#"binary goat2-host.cmd="%~dp0..\versions\test-2\goat2-host.exe" %*"#);
    run.assert_has("binary goat2.cmd=absent");
    run.assert_has(
        "binary OUT=No goat2 command: version test-2 has no goat2.exe (the goat2 CLI comes with a GOAT 2 server archive).",
    );
    run.assert_has(r#"binary HOST_VERSION={"version":"test"}"#);
    run.assert_has("binary HOST_EXIT=0");
    run.assert_has(
        "binary SELFCHECK=The goat2-host shim ran the selected binary successfully; version test-2 has no goat2.exe and no goat2 shim.",
    );
    run.assert_has("binary PATH_KIND=String");
    run.assert_has(&format!(
        r"binary PATH_RAW=C:\goat2-test-c;{}",
        run.path(r"prefix\bin")
    ));
    run.assert_has(&format!(
        "foreign ERROR=goat2 install: another launcher is already at {}; it was left unchanged",
        run.path(r"prefix\bin\goat2.cmd")
    ));
    run.assert_has("foreign UNCHANGED=True");
}

/// #5569: pen/install/install.ps1 read the user Path through [Environment]::GetEnvironmentVariable, which expands
/// %VAR% entries, and wrote it back with SetEnvironmentVariable as REG_SZ; a Path of one entry even had the folder
/// glued onto that entry (C:\aC:\...\goat2-pen). It adds its folder to the raw value once and keeps the value's
/// kind: REG_EXPAND_SZ stays REG_EXPAND_SZ, REG_SZ stays REG_SZ, and a new value is REG_EXPAND_SZ.
#[test]
fn the_pen_installer_keeps_the_user_path_unexpanded() {
    let run = run("pen-path");
    let dir = run.path(r"local\Programs\goat2-pen");
    run.assert_has(&format!(
        "expand OUT=added {dir} to your PATH (new terminals see it)"
    ));
    run.assert_has("expand PATH_KIND=ExpandString");
    run.assert_has(&format!(
        r"expand PATH_RAW=%USERPROFILE%\goat2-test-a;C:\goat2-test-b;{dir}"
    ));
    run.assert_has("string PATH_KIND=String");
    run.assert_has(&format!(r"string PATH_RAW=C:\goat2-test-c;{dir}"));
    run.assert_has("none PATH_KIND=ExpandString");
    run.assert_has(&format!("none PATH_RAW={dir}"));
    run.assert_has("command IS_A_COPY=True");
    for label in ["expand", "string", "none"] {
        run.assert_has(&format!("{label} ENV_NAMES=Path"));
    }
}
