//! Windows OpenSSH targets of [prepare_host_with_config], against an injected transport (nothing connects).

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{SshHostPrepareStage, SshHostPrepareStatus};

use super::super::{
    PROVIDER_CLIS, SERVICE_RUNNING_CONFIRMATION, SshExecOutput, SshHostPrepareConfig,
    SshHostPrepareRequest, SshTransport, SshTransportError, compute_file_sha256,
    prepare_host_with_config,
};

const PS1: &str = include_str!("../../../../scripts/install-goat2-server.ps1");
const PS_PREFIX: &str =
    "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";
/// What cmd.exe (Windows OpenSSH's default DefaultShell) answers to the POSIX probe.
const CMD_ERROR: &str = "'OS' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n";
/// What PowerShell as DefaultShell answers to it.
const PWSH_ERROR: &str = "OS=$(uname : The term 'OS=$(uname' is not recognized as the name of a cmdlet, function, script file, or operable program.\r\n";
const SHIM: &str = r"C:\Users\jun\AppData\Local\goat2-host\bin\goat2-host.cmd";
const BASE_URL: &str = "https://releases.example.com/goat2";

type Responder = Box<dyn Fn(&str) -> Result<SshExecOutput, SshTransportError> + Send>;

/// A scripted remote: answers exec calls in order and records uploads.
#[derive(Default)]
struct Remote {
    calls: Mutex<Vec<String>>,
    uploads: Mutex<Vec<(String, Vec<u8>)>>,
    queue: Mutex<VecDeque<Responder>>,
}

