//! Native Windows (OpenSSH) targets of [super::prepare_host_with_config], GOAT 1 parity with
//! packages/ssh/src/runtimeWindows.ts:84-136 @ 916b5ccc1b2: a host whose sh cannot start is asked again through
//! PowerShell, and a host that answers as native Windows is prepared with PowerShell only. Git Bash is not needed
//! (v1 apps/server/src/cloud/sshRuntimeGitBash.ts looked for it): scripts/install-goat2-server.ps1 installs.
//!
//! Windows OpenSSH hands the remote command to its DefaultShell (cmd.exe unless the machine set PowerShell or Git
//! Bash), so every command here is "powershell.exe ... -EncodedCommand <base64 of the UTF-16LE script>": base64
//! holds nothing any of those shells interprets, and no value is quoted for them. Values inside a script are
//! PowerShell single-quoted ([ps_quote]). The installer is uploaded with the transport's scp to a folder in the
//! user's home: scp resolves a relative remote path there, on Windows as on POSIX.

use std::time::Duration;

use base64::Engine as _;
use uuid::Uuid;

use super::{
    ArtifactKind, DEFAULT_INSTALL_SCRIPT, MAX_VERSION_BYTES, PROVIDER_CLIS, ProbeInfo,
    SshExecOutput, SshHostPrepareConfig, SshTransport, ValidatedRequest, command_output_text,
    exec_on, format_exec_failure, probe_fields, probe_info,
};

/// Embedded copy of scripts/install-goat2-server.ps1, the native Windows installer.
pub const DEFAULT_WINDOWS_INSTALL_SCRIPT: &str =
    include_str!("../../../../scripts/install-goat2-server.ps1");

const POWERSHELL: &str =
    "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";

/// cmd.exe refuses a command line over 8191 characters; a command stays well inside it (v1
/// runtimeWindowsScripts.ts:49-62 keeps 7000).
const MAX_COMMAND_CHARS: usize = 8000;

/// v1 runtimeWindows.ts:78: the installer and GOAT need .NET calls a constrained PowerShell denies.
const CONSTRAINED: &str = "PowerShell on this Windows host runs in Constrained Language Mode; GOAT needs Full Language mode for this account.";

/// Refuses every language mode but FullLanguage, and names Constrained Language Mode only when PowerShell reported it. A
/// probe answer without a mode is a failed probe, not a restriction of the host (goat2-releases#3).
fn check_language_mode(reported: Option<&str>) -> Result<(), String> {
    match reported {
        Some("FullLanguage") => Ok(()),
        Some("ConstrainedLanguage") => Err(CONSTRAINED.into()),
        Some(mode @ ("RestrictedLanguage" | "NoLanguage")) => Err(format!(
            "PowerShell on this Windows host runs in {mode} mode; GOAT needs Full Language mode for this account."
        )),
        _ => Err("GOAT could not read the PowerShell language mode of this Windows host: its probe gave an unexpected answer. Try again.".into()),
    }
}

/// Every script starts here: no progress records (Windows PowerShell writes them to stderr as CLIXML when its
/// output is a pipe) and UTF-8 output without a byte order mark where the console allows it (a BOM would precede
/// the first line; [super::exec_on] drops one anyway).
const PROLOGUE: &str = "$ProgressPreference='SilentlyContinue'\ntry{[Console]::OutputEncoding=New-Object System.Text.UTF8Encoding $false}catch{}\n";