impl Remote {
    fn answer(&self, exit_code: i32, stdout: &str, stderr: &str) {
        let (stdout, stderr) = (stdout.to_owned(), stderr.to_owned());
        self.with(move |_| SshExecOutput {
            exit_code,
            stdout: stdout.clone(),
            stderr: stderr.clone(),
        });
    }
    fn ok(&self, stdout: &str) {
        self.answer(0, stdout, "");
    }
    fn with(&self, f: impl Fn(&str) -> SshExecOutput + Send + 'static) {
        self.queue
            .lock()
            .unwrap()
            .push_back(Box::new(move |cmd| Ok(f(cmd))));
    }
    /// The ssh of this step is stopped at its time limit, as ProcessSshTransport reports it.
    fn time_out(&self, limit: &'static str) {
        self.queue.lock().unwrap().push_back(Box::new(move |_| {
            Err(SshTransportError::TimedOut(format!(
                "ssh command on 'winbox' timed out after {limit}"
            )))
        }));
    }
    /// Answers the staging-folder step with the folder name the command creates.
    fn stage(&self) {
        self.with(|cmd| SshExecOutput {
            exit_code: 0,
            stdout: format!("{}\r\n", stage_name(&script(cmd))),
            stderr: String::new(),
        });
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn uploads(&self) -> Vec<(String, Vec<u8>)> {
        self.uploads.lock().unwrap().clone()
    }
}

#[async_trait]
impl SshTransport for Remote {
    async fn exec(
        &self,
        _host: &str,
        cmd: &str,
        _t: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.calls.lock().unwrap().push(cmd.to_owned());
        let next = self.queue.lock().unwrap().pop_front();
        let responder = next.unwrap_or_else(|| panic!("unexpected exec call: {cmd}"));
        responder(cmd)
    }
    async fn upload_file(
        &self,
        _host: &str,
        local: &Path,
        remote: &str,
        _t: Duration,
    ) -> Result<(), SshTransportError> {
        let bytes = std::fs::read(local).unwrap();
        self.uploads
            .lock()
            .unwrap()
            .push((remote.to_owned(), bytes));
        Ok(())
    }
}

/// The PowerShell script inside a Windows command. Asserts the shape: only base64 after the fixed prefix (nothing
/// cmd.exe or PowerShell as DefaultShell parses), inside cmd.exe's 8191-character limit.
fn script(cmd: &str) -> String {
    let b64 = cmd
        .strip_prefix(PS_PREFIX)
        .unwrap_or_else(|| panic!("not an encoded PowerShell command: {cmd}"));
    assert!(
        b64.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    );
    assert!(cmd.len() < 8191, "{} characters", cmd.len());
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn stage_name(script: &str) -> String {
    let at = script.find(".goat2-prepare-").expect("staging folder name");
    script[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .collect()
}

fn windows_probe(arch: &str, bin: &str, version: &str, healthy: &str) -> String {
    format!(
        "OS=windows\r\nARCH={arch}\r\nBIN={bin}\r\nVERSION={version}\r\nHEALTHY={healthy}\r\nWRITABLE=yes\r\nLANGUAGE=FullLanguage\r\n"
    )
}

fn diag() -> String {
    let mut out = String::from(
        "PROVIDER\tcodex\t1\tC:\\Users\\jun\\AppData\\Roaming\\npm\\codex.ps1\t1\tcodex-cli 0.12.0\r\n",
    );
    for cli in &PROVIDER_CLIS[1..] {
        out.push_str(&format!("PROVIDER\t{cli}\t0\t\t0\tnot installed\r\n"));
    }
    out
}

fn config() -> SshHostPrepareConfig {
    SshHostPrepareConfig {
        command_timeout: Duration::from_secs(5),
        transfer_timeout: Duration::from_secs(5),
        install_timeout: Duration::from_secs(5),
        health_wait_timeout: Duration::from_millis(200),
        health_poll_interval: Duration::from_millis(10),
        install_script_source: Some("#!/bin/sh\necho posix-installer\n".into()),
        release_feed_tag: crate::ssh::host_prepare::no_release_feed_in_tests,
    }
}

fn request() -> SshHostPrepareRequest {
    SshHostPrepareRequest {
        host: "winbox".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_windows_host_answering_the_posix_probe_from_cmd_gets_the_powershell_probe() {
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe(
        "ARM64",
        SHIM,
        "{\"version\":\"0.4.0\"}",
        "yes",
    ));
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        version: Some("0.4.0".into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.stage, SshHostPrepareStage::Complete);
    assert_eq!(res.os.as_deref(), Some("windows"));
    assert_eq!(res.arch.as_deref(), Some("arm64"));
    assert_eq!(res.version.as_deref(), Some("0.4.0"));
    assert!(res.server_healthy);
    assert_eq!(res.providers_diagnosed.len(), PROVIDER_CLIS.len());
    assert!(res.providers_diagnosed[0].installed && res.providers_diagnosed[0].healthy);
    assert_eq!(
        res.providers_diagnosed[0].version.as_deref(),
        Some("codex-cli 0.12.0")
    );

    // Installed and healthy: probe, PowerShell probe, provider diagnosis; nothing uploaded or installed.
    let calls = remote.calls();
    assert_eq!(calls.len(), 3, "{calls:#?}");
    assert!(
        calls[0].starts_with("OS=$(uname -s"),
        "the POSIX probe runs first"
    );
    let probe = script(&calls[1]);
    for needle in [
        "LanguageMode",
        "LOCALAPPDATA",
        "goat2-host.cmd",
        "Invoke-WebRequest",
        "http://127.0.0.1:3773/health",
        "OS=windows",
    ] {
        assert!(probe.contains(needle), "probe lacks {needle}: {probe}");
    }
    let diagnosis = script(&calls[2]);
    assert!(diagnosis.contains("Get-Command"));
    for cli in PROVIDER_CLIS {
        assert!(
            diagnosis.contains(&format!("'{cli}'")),
            "diagnosis lacks {cli}"
        );
    }
    assert!(remote.uploads().is_empty());
}

#[tokio::test]
async fn powershell_and_git_bash_default_shells_and_x64_are_detected() {
    let posix_answers = [
        (1, String::new(), PWSH_ERROR.to_owned()),
        (9009, String::new(), CMD_ERROR.to_owned()),
        (
            0,
            "OS=MINGW64_NT-10.0-19045\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n"
                .to_owned(),
            String::new(),
        ),
    ];
    // The ARM64 answers start with a UTF-8 byte order mark, as Windows PowerShell may write one.
    for (arch_in, arch_out, bom) in [("AMD64", "x64", ""), ("ARM64", "arm64", "\u{feff}")] {
        for (exit, stdout, stderr) in &posix_answers {
            let remote = Remote::default();
            remote.answer(*exit, stdout, stderr);
            remote.ok(&format!(
                "{bom}{}",
                windows_probe(arch_in, SHIM, "0.4.0", "yes")
            ));
            remote.ok(&diag());
            let res = prepare_host_with_config(&remote, &request(), &config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Ready, "{exit}: {res:?}");
            assert_eq!(res.os.as_deref(), Some("windows"));
            assert_eq!(res.arch.as_deref(), Some(arch_out));
            assert_eq!(remote.calls().len(), 3);
        }
    }
}

#[tokio::test]
async fn fresh_windows_install_uploads_the_ps1_and_runs_it_with_join_and_base_url() {
    let secret = "pen-join-win-secret-4242";
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    remote.ok(&format!(
        "Installed 0.6.0 at C:\\Users\\jun\\AppData\\Local\\goat2-host\\versions\\0.6.0\r\n{SERVICE_RUNNING_CONFIRMATION}\r\n"
    ));
    remote.ok(""); // cleanup
    remote.ok("HTTP_STATUS=0\r\n");
    remote.ok("HTTP_STATUS=200\r\nVERSION=0.6.0\r\n");
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        base_url: Some(BASE_URL.into()),
        version: Some("0.6.0".into()),
        join_code: Some(secret.into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.os.as_deref(), Some("windows"));
    assert_eq!(res.arch.as_deref(), Some("x64"));
    assert_eq!(res.version.as_deref(), Some("0.6.0"));

    let calls = remote.calls();
    assert_eq!(calls.len(), 8, "{calls:#?}");
    let stage = stage_name(&script(&calls[2]));
    // The PowerShell installer (never the POSIX one) lands in the user's home: scp resolves a relative path there.
    let uploads = remote.uploads();
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].0, format!("{stage}/install-goat2-server.ps1"));
    assert!(!uploads[0].0.starts_with('/') && !uploads[0].0.contains(':'));
    assert_eq!(uploads[0].1, PS1.as_bytes());

    let install = script(&calls[3]);
    for needle in [
        "install-goat2-server.ps1".to_owned(),
        stage.clone(),
        format!("-BaseUrl '{BASE_URL}'"),
        "-Version '0.6.0'".to_owned(),
        "-DataDir (Join-Path $HOME '.goat2')".to_owned(),
        format!("-Join '{secret}'"),
        "-Yes".to_owned(),
    ] {
        assert!(
            install.contains(&needle),
            "install lacks {needle}: {install}"
        );
    }
    let cleanup = script(&calls[4]);
    assert!(cleanup.contains("Remove-Item") && cleanup.contains(&stage));
    assert!(script(&calls[5]).contains("http://127.0.0.1:3773/health"));
    script(&calls[7]);

    // The join code travels only inside the encoded script, and no result text keeps it.
    assert!(calls.iter().all(|c| !c.contains(secret)));
    let json = serde_json::to_string(&res).unwrap();
    assert!(!json.contains(secret), "{json}");
}

#[tokio::test]
async fn a_failed_windows_install_redacts_the_join_code_and_cleans_up() {
    let secret = "pen-join-win-secret-7777";
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    // PowerShell echoes the failing line of the script, join code included.
    remote.answer(
        1,
        "",
        &format!(
            "goat2 install: checksum mismatch or invalid SHA256\r\nAt line:3 char:5\r\n+ try{{& (Join-Path $HOME 'x\\install-goat2-server.ps1') -BaseUrl '{BASE_URL}' -Join '{secret}' -Yes\r\n"
        ),
    );
    remote.ok(""); // cleanup
    let req = SshHostPrepareRequest {
        base_url: Some(BASE_URL.into()),
        join_code: Some(secret.into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Install);
    let err = res.error.clone().unwrap();
    assert!(err.contains("checksum mismatch"), "{err}");
    assert!(!err.contains(secret), "join code leaked: {err}");
    assert!(err.contains("[REDACTED]"), "{err}");
    let calls = remote.calls();
    assert_eq!(calls.len(), 5);
    assert!(script(&calls[4]).contains("Remove-Item"));
    assert!(!serde_json::to_string(&res).unwrap().contains(secret));
}

#[tokio::test]
async fn windows_archive_install_verifies_the_remote_sha256_before_installing() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("goat2-host-windows-x64.zip");
    std::fs::write(&archive, b"fake-zip").unwrap();
    let sha = compute_file_sha256(&archive).unwrap();

    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    let upper = sha.to_ascii_uppercase();
    remote.ok(&format!("{upper}\r\n"));
    remote.ok("Installed 0.7.0\r\n"); // no running-service confirmation: GOAT starts the service
    remote.ok("");
    remote.ok("{\"installed\":true}\r\n");
    remote.ok("HTTP_STATUS=200\r\n");
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        archive: Some(archive),
        sha256: Some(sha.clone()),
        version: Some("0.7.0".into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.version.as_deref(), Some("0.7.0"));

    let calls = remote.calls();
    assert_eq!(calls.len(), 9, "{calls:#?}");
    let stage = stage_name(&script(&calls[2]));
    let uploads = remote.uploads();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[1].0, format!("{stage}/goat2-host.zip"));
    assert_eq!(uploads[1].1, b"fake-zip");
    let verify = script(&calls[3]);
    assert!(verify.contains("Get-FileHash") && verify.contains("goat2-host.zip"));
    let install = script(&calls[4]);
    assert!(install.contains("-Archive") && install.contains("goat2-host.zip"));
    assert!(install.contains(&format!("-Sha256 '{sha}'")));
    assert!(!install.contains("-BaseUrl"));
    let service = script(&calls[6]);
    assert!(service.contains("service install --data-dir"), "{service}");
}

#[tokio::test]
async fn a_windows_remote_sha256_mismatch_fails_closed_before_install() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("goat2-host-windows-x64.zip");
    std::fs::write(&archive, b"fake-zip").unwrap();
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    remote.ok(&format!("{}\r\n", "AB".repeat(32)));
    remote.ok(""); // cleanup
    let req = SshHostPrepareRequest {
        archive: Some(archive),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Verify);
    assert!(res.error.unwrap().contains("mismatch"));
    let calls = remote.calls();
    assert_eq!(calls.len(), 5);
    assert!(script(&calls[4]).contains("Remove-Item"));
}

/// The installer leaves the running task alone (-NoService) and `service install` switches it: it
/// points the junction at the new version and restarts it, which `service restart` never does.
#[tokio::test]
async fn a_windows_upgrade_switches_the_service_to_the_new_version() {
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", SHIM, "0.4.0", "yes"));
    remote.stage();
    remote.ok(&format!(
        "Installed 0.5.0\r\n{SERVICE_RUNNING_CONFIRMATION}\r\n"
    ));
    remote.ok("");
    remote.ok("{}\r\n");
    // The old task still answers first; the upgrade waits for the installed version.
    remote.ok("HTTP_STATUS=200\r\nHEALTH_BODY={\"version\":\"0.4.0\"}\r\nVERSION=0.5.0\r\n");
    remote.ok("HTTP_STATUS=200\r\nHEALTH_BODY={\"version\":\"0.5.0\"}\r\nVERSION=0.5.0\r\n");
    // The activation's receipt is read and removed (#4763).
    remote.ok("ACTIVATION_CODE=0\r\n");
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        base_url: Some(BASE_URL.into()),
        version: Some("0.5.0".into()),
        data_dir: Some(r"D:\goat2 data".into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.version.as_deref(), Some("0.5.0"));
    let calls = remote.calls();
    assert!(script(&calls[3]).contains(r"-DataDir 'D:\goat2 data'"));
    assert!(script(&calls[3]).contains("-NoService"));
    let service = script(&calls[5]);
    // The detached activation (#4763) writes activate.ps1 with the data dir as a PowerShell literal
    // (its quotes doubled inside the literal that holds the script).
    assert!(
        service.contains("service install --data-dir $d")
            && service.contains(r"$d=''D:\goat2 data''"),
        "{service}"
    );
    assert!(script(&calls[6]).contains("HEALTH_BODY="));
}