/// Sets $p (the install prefix of install-goat2-server.ps1), $b (the goat2-host.exe its marked shim names, else
/// goat2-host.exe on PATH, else empty) and $why (why a shim that is there was not used, else empty). The exe runs
/// directly: through the .cmd shim cmd.exe would split an & in an argument such as C:\Users\R&D (#4763). A shim
/// without the installer marker or with another command is reported, never bypassed for PATH.
///
/// Scripts embed this and [FIND_PEN] and share their variables ($p, $s, $b, $why, $l, $launcher, $x, $c, $pen, $g): a
/// script must not keep a value of its own in one of them across the lookup.
const FIND_HOST: &str = r#"$p=Join-Path $env:LOCALAPPDATA 'goat2-host'
$s=Join-Path $p 'bin\goat2-host.cmd';$b='';$why=''
if(Test-Path -LiteralPath $s -PathType Leaf){$l=@(Get-Content -LiteralPath $s);$launcher=$null;if($l.Count -ge 3 -and $l[0] -ceq '@rem GOAT2-HOST INSTALLER SHIM v1'){$launcher=[regex]::Match($l[2],'^"%~dp0\.\.\\versions\\([A-Za-z0-9_+.-]+)\\goat2-host\.exe" %\*$')}
if($launcher -and $launcher.Success -and $launcher.Groups[1].Value -notin @('.','..')){$x=Join-Path $p ('versions\'+$launcher.Groups[1].Value+'\goat2-host.exe');if(Test-Path -LiteralPath $x -PathType Leaf){$b=$x}else{$why="$s names a missing $x"}}else{$why="$s is not a GOAT 2 launcher"}}
else{$c=Get-Command goat2-host.exe -CommandType Application -ErrorAction SilentlyContinue|Select-Object -First 1;if($c){$b=$c.Source}}
"#;

/// Sets $pen: the goat2-pen.exe installed beside the goat2-host.exe the shim runs (the installer puts the archive's
/// Pen 2 node there), else goat2-pen.exe on PATH, else $null. Mirrors install-goat2-server.ps1's own lookup.
const FIND_PEN: &str = r"$p=Join-Path $env:LOCALAPPDATA 'goat2-host'
$pen=$null;$s=Join-Path $p 'bin\goat2-host.cmd'
if(Test-Path -LiteralPath $s -PathType Leaf){$launcher=[regex]::Match((Get-Content -LiteralPath $s -Raw),'versions\\([A-Za-z0-9_+.-]+)\\goat2-host\.exe');if($launcher.Success){$x=Join-Path $p ('versions\'+$launcher.Groups[1].Value+'\goat2-pen.exe');if(Test-Path -LiteralPath $x -PathType Leaf){$pen=$x}}}
if(-not $pen){$g=Get-Command goat2-pen.exe -CommandType Application -ErrorAction SilentlyContinue|Select-Object -First 1;if($g){$pen=$g.Source}}
";

/// Which shell family a prepared host speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Platform {
    Posix,
    Windows,
}

/// The command that runs `script` in Windows PowerShell, whatever the DefaultShell; refused when cmd.exe could not
/// take it. Never logged: it may carry the join code (encoded, not hidden).
pub(super) fn powershell_command(script: &str) -> Result<String, String> {
    let full = format!("{PROLOGUE}{script}");
    let utf16: Vec<u8> = full.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let command = format!(
        "{POWERSHELL}{}",
        base64::engine::general_purpose::STANDARD.encode(utf16)
    );
    if command.len() > MAX_COMMAND_CHARS {
        return Err(
            "the Windows command exceeds cmd.exe's command-line limit (shorten data_dir or base_url)"
                .into(),
        );
    }
    Ok(command)
}

/// A PowerShell single-quoted literal. PowerShell also ends a single-quoted string at the typographic quotes
/// U+2018-U+201B, so each of those is doubled as well.
pub(super) fn ps_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(ch);
        }
        out.push(ch);
    }
    out.push('\'');
    out
}

/// A remote path as a PowerShell expression: a leading ~ is the user's home, as for POSIX.
fn ps_path(path: &str) -> String {
    if path == "~" {
        return "$HOME".into();
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => format!("(Join-Path $HOME {})", ps_quote(&rest.replace('/', "\\"))),
        None => ps_quote(path),
    }
}

/// A path relative to the user's home (the staging folder) as a PowerShell expression.
fn home_path(relative: &str) -> String {
    format!(
        "(Join-Path $HOME {})",
        ps_quote(&relative.replace('/', "\\"))
    )
}

/// Whether a POSIX probe answer means sh did not run on a POSIX system: it failed, printed no OS, or ran on
/// Windows (Git Bash, MSYS2 or Cygwin as DefaultShell print MINGW64_NT-..., MSYS_NT-..., CYGWIN_NT-...).
fn posix_probe_missed(exit_code: i32, stdout: &str) -> bool {
    if exit_code != 0 {
        return true;
    }
    let os = probe_fields(stdout)
        .get("OS")
        .copied()
        .unwrap_or_default()
        .to_ascii_uppercase();
    os.is_empty()
        || ["MINGW", "MSYS", "CYGWIN", "WINDOWS"]
            .iter()
            .any(|p| os.starts_with(p))
}

fn build_probe_command(port: u16) -> Result<String, String> {
    let script = format!(
        r#"$ErrorActionPreference='SilentlyContinue'
if($env:OS -ne 'Windows_NT'){{exit 2}}
$langMode=$ExecutionContext.SessionState.LanguageMode
$a=if($env:PROCESSOR_ARCHITEW6432){{$env:PROCESSOR_ARCHITEW6432}}else{{$env:PROCESSOR_ARCHITECTURE}}
{FIND_HOST}$v='';if($b){{$v=[string](@(& $b version 2>$null)|Select-Object -First 1)}}
$h='no';try{{if((Invoke-WebRequest -UseBasicParsing -TimeoutSec 3 -Uri 'http://127.0.0.1:{port}/health').StatusCode -eq 200){{$h='yes'}}}}catch{{}}
$w='no';try{{New-Item -ItemType Directory -Force -Path $p -ErrorAction Stop|Out-Null;$t=Join-Path $p '.goat2-write-probe';Set-Content -LiteralPath $t -Value '' -ErrorAction Stop;Remove-Item -LiteralPath $t -Force;$w='yes'}}catch{{}}
"OS=windows`nARCH=$a`nBIN=$b`nVERSION=$v`nHEALTHY=$h`nWRITABLE=$w`nLANGUAGE=$langMode""#
    );
    powershell_command(&script)
}

/// The Windows probe's answer: native Windows in Full Language mode on x64 or arm64, else a refusal.
fn parse_probe_output(stdout: &str, join_code: Option<&str>) -> Result<ProbeInfo, String> {
    let kv = probe_fields(stdout);
    check_language_mode(kv.get("LANGUAGE").copied())?;
    let raw_arch = kv.get("ARCH").copied().unwrap_or_default();
    let arch = match raw_arch.to_ascii_uppercase().as_str() {
        "AMD64" | "X64" | "X86_64" => "x64",
        "ARM64" | "AARCH64" => "arm64",
        _ => {
            return Err(format!(
                "unsupported remote architecture: {}",
                if raw_arch.is_empty() {
                    "unknown".to_owned()
                } else {
                    command_output_text(raw_arch, join_code, MAX_VERSION_BYTES)
                }
            ));
        }
    };
    Ok(probe_info(&kv, "windows", arch, join_code))
}

/// After a POSIX probe that missed ([posix_probe_missed]), asks the host through PowerShell. None when the POSIX
/// answer stands: it did not miss, or PowerShell did not answer as native Windows, and the caller reports the POSIX
/// failure (v1 runtimeWindows.ts:116-125). Some(Err) when the host is Windows but GOAT cannot run there.
pub(super) async fn native_probe<T: SshTransport + ?Sized>(
    transport: &T,
    validated: &ValidatedRequest,
    config: &SshHostPrepareConfig,
    posix: &SshExecOutput,
) -> Option<Result<ProbeInfo, String>> {
    if !posix_probe_missed(posix.exit_code, &posix.stdout) {
        return None;
    }
    let cmd = build_probe_command(validated.port.unwrap_or(super::DEFAULT_PORT)).ok()?;
    let out = exec_on(
        transport,
        &validated.host,
        &cmd,
        config.command_timeout,
        validated.join_code.as_deref(),
    )
    .await
    .ok()?;
    if out.exit_code != 0 || probe_fields(&out.stdout).get("OS").copied() != Some("windows") {
        return None;
    }
    Some(parse_probe_output(
        &out.stdout,
        validated.join_code.as_deref(),
    ))
}

pub(super) fn validate_windows_staging_dir(name: &str) -> Result<(), String> {
    let Some(hex) = name.strip_prefix(".goat2-prepare-") else {
        return Err("remote Windows staging directory name is invalid".into());
    };
    if hex.len() != 16 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("remote Windows staging directory name is invalid".into());
    }
    Ok(())
}

/// Creates a fresh staging folder in the user's home and returns its name (relative to the home: the upload path).
async fn create_staging_dir<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    cmd_timeout: Duration,
    join_code: Option<&str>,
) -> Result<String, String> {
    let name = format!(
        ".goat2-prepare-{}",
        &Uuid::new_v4().simple().to_string()[..16]
    );
    validate_windows_staging_dir(&name)?;
    let script = format!(
        "$ErrorActionPreference='Stop'\n$d={}\nif(Test-Path -LiteralPath $d){{exit 3}}\nNew-Item -ItemType Directory -Path $d|Out-Null\n{}",
        home_path(&name),
        ps_quote(&name)
    );
    let cmd = powershell_command(&script)?;
    let out = exec_on(transport, host, &cmd, cmd_timeout, join_code)
        .await
        .map_err(|e| format!("failed to create remote staging directory: {e}"))?;
    if out.exit_code != 0 {
        return Err(format_exec_failure(
            "remote staging directory",
            &out,
            join_code,
        ));
    }
    if out.stdout.lines().last().map(str::trim) != Some(name.as_str()) {
        return Err("remote staging directory was not created".into());
    }
    Ok(name)
}