/// Windows PowerShell 5.1 passes a native argument holding a space as "value", so a trailing \ ended the quote and
/// goat2-host.exe read 'C:\Users\x\My Data\' as C:\Users\x\My Data" (docs/design/windows-landmine-audit.md
/// backslash-quote-ends-span). Stage 5b runs service_command itself, so its --data-dir goes without trailing
/// separators, like the installer's. The real script runs here with a marked shim whose goat2-host.exe is a copy of
/// node.exe that records its arguments (NODE_OPTIONS --require) and exits.
#[cfg(windows)]
#[test]
fn service_commands_hand_goat2_host_the_data_dir_intact_under_windows_powershell() {
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("node.exe"))
        .find(|candidate| candidate.is_file())
        .expect("node.exe on PATH stands in for goat2-host.exe");
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("local");
    let version = local.join(r"goat2-host\versions\1.0.0");
    std::fs::create_dir_all(&version).unwrap();
    std::fs::create_dir_all(local.join(r"goat2-host\bin")).unwrap();
    std::fs::write(
        local.join(r"goat2-host\bin\goat2-host.cmd"),
        "@rem GOAT2-HOST INSTALLER SHIM v1\r\n@echo off\r\n\"%~dp0..\\versions\\1.0.0\\goat2-host.exe\" %*\r\n",
    )
    .unwrap();
    std::fs::copy(&node, version.join("goat2-host.exe")).unwrap();
    let dump = dir.path().join("dump.cjs");
    let out = dir.path().join("argv.json");
    std::fs::write(
        &dump,
        "require('node:fs').writeFileSync(process.env.GOAT2_ARGV_OUT, JSON.stringify(process.argv.slice(2)));process.exit(0);\n",
    )
    .unwrap();
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let system32 = Path::new(&system_root).join("System32");
    let powershell = system32.join(r"WindowsPowerShell\v1.0\powershell.exe");
    for (given, expected) in [
        (r"C:\Users\x\My Data\", r"C:\Users\x\My Data"),
        (r"C:\Users\x\한글 폴더\", r"C:\Users\x\한글 폴더"),
        (r"C:\Users\R&D x\.goat2", r"C:\Users\R&D x\.goat2"),
        (r"D:\", r"D:\"),
        (r"\\?\C:\", r"\\?\C:\"),
    ] {
        let _ = std::fs::remove_file(&out);
        let cmd = super::Platform::Windows
            .service_command("install", given)
            .unwrap();
        let encoded = cmd.strip_prefix(PS_PREFIX).unwrap();
        let run = std::process::Command::new(&powershell)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
            ])
            .args(["-EncodedCommand", encoded])
            .env_clear()
            .env("SystemRoot", &system_root)
            // Without SystemDrive Windows writes its shell caches under a literal %SystemDrive% folder in the cwd.
            .env(
                "SystemDrive",
                std::env::var_os("SystemDrive").expect("SystemDrive"),
            )
            .env("PATH", &system32)
            // Without PATHEXT PowerShell opens goat2-host.exe like a document and does not wait for it.
            .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
            .env("TEMP", dir.path())
            .env("TMP", dir.path())
            .env("USERPROFILE", dir.path())
            .env("LOCALAPPDATA", &local)
            // NODE_OPTIONS reads \ inside double quotes as an escape.
            .env(
                "NODE_OPTIONS",
                format!(
                    "--require \"{}\"",
                    dump.display().to_string().replace('\\', "/")
                ),
            )
            .env("GOAT2_ARGV_OUT", &out)
            .output()
            .unwrap();
        assert!(run.status.success(), "{given}: {run:?}");
        let recorded = std::fs::read(&out)
            .unwrap_or_else(|e| panic!("{given}: {e} {run:?}\n{}", script(&cmd)));
        let argv: Vec<String> = serde_json::from_slice(&recorded).unwrap();
        assert_eq!(argv, ["install", "--data-dir", expected], "{given}");
    }
}

/// get-command-where-disagree (docs/design/windows-landmine-audit.md): Get-Command ranks npm's codex.ps1 above the
/// codex.cmd beside it and runs it under the command's -ExecutionPolicy Bypass, while goat2-host starts only what
/// CreateProcess can (the PATHEXT hit, npm shims followed to their native binary). The diagnosis names that hit,
/// and a provider that is only a .ps1 is not installed for goat2-host.
#[cfg(windows)]
#[test]
fn the_windows_provider_diagnosis_reports_what_goat2_host_can_start() {
    let dir = tempfile::tempdir().unwrap();
    let npm = dir.path().join("npm");
    std::fs::create_dir_all(&npm).unwrap();
    std::fs::write(npm.join("codex.cmd"), "@echo codex-cli 1.0.0\r\n").unwrap();
    std::fs::write(npm.join("codex.ps1"), "Write-Output 'codex-cli ps1'\r\n").unwrap();
    std::fs::write(npm.join("claude.ps1"), "Write-Output 'claude ps1'\r\n").unwrap();
    let diagnosis = body(
        &super::Platform::Windows
            .provider_diagnosis_command()
            .unwrap(),
    );
    let default = Some(".COM;.EXE;.BAT;.CMD");
    let run =
        run_in_windows_powershell(&diagnosis, dir.path(), std::slice::from_ref(&npm), default);
    assert!(run.status.success(), "{run:?}");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let line = |cli: &str| {
        stdout
            .lines()
            .find(|l| l.starts_with(&format!("PROVIDER\t{cli}\t")))
            .unwrap_or_else(|| panic!("{cli}: {stdout}"))
            .to_owned()
    };
    let codex = npm.join("codex.cmd").display().to_string();
    assert_eq!(
        line("codex"),
        format!("PROVIDER\tcodex\t1\t{codex}\t1\tcodex-cli 1.0.0")
    );
    assert_eq!(line("claude"), "PROVIDER\tclaude\t0\t\t0\tnot installed");
    // One that never answers is ended, and so is the ping it started. As long as that runs, Windows does not delete the file.
    std::fs::write(
        npm.join("pi.cmd"),
        "@ping -n 90 127.0.0.1 >\"%~dp0held\"\r\n",
    )
    .unwrap();
    let held = npm.join("held").display().to_string();
    let script = format!(
        "$env:GOAT2_PROVIDER_PROBE_SECS='5'\n{diagnosis}\n$f='{held}';Test-Path $f\n\
         1..100|ForEach-Object{{if(Test-Path $f){{Remove-Item $f -ErrorAction SilentlyContinue;Start-Sleep -Milliseconds 100}}}}\nTest-Path $f"
    );
    let run = run_in_windows_powershell(&script, dir.path(), &[npm], default);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("pi.cmd\t0\tno answer within 5 s"),
        "{run:?}"
    );
    assert!(
        stdout.ends_with("True\r\nFalse\r\n"),
        "the ping still runs: {run:?}"
    );
}

/// #4763: through the goat2-host.cmd shim cmd.exe splits an & in an argument (C:\Users\R&D); the service
/// commands run the goat2-host.exe a marked shim names, and a foreign shim is reported, not bypassed.
#[test]
fn service_commands_run_the_exe_the_marked_shim_names() {
    // The detached activation fits cmd.exe's command line with a long non-ASCII data dir (84
    // characters; about 260 fit, MAX_PATH).
    let long = format!(r"D:\{}", "데이터 폴더 ".repeat(12));
    let activation = super::Platform::Windows
        .activation_command(&long, &"ab".repeat(16))
        .unwrap();
    assert!(activation.len() < 8000, "{}", activation.len());
    let cmd = super::Platform::Windows
        .service_command("status", r"C:\Users\R&D\.goat2")
        .unwrap();
    let service = script(&cmd);
    assert!(
        service.contains(r"$d='C:\Users\R&D\.goat2';") && service.contains("--data-dir $d\n"),
        "{service}"
    );
    assert!(
        service.contains("@rem GOAT2-HOST INSTALLER SHIM v1"),
        "{service}"
    );
    assert!(service.contains(r"\goat2-host\.exe"), "{service}");
    assert!(service.contains("is not a GOAT 2 launcher"), "{service}");
    assert!(
        service.contains("Get-Command goat2-host.exe -CommandType Application "),
        "{service}"
    );
    assert!(!service.contains("ExternalScript"), "{service}");
}

/// #4763: the Windows activation runs outside the SSH session and leaves a receipt, as on POSIX: a
/// session that closes when the host restarts is proven by the receipt (exit 0 succeeds, any other
/// code fails with it), never assumed.
#[tokio::test]
async fn a_closed_session_during_the_windows_activation_is_proven_by_its_receipt() {
    for (receipt, ready) in [
        ("ACTIVATION_CODE=0\r\n", true),
        ("ACTIVATION_CODE=1\r\n", false),
    ] {
        let remote = Remote::default();
        remote.answer(1, "", CMD_ERROR);
        remote.ok(&windows_probe("AMD64", SHIM, "0.4.0", "yes"));
        remote.stage();
        remote.ok("Installed 0.5.0\r\n");
        remote.ok("");
        remote.answer(255, "", "Connection to win closed by remote host.\r\n");
        remote.ok("HTTP_STATUS=200\r\nHEALTH_BODY={\"version\":\"0.5.0\"}\r\nVERSION=0.5.0\r\n");
        remote.ok(receipt);
        remote.ok(&diag());
        let req = SshHostPrepareRequest {
            base_url: Some(BASE_URL.into()),
            version: Some("0.5.0".into()),
            ..request()
        };
        let res = prepare_host_with_config(&remote, &req, &config()).await;
        if ready {
            assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
        } else {
            assert_eq!(res.status, SshHostPrepareStatus::Failed, "{res:?}");
            assert_eq!(res.stage, SshHostPrepareStage::ServiceStart);
            assert!(res.error.unwrap().contains("exit 1"));
        }
        let calls = remote.calls();
        let activation = script(&calls[5]);
        for needle in ["Win32_Process", "activate.ps1", "activation", "code.tmp"] {
            assert!(
                activation.contains(needle),
                "activation lacks {needle}: {activation}"
            );
        }
        let read = script(&calls[7]);
        assert!(read.contains("ACTIVATION_CODE="), "{read}");
    }
}

#[tokio::test]
async fn an_installed_healthy_windows_host_with_a_join_code_joins_through_goat2_pen() {
    let secret = "pen-join-ready-win-1234";
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", SHIM, "0.4.0", "yes"));
    remote.ok("joined\r\n");
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        join_code: Some(secret.into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    let calls = remote.calls();
    assert_eq!(calls.len(), 4);
    let join = script(&calls[2]);
    for needle in [
        "goat2-pen.exe".to_owned(),
        "identity --json goat2-installer-probe".to_owned(),
        "GOAT2_PEN_HOME".to_owned(),
        // Only a node outside ~\.goat2 (links followed) is given its own ssh folder.
        "if((Resolve-GoatFolder $d) -ine (Resolve-GoatFolder (Join-Path $HOME '.goat2'))){$env:GOAT2_PEN_SSH_DIR=Join-Path $env:GOAT2_PEN_HOME 'ssh'}"
            .to_owned(),
        format!("join '{secret}'"),
    ] {
        assert!(join.contains(&needle), "join lacks {needle}: {join}");
    }
    assert!(remote.uploads().is_empty());

    // A refused join fails closed with the code redacted.
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", SHIM, "0.4.0", "yes"));
    remote.answer(1, "", &format!("join rejected for {secret}"));
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Install);
    assert!(!res.error.unwrap().contains(secret));
}