/// Runs the uploaded install-goat2-server.ps1 with the same choices the POSIX installer gets. The installer verifies
/// the archive against -Sha256 or the release's SHA256SUMS itself; a throw becomes exit 1 with its message.
fn install_command(
    remote_script_path: &str,
    staged_artifact: Option<&(ArtifactKind, String, String)>,
    validated: &ValidatedRequest,
    upgrade: bool,
) -> Result<String, String> {
    let mut args = Vec::new();
    if let Some((kind, remote_path, sha256)) = staged_artifact {
        let flag = match kind {
            ArtifactKind::Archive => "-Archive",
            ArtifactKind::Binary => "-Binary",
        };
        args.push(format!("{flag} {}", home_path(remote_path)));
        args.push(format!("-Sha256 {}", ps_quote(sha256)));
    } else if let Some(base_url) = &validated.base_url {
        args.push(format!("-BaseUrl {}", ps_quote(base_url)));
        if let Some(sha256) = &validated.sha256 {
            args.push(format!("-Sha256 {}", ps_quote(sha256)));
        }
    }
    if let Some(version) = &validated.version {
        args.push(format!("-Version {}", ps_quote(version)));
    }
    args.push(format!("-DataDir {}", ps_path(&validated.data_dir)));
    if upgrade {
        // Its -NoService leaves the running task alone; Stage 5b switches it (service install).
        args.push("-NoService".into());
    }
    if let Some(join_code) = &validated.join_code {
        args.push(format!("-Join {}", ps_quote(join_code)));
    }
    args.push("-Yes".into());
    powershell_command(&format!(
        "$ErrorActionPreference='Stop'\ntry{{& {} {};exit 0}}catch{{[Console]::Error.WriteLine([string]$_.Exception.Message);exit 1}}",
        home_path(remote_script_path),
        args.join(" ")
    ))
}