#[tokio::test]
async fn unsupported_hosts_still_fail_closed() {
    // A POSIX host with an unsupported OS: no PowerShell probe.
    let remote = Remote::default();
    remote.ok("OS=FreeBSD\nARCH=amd64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    let res = prepare_host_with_config(&remote, &request(), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Probe);
    assert!(
        res.error
            .unwrap()
            .contains("unsupported remote OS: FreeBSD")
    );
    assert_eq!(remote.calls().len(), 1);

    // Neither sh nor PowerShell answers: the POSIX failure stands.
    let remote = Remote::default();
    remote.answer(2, "", "sh: syntax error: broken shell\n");
    remote.answer(127, "", "sh: 1: powershell.exe: not found\n");
    let res = prepare_host_with_config(&remote, &request(), &config()).await;
    assert_eq!(res.stage, SshHostPrepareStage::Probe);
    let err = res.error.unwrap();
    assert!(
        err.contains("broken shell") && !err.contains("powershell"),
        "{err}"
    );
    assert_eq!(res.os, None);

    // A constrained PowerShell, an unsupported CPU, and an unwritable install folder are refused before any upload.
    for (probe, want) in [
        (
            windows_probe("AMD64", "", "", "no").replace("FullLanguage", "ConstrainedLanguage"),
            "Constrained Language",
        ),
        (
            windows_probe("x86", "", "", "no"),
            "unsupported remote architecture: x86",
        ),
        (
            windows_probe("AMD64", "", "", "no").replace("WRITABLE=yes", "WRITABLE=no"),
            "goat2-host",
        ),
    ] {
        let remote = Remote::default();
        remote.answer(1, "", CMD_ERROR);
        remote.ok(&probe);
        let req = SshHostPrepareRequest {
            base_url: Some(BASE_URL.into()),
            ..request()
        };
        let res = prepare_host_with_config(&remote, &req, &config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Probe);
        let err = res.error.unwrap();
        assert!(err.contains(want), "{want}: {err}");
        assert_eq!(remote.calls().len(), 2);
        assert!(remote.uploads().is_empty());
    }
}

/// Windows PowerShell 5.1 reads a script file without a byte order mark in the ANSI code page: the uploaded
/// installer must stay ASCII to mean the same on every Windows host.
#[test]
fn the_embedded_windows_installer_is_ascii() {
    assert!(super::DEFAULT_WINDOWS_INSTALL_SCRIPT.is_ascii());
    assert_eq!(super::DEFAULT_WINDOWS_INSTALL_SCRIPT, PS1);
}

/// #4763: the installer passes user paths literally ([ and ] are wildcards to -Path), keeps the user
/// Path's REG_EXPAND_SZ entries unexpanded, refuses zip entries that are alternate data streams or
/// reparse points, and retries the moves a scanner briefly blocks. PowerShell does not run here, so
/// the script's text is checked.
#[test]
fn the_installer_uses_literal_paths_the_raw_user_path_and_lock_retries() {
    for line in PS1.lines() {
        let code = line.trim_start();
        if code.starts_with('#') {
            continue;
        }
        for wildcard in ["New-Item", "Get-ChildItem -Path", "Expand-Archive"] {
            assert!(!code.contains(wildcard), "{wildcard} in: {line}");
        }
        assert!(
            !code.contains("SetEnvironmentVariable('Path'")
                && !code.contains("GetEnvironmentVariable('Path'"),
            "the user Path goes through the registry: {line}"
        );
    }
    for needle in [
        "DoNotExpandEnvironmentNames",
        "RegistryValueKind]::ExpandString",
        "$entry.FullName.Contains(':')",
        "($entry.ExternalAttributes -band 0x400)",
        "function Invoke-LockRetry",
        "Invoke-LockRetry { Move-Item -LiteralPath $stage -Destination $target }",
    ] {
        assert!(PS1.contains(needle), "installer lacks {needle}");
    }
    // Every shim swap (goat2-host, goat2, goat2-pen) runs under the retry.
    let swaps: Vec<&str> = PS1
        .lines()
        .filter(|l| l.contains("[IO.File]::Replace("))
        .collect();
    assert_eq!(swaps.len(), 2, "{swaps:?}");
    for swap in swaps {
        assert!(swap.contains("Invoke-LockRetry"), "{swap}");
    }
}

/// A wrapper on the Windows host that echoes the command it ran puts the whole EncodedCommand in the error; the
/// payload decodes to the join code, so no part of it may reach the result (review of the Windows slice, P1).
#[tokio::test]
async fn an_echoed_encoded_install_command_never_carries_the_join_code_out() {
    let secret = "pen-join-win-secret-8888";
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    remote.with(|cmd| SshExecOutput {
        exit_code: 1,
        stdout: String::new(),
        stderr: format!("wrapper: command failed: {cmd}\r\n"),
    });
    remote.ok(""); // cleanup
    let req = SshHostPrepareRequest {
        base_url: Some(BASE_URL.into()),
        join_code: Some(secret.into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    let text = serde_json::to_string(&res).unwrap();
    assert!(!text.contains(secret), "plain join code: {text}");
    // Decode every base64-looking run that is left and check none holds the code.
    for run in text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))) {
        if run.len() < 16 {
            continue;
        }
        for start in 0..4 {
            let Some(slice) = run.get(start..) else {
                continue;
            };
            let usable = slice.len() / 4 * 4;
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&slice[..usable]) {
                for offset in 0..2 {
                    let units: Vec<u16> = bytes
                        .get(offset..)
                        .unwrap_or_default()
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    let decoded = String::from_utf16_lossy(&units);
                    assert!(
                        !decoded.contains(secret),
                        "join code decodable from the result: {run}"
                    );
                }
            }
        }
    }
}

/// The Pen identity read names the node goat2-host supervises, not an inherited GOAT2_PEN_HOME (Windows slice P2).
#[test]
fn the_windows_identity_read_sets_the_data_dirs_pen_home() {
    let cmd = super::pen_identity_command("~/.goat2").unwrap();
    let s = script(&cmd);
    let set = s
        .find("$env:GOAT2_PEN_HOME=Join-Path (Join-Path $HOME '.goat2') 'pen'")
        .expect(&s);
    assert!(set < s.find("identity --json").unwrap(), "{s}");
}

fn nightly_feed_tag(
    _feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async { Ok("goat2-v0.1.0-nightly.20261212.2".to_owned()) })
}

/// Live Nightly report 2026-12-12: a Windows host joined from the Nightly feed without a version gets the repository's
/// releases base and the tag the feed names, as a POSIX host does (host_prepare/run.rs).
#[tokio::test]
async fn nightly_host_feed_without_a_version_pins_its_tag_on_windows() {
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "no"));
    remote.stage();
    remote.ok(&format!("Installed\r\n{SERVICE_RUNNING_CONFIRMATION}\r\n"));
    remote.ok(""); // cleanup
    remote.ok("HTTP_STATUS=0\r\n");
    remote.ok("HTTP_STATUS=200\r\nVERSION=0.1.0-nightly.20261212.2\r\n");
    remote.ok(&diag());
    let req = SshHostPrepareRequest {
        base_url: Some(
            "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json"
                .into(),
        ),
        ..request()
    };
    let cfg = SshHostPrepareConfig {
        release_feed_tag: nightly_feed_tag,
        ..config()
    };
    let res = prepare_host_with_config(&remote, &req, &cfg).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    let calls = remote.calls();
    let install = script(&calls[3]);
    assert!(
        install.contains("-BaseUrl 'https://github.com/goat-si/goat2-releases/releases/download'"),
        "{install}"
    );
    assert!(
        install.contains("-Version 'goat2-v0.1.0-nightly.20261212.2'"),
        "{install}"
    );
    assert!(!install.contains(".json"), "{install}");
}

#[test]
fn windows_cleanup_rejects_unsafe_staging_dir_names() {
    for bad in [
        "",
        ".",
        "..",
        "\\",
        "/",
        r"C:\Windows",
        ".goat2-prepare-short",
        ".goat2-prepare-ZZZZZZZZZZZZZZZZ",
        r".goat2-prepare-0123456789abcdef\..\other",
        ".goat2-prepare-0123456789abcdef/",
    ] {
        assert!(
            super::Platform::Windows.cleanup_command(bad).is_err(),
            "Windows cleanup_command must reject {bad:?}"
        );
    }

    let ok = super::Platform::Windows
        .cleanup_command(".goat2-prepare-0123456789abcdef")
        .expect("valid Windows staging dir name must be accepted");
    assert!(script(&ok).contains("Remove-Item -LiteralPath"));
}

/// Runs a generated command in the Windows PowerShell of this machine with a closed environment: %LOCALAPPDATA% is
/// <dir>\local and PATH is path plus System32. pathext None leaves PATHEXT unset.
#[cfg(windows)]
fn run_in_windows_powershell(
    script: &str,
    dir: &Path,
    path: &[std::path::PathBuf],
    pathext: Option<&str>,
) -> std::process::Output {
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let system32 = Path::new(&system_root).join("System32");
    let command = super::powershell_command(script).unwrap();
    let mut run =
        std::process::Command::new(system32.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    run.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        command.strip_prefix(PS_PREFIX).unwrap(),
    ])
    .env_clear()
    .env("SystemRoot", &system_root)
    .env(
        "SystemDrive",
        std::env::var_os("SystemDrive").expect("SystemDrive"),
    )
    .env("ComSpec", system32.join("cmd.exe"))
    .env("OS", "Windows_NT")
    .env("PROCESSOR_ARCHITECTURE", "AMD64")
    .env(
        "PATH",
        std::env::join_paths(path.iter().chain([&system32])).unwrap(),
    )
    .env("TEMP", dir)
    .env("TMP", dir)
    .env("USERPROFILE", dir)
    .env("LOCALAPPDATA", dir.join("local"))
    .env("GOAT2_PROVIDER_PROBE_SECS", "60");
    if let Some(pathext) = pathext {
        run.env("PATHEXT", pathext);
    }
    run.output().unwrap()
}

/// The script of a generated command without the prologue that [super::powershell_command] adds.
#[cfg(windows)]
fn body(cmd: &str) -> String {
    script(cmd)
        .strip_prefix(super::PROLOGUE)
        .expect("every script starts with the prologue")
        .to_owned()
}

/// goat2-releases#3: the probe kept the language mode in $m, and the launcher lookup in the middle of the same script
/// put its regex match into $m. Every host with the goat2-host.cmd launcher then read as Constrained Language Mode.
/// Runs the real probe in this machine's PowerShell: Full Language with no launcher, a good one and a foreign one, and
/// a session that really is constrained.
#[cfg(windows)]
#[test]
fn the_probe_reports_the_real_language_mode_whatever_launcher_is_installed() {
    let probe = body(&super::build_probe_command(1).unwrap());
    let shim = "@rem GOAT2-HOST INSTALLER SHIM v1\r\n@echo off\r\n\"%~dp0..\\versions\\1.0.0\\goat2-host.exe\" %*\r\n";
    for launcher in [None, Some(shim), Some("@echo another tool\r\n")] {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(r"local\goat2-host\bin");
        std::fs::create_dir_all(&bin).unwrap();
        if let Some(text) = launcher {
            std::fs::write(bin.join("goat2-host.cmd"), text).unwrap();
        }
        let ask = |script: &str| {
            let run =
                run_in_windows_powershell(script, dir.path(), &[], Some(".COM;.EXE;.BAT;.CMD"));
            assert!(run.status.success(), "{launcher:?}: {run:?}");
            String::from_utf8(run.stdout).unwrap()
        };
        let full = ask(&probe);
        let info = super::parse_probe_output(&full, None)
            .unwrap_or_else(|e| panic!("{launcher:?}: {e}\n{full}"));
        assert_eq!((info.os.as_str(), info.arch.as_str()), ("windows", "x64"));

        let constrained = ask(&format!(
            "$ExecutionContext.SessionState.LanguageMode='ConstrainedLanguage'\n{probe}"
        ));
        assert_eq!(
            super::parse_probe_output(&constrained, None).unwrap_err(),
            super::CONSTRAINED,
            "{launcher:?}: {constrained}"
        );
    }
}

/// Only a reported ConstrainedLanguage is named as Constrained Language Mode. A probe that lost the value says so.
#[test]
fn a_probe_without_a_language_mode_is_not_called_constrained() {
    let answer = windows_probe("AMD64", SHIM, "0.4.0", "yes");
    let with = |mode: &str| {
        super::parse_probe_output(&answer.replace("LANGUAGE=FullLanguage", mode), None).unwrap_err()
    };
    assert_eq!(with("LANGUAGE=ConstrainedLanguage"), super::CONSTRAINED);
    for lost in [
        "LANGUAGE=",
        "",
        r#"LANGUAGE="%~dp0..\versions\0.4.0\goat2-host.exe" %*"#,
    ] {
        let why = with(lost);
        assert!(!why.contains("Constrained"), "{lost:?}: {why}");
        assert!(why.contains("language mode"), "{lost:?}: {why}");
    }
    assert!(with("LANGUAGE=RestrictedLanguage").contains("RestrictedLanguage"));
}

/// A command that embeds a launcher lookup must not keep a value of its own in a variable the lookup sets
/// (goat2-releases#3): what the script assigned before the lookup is still there after it.
#[test]
fn launcher_lookups_never_overwrite_a_variable_of_the_script_around_them() {
    let assigned = |text: &str| -> std::collections::BTreeSet<String> {
        regex::Regex::new(r"\$([A-Za-z]+)=")
            .unwrap()
            .captures_iter(text)
            .map(|c| c[1].to_ascii_lowercase())
            .collect()
    };
    let windows = super::Platform::Windows;
    let run_id = "ab".repeat(16);
    for (name, cmd) in [
        ("probe", super::build_probe_command(3773)),
        ("health", super::health_command(3773)),
        ("service", windows.service_command("status", "~/.goat2")),
        (
            "activation",
            windows.activation_command("~/.goat2", &run_id),
        ),
        ("join", windows.pen_join_command("code", "~/.goat2")),
        ("identity", super::pen_identity_command("~/.goat2")),
    ] {
        let text = script(&cmd.unwrap());
        let (before, lookup) = [super::FIND_HOST, super::FIND_PEN]
            .into_iter()
            .find_map(|lookup| text.split_once(lookup).map(|(before, _)| (before, lookup)))
            .unwrap_or_else(|| panic!("{name} embeds no lookup: {text}"));
        let (before, lookup) = (assigned(before), assigned(lookup));
        let shared: Vec<_> = before.intersection(&lookup).collect();
        assert!(
            shared.is_empty(),
            "{name}: the lookup overwrites {shared:?}"
        );
    }
}