fn service_command(subcommand: &str, data_dir: &str) -> Result<String, String> {
    powershell_command(&format!(
        "{FIND_HOST}{HOST_FOUND}{}& $b service {subcommand} --data-dir $d\nexit $LASTEXITCODE",
        native_data_dir(data_dir)
    ))
}

/// Sets $d: the data folder as goat2-host.exe's `--data-dir`. Windows PowerShell 5.1 passes a native argument holding a
/// space as "value", so a trailing \ ended the quote (goat2-host.exe read 'C:\a b\' as C:\a b"); trailing separators
/// go unless only a drive (or device) prefix would stay. scripts/install-goat2-server.ps1 trims -DataDir the same way.
fn native_data_dir(data_dir: &str) -> String {
    format!(
        "$d={};$t=$d.TrimEnd('\\','/');if($t -and $t -notmatch ':$'){{$d=$t}}\n",
        ps_path(data_dir)
    )
}

/// Stops a script after [FIND_HOST] when no goat2-host.exe is usable.
const HOST_FOUND: &str = "if($why){[Console]::Error.WriteLine($why);exit 1}\nif(-not $b){[Console]::Error.WriteLine('goat2-host binary not found');exit 127}\n";

/// The folder (under %LOCALAPPDATA%) that holds one activation's script, output and exit code.
const ACTIVATION_ROOT: &str = r"goat2-host\activation";

/// What the detached activation runs (activate.ps1 in its run folder): `service install` with its output
/// in `out`, then its exit code written to code.tmp and renamed to `code`, so a reader never sees half a code.
/// The goat2-host.exe to run is in `host` (found by [FIND_HOST] in the session).
fn activate_script(data_dir: &str) -> String {
    format!(
        "$r=Split-Path -Parent $PSCommandPath;$o=\"$r\\out\";$c=1\ntry{{$b=[IO.File]::ReadAllText(\"$r\\host\");{}& $b service install --data-dir $d *> $o;$c=$LASTEXITCODE}}catch{{Add-Content -LiteralPath $o -Value \"$_\"}}\n[IO.File]::WriteAllText(\"$r\\code.tmp\",\"$c\");Move-Item -LiteralPath \"$r\\code.tmp\" -Destination \"$r\\code\"\n",
        native_data_dir(data_dir)
    )
}