/// goat2-releases#3: npm writes opencode (for sh) and opencode.cmd side by side. Windows cannot start the first, but
/// Get-Command lists it as an application: before the .cmd when an earlier PATH folder holds only an sh script of that
/// name, and alone when the session has no PATHEXT. The diagnosis names and runs the .cmd in each case.
#[cfg(windows)]
#[test]
fn the_provider_diagnosis_picks_the_npm_cmd_launcher_over_the_sh_script_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let npm = dir.path().join("npm-global");
    let sh_only = dir.path().join("sh-only");
    for folder in [&npm, &sh_only] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("opencode"), "#!/bin/sh\nexec node \"$0\"\n").unwrap();
    }
    std::fs::write(npm.join("opencode.cmd"), "@echo 1.19.6\r\n").unwrap();
    std::fs::write(npm.join("opencode.ps1"), "Write-Output 'ps1'\r\n").unwrap();
    std::fs::write(sh_only.join("pi"), "#!/bin/sh\n").unwrap();
    let diagnosis = body(
        &super::Platform::Windows
            .provider_diagnosis_command()
            .unwrap(),
    );
    let default = Some(".COM;.EXE;.BAT;.CMD");
    for (path, pathext) in [
        (vec![npm.clone()], default),
        (vec![sh_only.clone(), npm.clone()], default),
        (vec![sh_only.clone(), npm.clone()], None),
    ] {
        let run = run_in_windows_powershell(&diagnosis, dir.path(), &path, pathext);
        assert!(run.status.success(), "{run:?}");
        let stdout = String::from_utf8_lossy(&run.stdout);
        let line = |cli: &str| {
            stdout
                .lines()
                .find(|l| l.starts_with(&format!("PROVIDER\t{cli}\t")))
                .unwrap_or_else(|| panic!("{cli}: {stdout}"))
        };
        assert_eq!(
            line("opencode"),
            format!(
                "PROVIDER\topencode\t1\t{}\t1\t1.19.6",
                npm.join("opencode.cmd").display()
            ),
            "{path:?} {pathext:?}"
        );
        assert_eq!(line("pi"), "PROVIDER\tpi\t0\t\t0\tnot installed");
    }
}

/// goat2-releases#3: the 120 s install limit ended the ssh although the host went on to start. The host is asked
/// before the timeout is reported: without a join code a host that answers is ready; with one its health proves only
/// the service, so the result stays a timeout that says the host is healthy, and the caller checks the fleet.
#[tokio::test]
async fn an_install_that_timed_out_is_checked_on_the_host_before_it_fails() {
    let secret = "pen-join-late-win-5151";
    for (join_code, healthy) in [(None, true), (Some(secret), true), (None, false)] {
        let remote = Remote::default();
        remote.answer(1, "", CMD_ERROR);
        remote.ok(&windows_probe("AMD64", "", "", "no"));
        remote.stage();
        remote.time_out("120s");
        let config = if healthy {
            remote.ok("HTTP_STATUS=0\r\n");
            remote
                .ok("HTTP_STATUS=200\r\nHEALTH_BODY={\"version\":\"0.6.0\"}\r\nVERSION=0.6.0\r\n");
            config()
        } else {
            remote.ok("HTTP_STATUS=0\r\n");
            SshHostPrepareConfig {
                health_wait_timeout: Duration::ZERO,
                ..config()
            }
        };
        remote.ok(""); // cleanup, only after the host was asked
        if healthy && join_code.is_none() {
            remote.ok("HTTP_STATUS=200\r\nVERSION=0.6.0\r\n"); // the health wait every install ends with
            remote.ok(&diag());
        }
        let req = SshHostPrepareRequest {
            base_url: Some(BASE_URL.into()),
            version: Some("0.6.0".into()),
            join_code: join_code.map(str::to_owned),
            ..request()
        };
        let res = prepare_host_with_config(&remote, &req, &config).await;
        let calls = remote.calls();
        assert!(script(&calls[4]).contains("/health"), "{calls:#?}");
        assert!(remote.queue.lock().unwrap().is_empty(), "{res:?}");
        assert_eq!(res.server_healthy, healthy, "{res:?}");
        if healthy && join_code.is_none() {
            assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
            assert_eq!(res.version.as_deref(), Some("0.6.0"));
        } else {
            assert_eq!(res.status, SshHostPrepareStatus::Failed, "{res:?}");
            assert_eq!(res.stage, SshHostPrepareStage::Install);
            assert!(
                res.error.unwrap().contains("timed out after 120s"),
                "the install's own reason stays"
            );
        }
    }
}

/// A host that already answered before the install proves nothing about the install that timed out.
#[tokio::test]
async fn a_host_that_was_healthy_before_the_install_does_not_excuse_its_timeout() {
    let remote = Remote::default();
    remote.answer(1, "", CMD_ERROR);
    remote.ok(&windows_probe("AMD64", "", "", "yes"));
    remote.stage();
    remote.time_out("120s");
    remote.ok(""); // cleanup
    let req = SshHostPrepareRequest {
        base_url: Some(BASE_URL.into()),
        version: Some("0.6.0".into()),
        ..request()
    };
    let res = prepare_host_with_config(&remote, &req, &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed, "{res:?}");
    assert_eq!(res.stage, SshHostPrepareStage::Install);
    assert!(!res.server_healthy, "{res:?}");
}