/// The Windows activation of an upgrade (#4763), the counterpart of the POSIX one in host_prepare_upgrade.rs:
/// restarting the host ends the Pen 2 route of this session, and Windows OpenSSH ends the session's processes
/// with it, so `service install` runs outside the session: Win32_Process.Create starts it from the WMI
/// provider, not as a child of sshd. It writes activate.ps1 into `%LOCALAPPDATA%\goat2-host\activation\<run id>`
/// (refused when that folder exists), starts it (a ReturnValue other than 0 or no ProcessId fails at once),
/// waits up to 600 s for its exit code, prints its output on stderr and exits with that code (124 when it
/// still runs). The folder (the receipt) stays until [activation_result_command] reads it.
fn activation_command(data_dir: &str, run_id: &str) -> Result<String, String> {
    if !super::upgrade::valid_run_id(run_id) {
        return Err("invalid activation run id".into());
    }
    let root = ps_quote(ACTIVATION_ROOT);
    let inner = ps_quote(&activate_script(data_dir));
    powershell_command(&format!(
        "$ErrorActionPreference='Stop'\n{FIND_HOST}{HOST_FOUND}$root=Join-Path $env:LOCALAPPDATA {root}\n$run=Join-Path $root '{run_id}'\n[IO.Directory]::CreateDirectory($root)|Out-Null\nif(Test-Path -LiteralPath $run){{[Console]::Error.WriteLine(\"the activation folder $run already exists\");exit 1}}\n[IO.Directory]::CreateDirectory($run)|Out-Null\n$utf8=New-Object System.Text.UTF8Encoding $true\n[IO.File]::WriteAllText((Join-Path $run 'host'),$b,(New-Object System.Text.UTF8Encoding $false))\n$script=Join-Path $run 'activate.ps1'\n[IO.File]::WriteAllText($script,{inner},$utf8)\n$ps=Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\\v1.0\\powershell.exe'\n$r=Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine=('\"'+$ps+'\" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"'+$script+'\"')}}\nif($r.ReturnValue -ne 0 -or -not $r.ProcessId){{[Console]::Error.WriteLine(\"could not start the activation (Win32_Process.Create returned $($r.ReturnValue))\");exit 1}}\n$c=Join-Path $run 'code';$n=0\nwhile(-not(Test-Path -LiteralPath $c)){{$n++;if($n -gt 600){{[Console]::Error.WriteLine(\"the activation still runs after 600 s; see $run\\out\");exit 124}};Start-Sleep -Seconds 1}}\n$o=Join-Path $run 'out';if(Test-Path -LiteralPath $o){{[Console]::Error.Write((Get-Content -LiteralPath $o -Raw))}}\nexit [int]([string](Get-Content -LiteralPath $c -Raw)).Trim()"
    ))
}

/// Reads (and, once it has a code, removes) an activation's receipt: waits up to `wait_secs` for its exit
/// code, then prints `ACTIVATION_CODE=<code>`, `running` or `gone`, with its output on stderr, as the POSIX
/// reader does.
fn activation_result_command(run_id: &str, wait_secs: u64) -> Result<String, String> {
    if !super::upgrade::valid_run_id(run_id) {
        return Err("invalid activation run id".into());
    }
    let root = ps_quote(ACTIVATION_ROOT);
    powershell_command(&format!(
        "$run=Join-Path (Join-Path $env:LOCALAPPDATA {root}) '{run_id}'\n$c=Join-Path $run 'code';$o=Join-Path $run 'out';$n=0\nwhile((Test-Path -LiteralPath $run) -and -not(Test-Path -LiteralPath $c) -and $n -lt {wait_secs}){{$n++;Start-Sleep -Seconds 1}}\nif(Test-Path -LiteralPath $c){{'ACTIVATION_CODE='+([string](Get-Content -LiteralPath $c -Raw)).Trim();if(Test-Path -LiteralPath $o){{[Console]::Error.Write((Get-Content -LiteralPath $o -Raw))}};Remove-Item -LiteralPath $run -Recurse -Force}}\nelseif(Test-Path -LiteralPath $run){{'ACTIVATION_CODE=running';if(Test-Path -LiteralPath $o){{[Console]::Error.Write((Get-Content -LiteralPath $o -Raw))}}}}\nelse{{'ACTIVATION_CODE=gone'}}"
    ))
}

fn health_command(port: u16) -> Result<String, String> {
    powershell_command(&format!(
        "$status=0;$h='';try{{$r=Invoke-WebRequest -UseBasicParsing -TimeoutSec 3 -Uri 'http://127.0.0.1:{port}/health';$status=[int]$r.StatusCode;$h=[string]$r.Content}}catch{{}}\n\"HTTP_STATUS=$status\"\nif($status -eq 200){{\n'HEALTH_BODY='+($h -replace \"[`r`n]\",'')\n{FIND_HOST}if($b){{'VERSION='+[string](@(& $b version 2>$null)|Select-Object -First 1)}}}}"
    ))
}

/// Joins an installed, healthy host: the verified goat2-pen joins the node goat2-host supervises
/// (<data dir>\pen), as install-goat2-server.ps1 does after a fresh install. Only the probe's stderr counts (the
/// error records 2>&1 gives in Windows PowerShell 5.1 and 7): usage printed on stdout is not the Pen 2 node's.
/// A node outside ~\.goat2 (links followed) gets its own ssh folder, as in build_pen_join_command.
fn pen_join_command(join_code: &str, data_dir: &str) -> Result<String, String> {
    powershell_command(&format!(
        "{FIND_PEN}if(-not $pen){{[Console]::Error.WriteLine('verified Pen 2 (goat2-pen) is not installed on remote host');exit 1}}
$a=@(& $pen identity --json goat2-installer-probe 2>&1);$r=$LASTEXITCODE
$o=(($a|Where-Object{{$_ -is [Management.Automation.ErrorRecord]}}|ForEach-Object{{\"$_\"}}) -join \"`n\").Trim()
if($r -ne 2 -or $o -cne 'usage: goat2-pen identity [--json]'){{[Console]::Error.WriteLine('goat2-pen binary could not be verified');exit 1}}
$d={};$env:GOAT2_PEN_HOME=Join-Path $d 'pen'
function Resolve-GoatFolder($p){{for($n=0;$n -lt 16;$n++){{$i=Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue;if(-not $i -or -not $i.Target){{break}};$t=@($i.Target)[0];if(-not [IO.Path]::IsPathRooted($t)){{$t=Join-Path (Split-Path -Parent $p) $t}};$p=$t}};[IO.Path]::GetFullPath($p).TrimEnd('\\')}}
if((Resolve-GoatFolder $d) -ine (Resolve-GoatFolder (Join-Path $HOME '.goat2'))){{$env:GOAT2_PEN_SSH_DIR=Join-Path $env:GOAT2_PEN_HOME 'ssh'}}
& $pen join {}
exit $LASTEXITCODE",
        ps_path(data_dir),
        ps_quote(join_code)
    ))
}

/// The Pen node identity of a prepared Windows host (connect.rs reads its node id from it): the node goat2-host
/// supervises at <data dir>\\pen, never one an inherited GOAT2_PEN_HOME names.
pub(crate) fn pen_identity_command(data_dir: &str) -> Result<String, String> {
    powershell_command(&format!(
        "{FIND_PEN}if(-not $pen){{exit 1}}\n$env:GOAT2_PEN_HOME=Join-Path {} 'pen'\nif(-not (Test-Path -LiteralPath (Join-Path $env:GOAT2_PEN_HOME 'identity.json') -PathType Leaf)){{exit 1}}\n& $pen identity --json\nexit $LASTEXITCODE",
        ps_path(data_dir)
    ))
}

/// The same PROVIDER lines as the POSIX diagnosis (tab separated: name, installed, path, healthy, version or why).
/// Only a file Windows itself starts counts: npm puts opencode (for sh) beside opencode.cmd, and Get-Command lists the
/// first as an application too, ahead of the .cmd when it is in an earlier PATH folder, and alone when the session has no
/// PATHEXT (goat2-releases#3). An unset PATHEXT is Windows' default, as goat2-host reads it. Windows PowerShell adds .CPL
/// to PATHEXT when it starts, so an unset one reads as .CPL alone.
///
/// As in the POSIX diagnosis a version check has 5 seconds, which tests change with GOAT2_PROVIDER_PROBE_SECS, and after one second
/// the next one starts beside it. One without an answer is ended with everything it started.
fn provider_diagnosis_command() -> Result<String, String> {
    let clis = PROVIDER_CLIS
        .iter()
        .map(|c| ps_quote(c))
        .collect::<Vec<_>>()
        .join(",");
    powershell_command(&format!(
        r#"$env:Path=(Join-Path $env:LOCALAPPDATA 'goat2-host\bin')+';'+$env:Path
if($env:PATHEXT -in $null,'','.CPL'){{$env:PATHEXT='.COM;.EXE;.BAT;.CMD'}}
$s=$env:GOAT2_PROVIDER_PROBE_SECS -as [int];if(-not $s){{$s=5}}
$all=foreach($n in @({clis})){{
$c=Get-Command $n -CommandType Application -All -ErrorAction SilentlyContinue|Where-Object{{$_.Extension -in '.com','.exe','.bat','.cmd'}}|Select-Object -First 1
$a=@{{n=$n;c=$c;e=[DateTime]::UtcNow.AddSeconds($s)}}
if($c){{
$i=New-Object Diagnostics.ProcessStartInfo $c.Source,'--version'
$i.UseShellExecute=$false;$i.CreateNoWindow=$true
$i.RedirectStandardInput=$true;$i.RedirectStandardOutput=$true;$i.RedirectStandardError=$true
try{{$x=$a.x=[Diagnostics.Process]::Start($i)
$a.o=$x.StandardOutput.ReadToEndAsync(),$x.StandardError.ReadToEndAsync()
$x.StandardInput.Close()
[void]$x.WaitForExit(1000)}}catch{{$a.l="$_"}}
}}
$a}}
foreach($a in $all){{
$n=$a.n;$x=$a.x;$l=$a.l;$h=0
if(-not $a.c){{"PROVIDER`t$n`t0`t`t0`tnot installed";continue}}
if(-not $x){{}}
elseif($x.WaitForExit([int][Math]::Max(0,($a.e-[DateTime]::UtcNow).TotalMilliseconds))){{
$l=@(@($a.o|Where-Object{{$_.Wait(1000)}}|ForEach-Object{{$_.Result}}) -split '\r?\n'|Where-Object{{$_.Trim()}})[0]
if($x.ExitCode -eq 0){{$h=1}}else{{$l="exit $($x.ExitCode): $l"}}
}}else{{& "$env:SystemRoot\System32\taskkill.exe" /T /F /PID $x.Id 2>&1|Out-Null;$l="no answer within $s s"}}
"PROVIDER`t$n`t1`t"+($a.c.Source -replace "[`t`r`n]",' ')+"`t$h`t"+("$l" -replace "[`t`r`n]",' ')
}}"#
    ))
}

/// The remote commands of one platform. POSIX ones are the sh commands of host_prepare.rs.
impl Platform {
    pub(super) fn not_writable(self) -> &'static str {
        match self {
            Self::Posix => {
                "remote install paths (~/.local/share/goat2-host and ~/.local/bin) are not writable"
            }
            Self::Windows => "remote install path (%LOCALAPPDATA%\\goat2-host) is not writable",
        }
    }

    pub(super) fn install_script(self, config: &SshHostPrepareConfig) -> &str {
        match self {
            Self::Posix => config
                .install_script_source
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_INSTALL_SCRIPT),
            Self::Windows => DEFAULT_WINDOWS_INSTALL_SCRIPT,
        }
    }

    pub(super) fn install_script_name(self) -> &'static str {
        match self {
            Self::Posix => "install-goat2-server.sh",
            Self::Windows => "install-goat2-server.ps1",
        }
    }

    /// The staged artifact's name (Expand-Archive takes only a .zip).
    pub(super) fn artifact_name(self, kind: ArtifactKind) -> &'static str {
        match (self, kind) {
            (Self::Posix, ArtifactKind::Archive) => "goat2-host.tar.gz",
            (Self::Posix, ArtifactKind::Binary) => "goat2-host",
            (Self::Windows, ArtifactKind::Archive) => "goat2-host.zip",
            (Self::Windows, ArtifactKind::Binary) => "goat2-host.exe",
        }
    }

    pub(super) async fn create_staging_dir<T: SshTransport + ?Sized>(
        self,
        transport: &T,
        host: &str,
        cmd_timeout: Duration,
        join_code: Option<&str>,
    ) -> Result<String, String> {
        match self {
            Self::Posix => {
                super::create_remote_staging_dir(transport, host, cmd_timeout, join_code).await
            }
            Self::Windows => create_staging_dir(transport, host, cmd_timeout, join_code).await,
        }
    }

    pub(super) fn cleanup_command(self, stage: &str) -> Result<String, String> {
        match self {
            Self::Posix => {
                super::validate_posix_staging_dir(stage)?;
                Ok(format!("rm -rf -- {}", super::shell_quote(stage)))
            }
            Self::Windows => {
                validate_windows_staging_dir(stage)?;
                powershell_command(&format!(
                    "Remove-Item -LiteralPath {} -Recurse -Force -ErrorAction SilentlyContinue",
                    home_path(stage)
                ))
            }
        }
    }

    pub(super) fn sha256_command(self, remote_path: &str) -> Result<String, String> {
        match self {
            Self::Posix => Ok(super::build_remote_sha256_command(remote_path)),
            Self::Windows => powershell_command(&format!(
                "$ErrorActionPreference='Stop'\n(Get-FileHash -LiteralPath {} -Algorithm SHA256).Hash.ToLowerInvariant()",
                home_path(remote_path)
            )),
        }
    }

    pub(super) fn install_command(
        self,
        remote_script_path: &str,
        staged_artifact: Option<&(ArtifactKind, String, String)>,
        validated: &ValidatedRequest,
        upgrade: bool,
    ) -> Result<String, String> {
        match self {
            Self::Posix => Ok(super::build_install_command(
                remote_script_path,
                staged_artifact,
                validated,
                upgrade,
            )),
            Self::Windows => {
                install_command(remote_script_path, staged_artifact, validated, upgrade)
            }
        }
    }

    pub(super) fn service_command(
        self,
        subcommand: &str,
        data_dir: &str,
    ) -> Result<String, String> {
        match self {
            Self::Posix => Ok(super::build_service_command(subcommand, data_dir)),
            Self::Windows => service_command(subcommand, data_dir),
        }
    }

    /// Switches an upgraded host's service to the installed version (host_prepare_upgrade.rs). On
    /// Windows `service install` points the task's junction at the new version and restarts it.
    pub(super) fn activation_command(self, data_dir: &str, run_id: &str) -> Result<String, String> {
        match self {
            Self::Posix => super::upgrade::build_activation_command(data_dir, run_id),
            Self::Windows => activation_command(data_dir, run_id),
        }
    }

    /// Reads a detached activation's result (both platforms keep a receipt).
    pub(super) fn activation_result_command(
        self,
        run_id: &str,
        wait_secs: u64,
    ) -> Option<Result<String, String>> {
        Some(match self {
            Self::Posix => super::upgrade::build_activation_result_command(run_id, wait_secs),
            Self::Windows => activation_result_command(run_id, wait_secs),
        })
    }

    /// The health check: `/health` on `port`; with no port on macOS and Linux, the data folder's host as the
    /// installed launcher's `status` finds it (#5677). Windows keeps asking [super::DEFAULT_PORT].
    pub(super) fn health_command(
        self,
        port: Option<u16>,
        data_dir: &str,
    ) -> Result<String, String> {
        match (self, port) {
            (Self::Posix, Some(port)) => Ok(super::build_health_check_command(port)),
            (Self::Posix, None) => Ok(super::build_host_status_health_command(data_dir)),
            (Self::Windows, port) => health_command(port.unwrap_or(super::DEFAULT_PORT)),
        }
    }

    pub(super) fn pen_join_command(
        self,
        join_code: &str,
        data_dir: &str,
    ) -> Result<String, String> {
        match self {
            Self::Posix => Ok(super::build_pen_join_command(join_code, data_dir)),
            Self::Windows => pen_join_command(join_code, data_dir),
        }
    }

    pub(super) fn provider_diagnosis_command(self) -> Result<String, String> {
        match self {
            Self::Posix => Ok(super::build_provider_diagnosis_command()),
            Self::Windows => provider_diagnosis_command(),
        }
    }
}

#[cfg(test)]
#[path = "host_prepare_windows_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "windows_installers_tests.rs"]
mod windows_installers_tests;
