//! Headless SSH host preparation (`ssh_host_prepare` / `ssh.host_prepare`).
//!
//! Prepares a remote macOS, Linux or native Windows (OpenSSH) host over non-interactive SSH
//! (`BatchMode=yes`, key-based auth only): validates inputs, probes OS/arch/existing installation,
//! stages and SHA-256-verifies the release artifact or delegates to a validated release base URL,
//! runs `install-goat2-server.sh` (`install-goat2-server.ps1` on Windows, see [windows]), ensures
//! the host service is running, waits for HTTP 200 on `/health`, and diagnoses installed provider
//! CLIs.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ProviderCliDiagnosis, SshHostPrepareResult, SshHostPrepareStage, SshHostPrepareStatus,
};
use goat2_secret_redaction::{redact_exact_needles, redact_text};
use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};
use uuid::Uuid;

/// Default remote data directory when not specified in [`SshHostPrepareRequest`].
pub const DEFAULT_DATA_DIR: &str = "~/.goat2";

/// Default local health-check port on the remote host when not specified.
pub const DEFAULT_PORT: u16 = 3773;

/// Embedded fallback copy of `scripts/install-goat2-server.sh`.
pub const DEFAULT_INSTALL_SCRIPT: &str =
    include_str!("../../../../scripts/install-goat2-server.sh");

/// Provider CLIs probed in [`SshHostPrepareStage::ProviderDiagnosis`].
pub const PROVIDER_CLIS: [&str; 7] = ["codex", "claude", "agy", "cursor", "opencode", "pi", "ocx"];

const MAX_HOST_ALIAS_BYTES: usize = 256;
const MAX_JOIN_CODE_BYTES: usize = 512;
const MAX_VERSION_BYTES: usize = 128;
const MAX_DATA_DIR_BYTES: usize = 512;
const REDACTED_MARKER: &str = "[REDACTED]";
/// Most bytes of a remote (or local) command's output an error keeps (GOAT 1 #3262, P0-01.5).
pub(crate) const MAX_COMMAND_OUTPUT_DETAIL_BYTES: usize = 2048;
/// Most bytes of a failed result's error: a label and one [MAX_COMMAND_OUTPUT_DETAIL_BYTES] detail.
const MAX_ERROR_BYTES: usize = MAX_COMMAND_OUTPUT_DETAIL_BYTES + 256;
const JOIN_REDACT_REPLACEMENT: &str = "$1[REDACTED]";
const SERVICE_RUNNING_CONFIRMATION: &str = "Service status confirms a running service-owned host.";

static PEM_PRIVATE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
    )
    .expect("PEM private key regex is valid")
});

/// A long base64 run, such as a PowerShell -EncodedCommand payload that holds a join code in reversible UTF-16LE:
/// removed from any output whenever a join code is in play (review of the Windows slice, P1).
static LONG_BASE64_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/]{80,}={0,2}").expect("long base64 regex is valid"));

static JOIN_ARG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(--join(?:=|[ \t]+))(?:'[^']*'|"[^"]*"|[^\s]+)"#)
        .expect("--join redaction regex is valid")
});

/// Input parameters for preparing a remote host over SSH.
#[derive(Clone, Default)]
pub struct SshHostPrepareRequest {
    pub host: String,
    pub archive: Option<PathBuf>,
    pub binary: Option<PathBuf>,
    pub sha256: Option<String>,
    pub base_url: Option<String>,
    pub version: Option<String>,
    pub data_dir: Option<String>,
    pub join_code: Option<String>,
    pub port: Option<u16>,
    pub force_upgrade: bool,
}

impl fmt::Debug for SshHostPrepareRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshHostPrepareRequest")
            .field("host", &self.host)
            .field("archive", &self.archive)
            .field("binary", &self.binary)
            .field("sha256", &self.sha256)
            .field("base_url", &self.base_url)
            .field("version", &self.version)
            .field("data_dir", &self.data_dir)
            .field(
                "join_code",
                &self.join_code.as_ref().map(|_| REDACTED_MARKER),
            )
            .field("port", &self.port)
            .field("force_upgrade", &self.force_upgrade)
            .finish()
    }
}

/// Timeouts and installer configuration for [`prepare_host_with_config`].
#[derive(Debug, Clone)]
pub struct SshHostPrepareConfig {
    pub command_timeout: Duration,
    pub transfer_timeout: Duration,
    pub install_timeout: Duration,
    pub health_wait_timeout: Duration,
    pub health_poll_interval: Duration,
    pub install_script_source: Option<String>,
}

/// How long [prepare_host_with_config] can take at worst to upgrade a host from a release URL (no
/// uploaded artifact): both probes, staging folder, installer upload, install, cleanup, activation,
/// the health wait plus its last attempt, up to two reads of the activation's receipt, and the
/// provider diagnosis.
impl SshHostPrepareConfig {
    pub fn worst_case_release_upgrade(&self) -> Duration {
        self.command_timeout * 9
            + self.transfer_timeout
            + self.install_timeout
            + self.health_wait_timeout
    }
}

impl Default for SshHostPrepareConfig {
    fn default() -> Self {
        Self {
            command_timeout: Duration::from_secs(30),
            transfer_timeout: Duration::from_secs(120),
            install_timeout: Duration::from_secs(120),
            // An upgrade through the installer's keepalive waits for its next check (30 s).
            health_wait_timeout: Duration::from_secs(60),
            health_poll_interval: Duration::from_millis(500),
            install_script_source: Some(DEFAULT_INSTALL_SCRIPT.to_owned()),
        }
    }
}

/// Output captured from a remote SSH command execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Transport-level failure while running SSH or SCP.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshTransportError {
    #[error("SSH authentication failed: {0}")]
    AuthFailed(String),
    #[error("SSH host unreachable: {0}")]
    Unreachable(String),
    #[error("SSH operation timed out: {0}")]
    TimedOut(String),
    #[error("SSH transport I/O error: {0}")]
    Io(String),
    /// The OpenSSH client GOAT must use is not installed (Windows: the "OpenSSH Client" optional feature).
    #[error("{0}")]
    ClientMissing(String),
}

/// Injectable non-interactive SSH command and file-upload transport.
#[async_trait]
pub trait SshTransport: Send + Sync + 'static {
    async fn exec(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout_duration: Duration,
    ) -> Result<SshExecOutput, SshTransportError>;

    async fn upload_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
    ) -> Result<(), SshTransportError>;

    /// This transport with extra `-o` options on every ssh and scp (Add a machine: the host-key pin and the
    /// flattened jump route), or None when it takes none (test doubles).
    fn with_options(&self, _options: Vec<String>) -> Option<std::sync::Arc<dyn SshTransport>> {
        None
    }
}

/// Production [`SshTransport`] backed by OpenSSH `ssh` and `scp` in strict `BatchMode=yes`, never through a shared
/// connection (`ControlMaster=no`, `ControlPath=none`), so every run checks the host key itself.
#[derive(Debug, Clone, Default)]
pub struct ProcessSshTransport {
    /// Extra arguments (`-o key=value` pairs) placed before the destination.
    pub extra: Vec<String>,
    /// Where the ssh and scp programs are found.
    pub client: super::host_key::OpenSshClient,
    /// The home whose GOAT files are secured before each start ([super::pin::secure_all]); None: the person's.
    pub home: Option<std::path::PathBuf>,
}

impl ProcessSshTransport {
    /// The ssh arguments of [SshTransport::exec]: batch, keys only, strict host keys, never a shared connection,
    /// then the extra options and the destination.
    pub fn exec_args(&self, host: &str, remote_cmd: &str) -> Vec<String> {
        let mut args: Vec<String> = [
            "-o",
            "BatchMode=yes",
            "-o",
            "PasswordAuthentication=no",
            "-o",
            "KbdInteractiveAuthentication=no",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=2",
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPath=none",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        args.extend(self.extra.iter().cloned());
        args.extend(["--".to_owned(), host.to_owned(), remote_cmd.to_owned()]);
        args
    }

    /// The scp arguments of [SshTransport::upload_file], with the same floor and extra options.
    pub fn scp_args(&self, local_path: &Path, scp_target: &str) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = [
            "-B",
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "PasswordAuthentication=no",
            "-o",
            "KbdInteractiveAuthentication=no",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPath=none",
        ]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();
        args.extend(self.extra.iter().map(std::ffi::OsString::from));
        args.push("--".into());
        args.push(local_path.into());
        args.push(scp_target.into());
        args
    }
}

#[async_trait]
impl SshTransport for ProcessSshTransport {
    fn with_options(&self, options: Vec<String>) -> Option<std::sync::Arc<dyn SshTransport>> {
        let mut extra = self.extra.clone();
        extra.extend(options);
        Some(std::sync::Arc::new(Self {
            extra,
            client: self.client.clone(),
            home: self.home.clone(),
        }))
    }

    async fn exec(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout_duration: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        super::pin::secure_all_in(self.home.as_deref()).map_err(SshTransportError::Io)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(self.client.program("ssh")?);
        cmd.no_console_window();
        cmd.args(self.exec_args(host, remote_cmd))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| SshTransportError::Io(format!("failed to spawn ssh: {e}")))?;

        let output = timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                SshTransportError::TimedOut(format!(
                    "ssh command on '{host}' timed out after {}s",
                    timeout_duration.as_secs()
                ))
            })?
            .map_err(|e| SshTransportError::Io(format!("ssh wait failed: {e}")))?;

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

        // Exit 255 is classified by the caller ([exec_on]), which knows the join code to redact.
        Ok(SshExecOutput {
            exit_code,
            stdout,
            stderr,
        })
    }

    async fn upload_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
    ) -> Result<(), SshTransportError> {
        let scp_target = format_scp_target(host, remote_path);
        super::pin::secure_all_in(self.home.as_deref()).map_err(SshTransportError::Io)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(self.client.program("scp")?);
        cmd.no_console_window();
        cmd.args(self.scp_args(local_path, &scp_target))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| SshTransportError::Io(format!("failed to spawn scp: {e}")))?;

        let output = timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                SshTransportError::TimedOut(format!(
                    "scp upload to '{host}' timed out after {}s",
                    timeout_duration.as_secs()
                ))
            })?
            .map_err(|e| SshTransportError::Io(format!("scp wait failed: {e}")))?;

        if output.status.success() {
            return Ok(());
        }

        let exit_code = output.status.code().unwrap_or(-1);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Err(classify_scp_failure(exit_code, &stderr))
    }
}

/// Validates an SSH host alias or target (`alias`, `user@host`, IPv4, `[ipv6]`).
///
/// Rejects empty values, values exceeding 255 bytes, leading `-`, any whitespace, control
/// characters, and all shell metacharacters.
pub fn validate_ssh_host_alias(raw: &str) -> Result<String, String> {
    if raw.as_bytes().iter().any(u8::is_ascii_control) {
        return Err("SSH host contains disallowed control characters".into());
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SSH host must not be empty".into());
    }
    if trimmed.len() > MAX_HOST_ALIAS_BYTES {
        return Err(format!(
            "SSH host exceeds maximum length of {MAX_HOST_ALIAS_BYTES} bytes"
        ));
    }
    if trimmed.starts_with('-') {
        return Err("SSH host must not start with '-'".into());
    }
    if !trimmed.bytes().all(is_allowed_host_byte) {
        return Err("SSH host contains disallowed characters".into());
    }

    let host_part = match trimmed.split_once('@') {
        Some((user, rest)) => {
            if rest.contains('@') {
                return Err("SSH host must contain at most one '@'".into());
            }
            if user.is_empty() {
                return Err("SSH user before '@' must not be empty".into());
            }
            if user.starts_with('-') {
                return Err("SSH user must not start with '-'".into());
            }
            if !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err("SSH user contains disallowed characters".into());
            }
            rest
        }
        None => trimmed,
    };

    if host_part.is_empty() {
        return Err("SSH host part must not be empty".into());
    }
    if host_part.starts_with('-') {
        return Err("SSH host part must not start with '-'".into());
    }
    if matches!(host_part, "." | "..") {
        return Err("SSH host part must not be '.' or '..'".into());
    }

    if host_part.contains('[') || host_part.contains(']') {
        let Some(inner) = host_part
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        else {
            return Err("bracketed SSH host must be a valid '[ipv6]' literal".into());
        };
        if inner.is_empty()
            || !inner.contains(':')
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
        {
            return Err("bracketed SSH host must contain a valid IPv6 address".into());
        }
    }

    Ok(trimmed.to_owned())
}

fn is_allowed_host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'[' | b']' | b'-')
}

/// Safely single-quotes an arbitrary string for POSIX `/bin/sh`.
pub fn shell_quote(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Quotes a remote path for POSIX `/bin/sh`, expanding a leading `~` or `~/` to `"$HOME"`.
fn shell_quote_remote_path(path: &str) -> String {
    if path == "~" {
        "\"$HOME\"".to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("\"$HOME\"/{}", shell_quote(rest))
    } else {
        shell_quote(path)
    }
}

/// Redacts `join_code`, `--join` CLI arguments, PEM private key blocks, and standard
/// credential/token patterns before storing diagnostic text in results or logs.
pub fn redact_sensitive(text: &str, join_code: Option<&str>) -> String {
    let mut out = if let Some(code) = join_code.filter(|s| !s.is_empty()) {
        let quoted = shell_quote(code);
        let ps_quoted = windows::ps_quote(code);
        let plain = redact_exact_needles(
            text,
            &[code, quoted.as_str(), ps_quoted.as_str()],
            REDACTED_MARKER,
        );
        LONG_BASE64_RE
            .replace_all(&plain, REDACTED_MARKER)
            .into_owned()
    } else {
        text.to_owned()
    };

    out = PEM_PRIVATE_KEY_RE
        .replace_all(&out, REDACTED_MARKER)
        .into_owned();
    out = JOIN_ARG_RE
        .replace_all(&out, JOIN_REDACT_REPLACEMENT)
        .into_owned();
    redact_text(&out)
}

/// The text of a command's output an error may keep (GOAT 1 #3262, P0-01.5: an error that kept a
/// remote command's raw stdout could carry a valid token). Secrets are removed from the whole
/// output first, then a long output loses its middle, so the start and the end (where commands
/// say what failed) stay and the result is at most [MAX_COMMAND_OUTPUT_DETAIL_BYTES].
pub(crate) fn command_output_detail(output: &str, join_code: Option<&str>) -> String {
    command_output_text(output, join_code, MAX_COMMAND_OUTPUT_DETAIL_BYTES)
}

/// [command_output_detail] with its own bound, for short values read from a command's output
/// (a version, a path) that a result keeps.
pub(crate) fn command_output_text(output: &str, join_code: Option<&str>, max: usize) -> String {
    let redacted = redact_sensitive(output.trim(), join_code);
    cut_middle(redacted.trim(), max)
}

/// `text` when it fits in `max` bytes, else its start and end around a marker, `max` bytes in all.
fn cut_middle(text: &str, max: usize) -> String {
    const CUT: &str = "\n[... output cut ...]\n";
    if text.len() <= max {
        return text.to_owned();
    }
    if max < CUT.len() * 2 {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let keep = max - CUT.len();
    let mut head = keep / 2;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (keep - keep / 2);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}{CUT}{}", &text[..head], &text[tail..])
}

/// Prepares a remote host using [`SshHostPrepareConfig::default`].
pub async fn prepare_host<T: SshTransport + ?Sized>(
    transport: &T,
    request: &SshHostPrepareRequest,
) -> SshHostPrepareResult {
    prepare_host_with_config(transport, request, &SshHostPrepareConfig::default()).await
}

/// End-to-end SSH host preparation orchestrator with injectable transport and config.
pub async fn prepare_host_with_config<T: SshTransport + ?Sized>(
    transport: &T,
    request: &SshHostPrepareRequest,
    config: &SshHostPrepareConfig,
) -> SshHostPrepareResult {
    let mut state = RunState::new(request.host.clone(), request.join_code.clone());

    // Stage 1: Validate
    let validated = match validate_request(request).await {
        Ok(v) => v,
        Err((stage, msg)) => return state.fail(stage, msg),
    };
    state.host = validated.host.clone();

    // Stage 2: Probe (POSIX first; a host whose sh cannot start is asked through PowerShell)
    let probe_cmd = build_probe_command(&validated.data_dir, validated.port);
    let probe_output = match exec_on(
        transport,
        &validated.host,
        &probe_cmd,
        config.command_timeout,
        validated.join_code.as_deref(),
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return state.fail(SshHostPrepareStage::Probe, err.to_string()),
    };
    let (platform, probe) =
        match windows::native_probe(transport, &validated, config, &probe_output).await {
            Some(Ok(info)) => (Platform::Windows, info),
            Some(Err(msg)) => return state.fail(SshHostPrepareStage::Probe, msg),
            None if probe_output.exit_code != 0 => {
                return state.fail(
                    SshHostPrepareStage::Probe,
                    format_exec_failure(
                        "remote host probe",
                        &probe_output,
                        validated.join_code.as_deref(),
                    ),
                );
            }
            None => {
                match parse_probe_output(&probe_output.stdout, validated.join_code.as_deref()) {
                    Ok(info) => (Platform::Posix, info),
                    Err(msg) => return state.fail(SshHostPrepareStage::Probe, msg),
                }
            }
        };
    state.os = Some(probe.os.clone());
    state.arch = Some(probe.arch.clone());
    state.version = probe.installed_version.clone();
    state.server_healthy = probe.healthy;

    let version_matches = match validated.version.as_deref() {
        None | Some("latest") => true,
        Some(target) => probe.installed_version.as_deref() == Some(target),
    };

    let already_ready = probe.installed_bin.is_some()
        && probe.healthy
        && !validated.force_upgrade
        && version_matches;

    if !already_ready {
        if !probe.writable {
            return state.fail(SshHostPrepareStage::Probe, platform.not_writable());
        }

        if validated.artifact.is_none() && validated.base_url.is_none() {
            return state.fail(
                SshHostPrepareStage::Transfer,
                "remote host requires installation or upgrade, but no archive, binary, or base_url was provided",
            );
        }

        // Stage 3: Transfer
        let remote_stage_dir = match platform
            .create_staging_dir(
                transport,
                &validated.host,
                config.command_timeout,
                validated.join_code.as_deref(),
            )
            .await
        {
            Ok(dir) => dir,
            Err(msg) => return state.fail(SshHostPrepareStage::Transfer, msg),
        };
        let cleanup = |stage: &str| {
            let cmd = platform.cleanup_command(stage);
            let host = validated.host.clone();
            let join_code = validated.join_code.clone();
            async move {
                if let Ok(cmd) = cmd {
                    let _ = exec_on(
                        transport,
                        &host,
                        &cmd,
                        config.command_timeout,
                        join_code.as_deref(),
                    )
                    .await;
                }
            }
        };

        let remote_script_path = format!("{remote_stage_dir}/{}", platform.install_script_name());
        let script_source = platform.install_script(config);
        let upload_script_res = upload_script_content(
            transport,
            &validated.host,
            script_source,
            &remote_script_path,
            config.transfer_timeout,
        )
        .await;
        if let Err(msg) = upload_script_res {
            cleanup(&remote_stage_dir).await;
            return state.fail(SshHostPrepareStage::Transfer, msg);
        }

        let staged_artifact = if let Some(ref artifact) = validated.artifact {
            let remote_name = platform.artifact_name(artifact.kind);
            let remote_artifact_path = format!("{remote_stage_dir}/{remote_name}");
            if let Err(err) = transport
                .upload_file(
                    &validated.host,
                    &artifact.path,
                    &remote_artifact_path,
                    config.transfer_timeout,
                )
                .await
            {
                cleanup(&remote_stage_dir).await;
                return state.fail(
                    SshHostPrepareStage::Transfer,
                    format!("failed to upload artifact: {err}"),
                );
            }

            // Stage 4: Verify remote SHA-256 against local expected digest
            let verify_out = match platform.sha256_command(&remote_artifact_path) {
                Ok(verify_cmd) => {
                    exec_on(
                        transport,
                        &validated.host,
                        &verify_cmd,
                        config.command_timeout,
                        validated.join_code.as_deref(),
                    )
                    .await
                }
                Err(msg) => Err(SshTransportError::Io(msg)),
            };
            let verify_out = match verify_out {
                Ok(out) => out,
                Err(err) => {
                    cleanup(&remote_stage_dir).await;
                    return state.fail(
                        SshHostPrepareStage::Verify,
                        format!("remote SHA-256 verification failed: {err}"),
                    );
                }
            };
            if verify_out.exit_code != 0 {
                cleanup(&remote_stage_dir).await;
                return state.fail(
                    SshHostPrepareStage::Verify,
                    format_exec_failure(
                        "remote SHA-256 computation",
                        &verify_out,
                        validated.join_code.as_deref(),
                    ),
                );
            }
            let remote_sha = match parse_remote_sha256(&verify_out.stdout) {
                Ok(hash) => hash,
                Err(msg) => {
                    cleanup(&remote_stage_dir).await;
                    return state.fail(SshHostPrepareStage::Verify, msg);
                }
            };
            if remote_sha != artifact.sha256 {
                cleanup(&remote_stage_dir).await;
                return state.fail(
                    SshHostPrepareStage::Verify,
                    format!(
                        "remote SHA-256 mismatch: expected {}, got {remote_sha}",
                        artifact.sha256
                    ),
                );
            }

            Some((artifact.kind, remote_artifact_path, artifact.sha256.clone()))
        } else {
            None
        };

        // Stage 5: Install
        // An upgrade installs the files only (--no-service): Stage 5b switches the running service.
        let is_upgrade = probe.installed_bin.is_some();
        let install_res = match platform.install_command(
            &remote_script_path,
            staged_artifact.as_ref(),
            &validated,
            is_upgrade,
        ) {
            Ok(install_cmd) => {
                exec_on(
                    transport,
                    &validated.host,
                    &install_cmd,
                    config.install_timeout,
                    validated.join_code.as_deref(),
                )
                .await
            }
            Err(msg) => Err(SshTransportError::Io(msg)),
        };

        // Always clean up remote staging directory after install completes or fails.
        cleanup(&remote_stage_dir).await;

        let install_out = match install_res {
            Ok(out) => out,
            Err(err) => return state.fail(SshHostPrepareStage::Install, err.to_string()),
        };
        if install_out.exit_code != 0 {
            return state.fail(
                SshHostPrepareStage::Install,
                format_exec_failure(
                    "remote installer",
                    &install_out,
                    validated.join_code.as_deref(),
                ),
            );
        }

        // Stage 5b: ServiceStart
        let installer_confirmed_running = install_out.stdout.contains(SERVICE_RUNNING_CONFIRMATION)
            || install_out.stderr.contains(SERVICE_RUNNING_CONFIRMATION);
        // Set when the SSH session closed while the activation ran (its Pen 2 route ends with the
        // host): the activation's run id and the transport error.
        let mut detached: Option<(String, String)> = None;
        // The run id of an activation that answered in the session and left a receipt to remove.
        let mut receipt: Option<String> = None;

        if is_upgrade {
            let run_id = uuid::Uuid::new_v4().simple().to_string();
            let activation = match platform.activation_command(&validated.data_dir, &run_id) {
                Ok(cmd) => {
                    exec_on(
                        transport,
                        &validated.host,
                        &cmd,
                        config.command_timeout,
                        validated.join_code.as_deref(),
                    )
                    .await
                }
                Err(msg) => Err(SshTransportError::Io(msg)),
            };
            match activation {
                Ok(out) if out.exit_code == 0 => {
                    receipt = Some(run_id);
                }
                Ok(out) => {
                    state.server_healthy = false;
                    return state.fail(
                        SshHostPrepareStage::ServiceStart,
                        format_exec_failure(
                            "remote service activation",
                            &out,
                            validated.join_code.as_deref(),
                        ),
                    );
                }
                Err(err) if upgrade::may_be_restart_drop(&err) => {
                    detached = Some((run_id, err.to_string()));
                }
                Err(err) => {
                    state.server_healthy = false;
                    return state.fail(SshHostPrepareStage::ServiceStart, err.to_string());
                }
            }
        } else if !installer_confirmed_running {
            let service_out = match platform.service_command("install", &validated.data_dir) {
                Ok(service_cmd) => {
                    exec_on(
                        transport,
                        &validated.host,
                        &service_cmd,
                        config.command_timeout,
                        validated.join_code.as_deref(),
                    )
                    .await
                }
                Err(msg) => Err(SshTransportError::Io(msg)),
            };
            let service_out = match service_out {
                Ok(out) => out,
                Err(err) => {
                    state.server_healthy = false;
                    return state.fail(SshHostPrepareStage::ServiceStart, err.to_string());
                }
            };
            if service_out.exit_code != 0 {
                state.server_healthy = false;
                return state.fail(
                    SshHostPrepareStage::ServiceStart,
                    format_exec_failure(
                        "remote service install",
                        &service_out,
                        validated.join_code.as_deref(),
                    ),
                );
            }
        }

        // Stage 6: HealthWait
        state.server_healthy = false;
        let health_cmd = match platform.health_command(validated.port) {
            Ok(cmd) => cmd,
            Err(msg) => return state.fail(SshHostPrepareStage::HealthWait, msg),
        };
        let health = wait_for_remote_health(
            transport,
            &validated.host,
            &health_cmd,
            config,
            validated.join_code.as_deref(),
            is_upgrade,
        )
        .await;
        // A closed session proves nothing: only the activation's receipt with exit code 0 does.
        if let Some((run_id, drop)) = &detached {
            if let Err(why) = prove_detached_activation(
                transport,
                &validated.host,
                platform,
                run_id,
                drop,
                &health,
                config,
                validated.join_code.as_deref(),
            )
            .await
            {
                state.server_healthy = false;
                return state.fail(SshHostPrepareStage::ServiceStart, why);
            }
        } else if let Some(run_id) = &receipt {
            // The activation answered in the session; its receipt only needs removing.
            let _ = read_activation_result(
                transport,
                &validated.host,
                platform,
                run_id,
                0,
                config,
                validated.join_code.as_deref(),
            )
            .await;
        }
        match health {
            Ok(reported_version) => {
                state.server_healthy = true;
                if let Some(ver) = reported_version {
                    state.version = Some(ver);
                } else if let Some(requested_ver) = validated.version.as_deref()
                    && requested_ver != "latest"
                {
                    state.version = Some(requested_ver.to_owned());
                }
            }
            Err(msg) => {
                state.server_healthy = false;
                return state.fail(SshHostPrepareStage::HealthWait, msg);
            }
        }
    } else if let Some(ref join_code) = validated.join_code {
        // Host binary and service are already healthy, but caller explicitly requested Pen 2 join.
        let join_cmd = match platform.pen_join_command(join_code, &validated.data_dir) {
            Ok(cmd) => cmd,
            Err(msg) => return state.fail(SshHostPrepareStage::Install, msg),
        };
        let join_out = match exec_on(
            transport,
            &validated.host,
            &join_cmd,
            config.command_timeout,
            validated.join_code.as_deref(),
        )
        .await
        {
            Ok(out) => out,
            Err(err) => return state.fail(SshHostPrepareStage::Install, err.to_string()),
        };
        if join_out.exit_code != 0 {
            return state.fail(
                SshHostPrepareStage::Install,
                format_exec_failure(
                    "remote Pen 2 join",
                    &join_out,
                    validated.join_code.as_deref(),
                ),
            );
        }
    }

    // Stage 7: ProviderDiagnosis
    let diag_cmd = match platform.provider_diagnosis_command() {
        Ok(cmd) => cmd,
        Err(msg) => return state.fail(SshHostPrepareStage::ProviderDiagnosis, msg),
    };
    let diag_out = match exec_on(
        transport,
        &validated.host,
        &diag_cmd,
        config.command_timeout,
        validated.join_code.as_deref(),
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return state.fail(SshHostPrepareStage::ProviderDiagnosis, err.to_string()),
    };
    if diag_out.exit_code != 0 {
        return state.fail(
            SshHostPrepareStage::ProviderDiagnosis,
            format_exec_failure(
                "remote provider diagnosis",
                &diag_out,
                validated.join_code.as_deref(),
            ),
        );
    }

    let providers_diagnosed =
        parse_provider_diagnosis_output(&diag_out.stdout, validated.join_code.as_deref());
    state.providers_diagnosed = providers_diagnosed.clone();

    SshHostPrepareResult {
        host: state.host,
        status: SshHostPrepareStatus::Ready,
        stage: SshHostPrepareStage::Complete,
        version: state.version,
        os: state.os,
        arch: state.arch,
        server_healthy: true,
        providers_diagnosed,
        error: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactKind {
    Archive,
    Binary,
}

#[derive(Debug, Clone)]
struct LocalArtifact {
    kind: ArtifactKind,
    path: PathBuf,
    sha256: String,
}

#[derive(Debug, Clone)]
struct ValidatedRequest {
    host: String,
    artifact: Option<LocalArtifact>,
    sha256: Option<String>,
    base_url: Option<String>,
    version: Option<String>,
    data_dir: String,
    join_code: Option<String>,
    port: u16,
    force_upgrade: bool,
}

struct RunState {
    host: String,
    os: Option<String>,
    arch: Option<String>,
    version: Option<String>,
    server_healthy: bool,
    providers_diagnosed: Vec<ProviderCliDiagnosis>,
    join_code: Option<String>,
}

impl RunState {
    fn new(host: String, join_code: Option<String>) -> Self {
        Self {
            host,
            os: None,
            arch: None,
            version: None,
            server_healthy: false,
            providers_diagnosed: Vec::new(),
            join_code,
        }
    }

    fn fail(&self, stage: SshHostPrepareStage, message: impl AsRef<str>) -> SshHostPrepareResult {
        SshHostPrepareResult {
            host: self.host.clone(),
            status: SshHostPrepareStatus::Failed,
            stage,
            version: self.version.clone(),
            os: self.os.clone(),
            arch: self.arch.clone(),
            server_healthy: self.server_healthy,
            providers_diagnosed: self.providers_diagnosed.clone(),
            error: Some(cut_middle(
                &redact_sensitive(message.as_ref(), self.join_code.as_deref()),
                MAX_ERROR_BYTES,
            )),
        }
    }
}

#[derive(Debug, Clone)]
struct ProbeInfo {
    os: String,
    arch: String,
    installed_bin: Option<String>,
    installed_version: Option<String>,
    healthy: bool,
    writable: bool,
}

struct LocalTempFile {
    path: PathBuf,
}

impl LocalTempFile {
    fn create_with_contents(contents: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("goat2-install-{}.sh", Uuid::new_v4()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .map_err(|e| format!("failed to create temporary installer file: {e}"))?;
        file.write_all(contents.as_bytes())
            .map_err(|e| format!("failed to write temporary installer file: {e}"))?;
        file.flush()
            .map_err(|e| format!("failed to flush temporary installer file: {e}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for LocalTempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

async fn validate_request(
    request: &SshHostPrepareRequest,
) -> Result<ValidatedRequest, (SshHostPrepareStage, String)> {
    let host =
        validate_ssh_host_alias(&request.host).map_err(|e| (SshHostPrepareStage::Validate, e))?;

    let join_code = match request.join_code.as_deref() {
        Some(code) => {
            validate_join_code(code).map_err(|e| (SshHostPrepareStage::Validate, e))?;
            Some(code.to_owned())
        }
        None => None,
    };

    let data_dir = validate_data_dir(request.data_dir.as_deref().unwrap_or(DEFAULT_DATA_DIR))
        .map_err(|e| (SshHostPrepareStage::Validate, e))?;

    let port = request.port.unwrap_or(DEFAULT_PORT);
    if port == 0 {
        return Err((
            SshHostPrepareStage::Validate,
            "invalid port: must be between 1 and 65535".into(),
        ));
    }

    let version = match request.version.as_deref() {
        Some(v) => Some(validate_version(v).map_err(|e| (SshHostPrepareStage::Validate, e))?),
        None => None,
    };

    let sha256 = match request.sha256.as_deref() {
        Some(h) => Some(validate_sha256_hex(h).map_err(|e| (SshHostPrepareStage::Validate, e))?),
        None => None,
    };

    let base_url = match request.base_url.as_deref() {
        Some(raw) => {
            let normalized = crate::update::resolve_installer_base_url(raw)
                .map_err(|e| (SshHostPrepareStage::Validate, e))?;
            Some(normalized)
        }
        None => None,
    };

    if request.archive.is_some() && request.binary.is_some() {
        return Err((
            SshHostPrepareStage::Validate,
            "archive and binary are mutually exclusive".into(),
        ));
    }

    let artifact_spec = request
        .archive
        .as_ref()
        .map(|p| (ArtifactKind::Archive, p.clone()))
        .or_else(|| {
            request
                .binary
                .as_ref()
                .map(|p| (ArtifactKind::Binary, p.clone()))
        });

    let artifact = if let Some((kind, path)) = artifact_spec {
        let meta = fs::symlink_metadata(&path).map_err(|e| {
            (
                SshHostPrepareStage::Validate,
                format!("local artifact '{}' is not accessible: {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err((
                SshHostPrepareStage::Validate,
                "local artifact path must not be a symlink".into(),
            ));
        }
        if !meta.file_type().is_file() {
            return Err((
                SshHostPrepareStage::Validate,
                "local artifact path must be a regular file".into(),
            ));
        }

        let path_for_hash = path.clone();
        let local_sha = tokio::task::spawn_blocking(move || compute_file_sha256(&path_for_hash))
            .await
            .map_err(|e| {
                (
                    SshHostPrepareStage::Validate,
                    format!("failed to compute local artifact SHA-256: {e}"),
                )
            })?
            .map_err(|e| (SshHostPrepareStage::Validate, e))?;

        if let Some(expected) = sha256.as_deref()
            && local_sha != expected
        {
            return Err((
                SshHostPrepareStage::Verify,
                format!("local artifact SHA-256 mismatch: expected {expected}, got {local_sha}"),
            ));
        }

        Some(LocalArtifact {
            kind,
            path,
            sha256: local_sha,
        })
    } else {
        None
    };

    Ok(ValidatedRequest {
        host,
        artifact,
        sha256,
        base_url,
        version,
        data_dir,
        join_code,
        port,
        force_upgrade: request.force_upgrade,
    })
}

fn validate_data_dir(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("data_dir must not be empty".into());
    }
    if raw.len() > MAX_DATA_DIR_BYTES {
        return Err(format!(
            "data_dir exceeds maximum length of {MAX_DATA_DIR_BYTES} bytes"
        ));
    }
    if raw.as_bytes().iter().any(u8::is_ascii_control) {
        return Err("data_dir contains disallowed control characters".into());
    }
    if raw.split(['/', '\\']).any(|segment| segment == "..") {
        return Err("data_dir must not contain '..' path traversal components".into());
    }
    Ok(raw.to_owned())
}

fn validate_version(raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > MAX_VERSION_BYTES
        || matches!(raw, "." | "..")
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
    {
        return Err("invalid version: must contain only ASCII [A-Za-z0-9._+-]".into());
    }
    Ok(raw.to_owned())
}

fn validate_sha256_hex(raw: &str) -> Result<String, String> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid sha256: must be exactly 64 ASCII hex characters".into());
    }
    Ok(raw.to_ascii_lowercase())
}

fn validate_join_code(raw: &str) -> Result<(), String> {
    // Never include `raw` in any error message.
    if raw.is_empty() {
        return Err("invalid join_code: must not be empty".into());
    }
    if raw.len() > MAX_JOIN_CODE_BYTES {
        return Err(format!(
            "invalid join_code: exceeds maximum length of {MAX_JOIN_CODE_BYTES} bytes"
        ));
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("invalid join_code: must not contain whitespace or control characters".into());
    }
    Ok(())
}

fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|e| format!("failed to open '{}' for hashing: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read '{}' for hashing: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn format_scp_target(host: &str, remote_path: &str) -> String {
    let formatted_host = match host.split_once('@') {
        Some((user, host_part))
            if host_part.contains(':')
                && !(host_part.starts_with('[') && host_part.ends_with(']')) =>
        {
            format!("{user}@[{host_part}]")
        }
        None if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) => {
            format!("[{host}]")
        }
        _ => host.to_owned(),
    };
    format!("{formatted_host}:{remote_path}")
}

fn is_ssh_auth_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("permission denied (publickey")
        || lower.contains("permission denied (")
        || lower.contains("authentication failed")
        || lower.contains("batchmode")
        || lower.contains("no more authentication methods")
        || lower.contains("host key verification failed")
}

fn is_ssh_unreachable(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("could not resolve hostname")
        || lower.contains("connection refused")
        || lower.contains("connection timed out")
        || lower.contains("operation timed out")
        || lower.contains("no route to host")
        || lower.contains("network is unreachable")
        || lower.contains("connection reset by peer")
        || lower.contains("connection closed by")
        || lower.contains("kex_exchange_identification")
}

/// Runs one remote command: an ssh exit 255 becomes a transport error, built here with the join
/// code redacted before the text is bounded (GOAT 1 #3262, review R2). A leading UTF-8 byte order
/// mark (Windows PowerShell may write one) is dropped so the first KEY=VALUE line still parses.
async fn exec_on<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    remote_cmd: &str,
    timeout_duration: Duration,
    join_code: Option<&str>,
) -> Result<SshExecOutput, SshTransportError> {
    let mut out = transport.exec(host, remote_cmd, timeout_duration).await?;
    if let Some(rest) = out.stdout.strip_prefix('\u{feff}') {
        out.stdout = rest.to_owned();
    }
    match classify_ssh_exec_failure(out.exit_code, &out.stderr, join_code) {
        Some(err) => Err(err),
        None => Ok(out),
    }
}

fn classify_ssh_exec_failure(
    exit_code: i32,
    stderr: &str,
    join_code: Option<&str>,
) -> Option<SshTransportError> {
    if exit_code != 255 {
        return None;
    }
    let detail = command_output_detail(stderr, join_code);
    if is_ssh_auth_failure(stderr) {
        return Some(SshTransportError::AuthFailed(format!(
            "non-interactive SSH key authentication failed (configure SSH keys/agent or ~/.ssh/config): {detail}"
        )));
    }
    Some(SshTransportError::Unreachable(if detail.is_empty() {
        "ssh exited with status 255".into()
    } else {
        detail
    }))
}

fn classify_scp_failure(exit_code: i32, stderr: &str) -> SshTransportError {
    // scp copies local files and never carries the join code; its stderr is redacted and bounded.
    let detail = command_output_detail(stderr, None);
    if is_ssh_auth_failure(stderr) {
        return SshTransportError::AuthFailed(format!(
            "non-interactive SCP key authentication failed (configure SSH keys/agent or ~/.ssh/config): {detail}"
        ));
    }
    if is_ssh_unreachable(stderr) {
        return SshTransportError::Unreachable(detail);
    }
    SshTransportError::Io(if detail.is_empty() {
        format!("scp exited with status {exit_code}")
    } else {
        format!("scp exited with status {exit_code}: {detail}")
    })
}

fn build_probe_command(data_dir: &str, port: u16) -> String {
    let data_dir_expr = shell_quote_remote_path(data_dir);
    format!(
        "OS=$(uname -s 2>/dev/null || printf unknown)\n\
ARCH=$(uname -m 2>/dev/null || printf unknown)\n\
BIN=\"\"\n\
if [ -x \"$HOME/.local/bin/goat2-host\" ]; then\n\
  BIN=\"$HOME/.local/bin/goat2-host\"\n\
elif command -v goat2-host >/dev/null 2>&1; then\n\
  BIN=$(command -v goat2-host)\n\
fi\n\
VER=\"\"\n\
if [ -n \"$BIN\" ]; then\n\
  VER=$(\"$BIN\" version 2>/dev/null | head -n 1 | tr -d '\\r') || VER=\"\"\n\
fi\n\
HEALTH=\"no\"\n\
if command -v curl >/dev/null 2>&1; then\n\
  CODE=$(curl -sS -o /dev/null -w '%{{http_code}}' --max-time 3 \"http://127.0.0.1:{port}/health\" 2>/dev/null || printf 000)\n\
  [ \"$CODE\" = \"200\" ] && HEALTH=\"yes\"\n\
elif command -v wget >/dev/null 2>&1; then\n\
  wget -q -T 3 -O /dev/null \"http://127.0.0.1:{port}/health\" 2>/dev/null && HEALTH=\"yes\" || true\n\
elif command -v python3 >/dev/null 2>&1; then\n\
  python3 -c 'import urllib.request,sys; r=urllib.request.urlopen(sys.argv[1],timeout=3); sys.exit(0 if r.status==200 else 1)' \"http://127.0.0.1:{port}/health\" 2>/dev/null && HEALTH=\"yes\" || true\n\
elif [ -n \"$BIN\" ]; then\n\
  \"$BIN\" status --data-dir {data_dir_expr} >/dev/null 2>&1 && HEALTH=\"yes\" || true\n\
fi\n\
WRITABLE=\"no\"\n\
if mkdir -p \"$HOME/.local/share/goat2-host\" \"$HOME/.local/bin\" 2>/dev/null && [ -w \"$HOME/.local/share/goat2-host\" ] && [ -w \"$HOME/.local/bin\" ]; then\n\
  WRITABLE=\"yes\"\n\
fi\n\
printf 'OS=%s\\nARCH=%s\\nBIN=%s\\nVERSION=%s\\nHEALTHY=%s\\nWRITABLE=%s\\n' \"$OS\" \"$ARCH\" \"$BIN\" \"$VER\" \"$HEALTH\" \"$WRITABLE\""
    )
}

/// The KEY=VALUE lines of a probe's output (POSIX or Windows), trimmed.
fn probe_fields(stdout: &str) -> HashMap<&str, &str> {
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            kv.insert(k.trim(), v.trim());
        }
    }
    kv
}

fn parse_probe_output(stdout: &str, join_code: Option<&str>) -> Result<ProbeInfo, String> {
    let kv = probe_fields(stdout);

    let raw_os = kv.get("OS").copied().unwrap_or_default();
    let os = match raw_os {
        "Linux" | "linux" => "linux",
        "Darwin" | "darwin" => "darwin",
        other => {
            return Err(format!(
                "unsupported remote OS: {}",
                if other.is_empty() {
                    "unknown".to_owned()
                } else {
                    command_output_text(other, join_code, MAX_VERSION_BYTES)
                }
            ));
        }
    };

    let raw_arch = kv.get("ARCH").copied().unwrap_or_default();
    let arch = match raw_arch {
        "x86_64" | "amd64" | "x64" => "x64",
        "arm64" | "aarch64" => "arm64",
        other => {
            return Err(format!(
                "unsupported remote architecture: {}",
                if other.is_empty() {
                    "unknown".to_owned()
                } else {
                    command_output_text(other, join_code, MAX_VERSION_BYTES)
                }
            ));
        }
    };
    Ok(probe_info(&kv, os, arch, join_code))
}

/// The installation half of a probe (binary, version, health, writable), for an OS and arch already accepted.
fn probe_info(
    kv: &HashMap<&str, &str>,
    os: &str,
    arch: &str,
    join_code: Option<&str>,
) -> ProbeInfo {
    let installed_bin = kv
        .get("BIN")
        .copied()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let installed_version = kv
        .get("VERSION")
        .copied()
        .and_then(|v| parse_host_version(v, join_code));
    let healthy = matches!(kv.get("HEALTHY").copied(), Some("yes" | "true" | "1"));
    let writable = matches!(kv.get("WRITABLE").copied(), Some("yes" | "true" | "1"));

    ProbeInfo {
        os: os.to_owned(),
        arch: arch.to_owned(),
        installed_bin,
        installed_version,
        healthy,
        writable,
    }
}

/// The host version a command printed, redacted (join code included) before it is cut to
/// [MAX_VERSION_BYTES]: results keep it.
fn parse_host_version(raw: &str, join_code: Option<&str>) -> Option<String> {
    parse_host_version_text(raw).map(|v| command_output_text(&v, join_code, MAX_VERSION_BYTES))
}

fn parse_host_version_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(ver) = val
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(ver.to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix("goat2-host ") {
        return rest
            .split_whitespace()
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn create_remote_staging_dir<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    cmd_timeout: Duration,
    join_code: Option<&str>,
) -> Result<String, String> {
    let cmd = "umask 077 && mktemp -d \"${TMPDIR:-/tmp}/goat2-prepare.XXXXXXXX\"";
    let out = exec_on(transport, host, cmd, cmd_timeout, join_code)
        .await
        .map_err(|e| format!("failed to create remote staging directory: {e}"))?;
    if out.exit_code != 0 {
        return Err(format_exec_failure("remote mktemp", &out, join_code));
    }
    let dir = out
        .stdout
        .lines()
        .last()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    if dir.is_empty()
        || !dir.starts_with('/')
        || dir
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        || dir.split('/').any(|seg| seg == "..")
    {
        return Err("remote staging directory path from mktemp is invalid".into());
    }
    Ok(dir)
}

async fn upload_script_content<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    script_content: &str,
    remote_script_path: &str,
    transfer_timeout: Duration,
) -> Result<(), String> {
    let temp = LocalTempFile::create_with_contents(script_content)?;
    transport
        .upload_file(host, temp.path(), remote_script_path, transfer_timeout)
        .await
        .map_err(|e| format!("failed to upload installer script: {e}"))
}

fn build_remote_sha256_command(remote_artifact_path: &str) -> String {
    let quoted = shell_quote(remote_artifact_path);
    format!(
        "if command -v sha256sum >/dev/null 2>&1; then \
           sha256sum < {quoted} | cut -d ' ' -f 1; \
         elif command -v shasum >/dev/null 2>&1; then \
           shasum -a 256 < {quoted} | cut -d ' ' -f 1; \
         else \
           printf 'sha256sum or shasum is required\\n' >&2; exit 127; \
         fi"
    )
}

fn parse_remote_sha256(stdout: &str) -> Result<String, String> {
    let token = stdout
        .split_whitespace()
        .next()
        .ok_or_else(|| "remote SHA-256 command returned empty output".to_owned())?;
    validate_sha256_hex(token)
        .map_err(|_| "remote SHA-256 command returned an invalid digest".to_owned())
}

fn build_install_command(
    remote_script_path: &str,
    staged_artifact: Option<&(ArtifactKind, String, String)>,
    validated: &ValidatedRequest,
    upgrade: bool,
) -> String {
    let mut parts = vec!["sh".to_owned(), shell_quote(remote_script_path)];

    if let Some((kind, remote_path, sha256)) = staged_artifact {
        match kind {
            ArtifactKind::Archive => {
                parts.push("--archive".to_owned());
                parts.push(shell_quote(remote_path));
            }
            ArtifactKind::Binary => {
                parts.push("--binary".to_owned());
                parts.push(shell_quote(remote_path));
            }
        }
        parts.push("--sha256".to_owned());
        parts.push(shell_quote(sha256));
    } else if let Some(ref base_url) = validated.base_url {
        parts.push("--base-url".to_owned());
        parts.push(shell_quote(base_url));
        if let Some(ref sha256) = validated.sha256 {
            parts.push("--sha256".to_owned());
            parts.push(shell_quote(sha256));
        }
    }

    if let Some(ref version) = validated.version {
        parts.push("--version".to_owned());
        parts.push(shell_quote(version));
    }

    parts.push("--data-dir".to_owned());
    parts.push(shell_quote_remote_path(&validated.data_dir));

    if upgrade {
        // The running service is switched by Stage 5b; see host_prepare_upgrade.rs.
        parts.push("--no-service".to_owned());
    }

    if let Some(ref join_code) = validated.join_code {
        parts.push("--join".to_owned());
        parts.push(shell_quote(join_code));
    }

    parts.push("--yes".to_owned());
    parts.join(" ")
}

fn build_service_command(subcommand: &str, data_dir: &str) -> String {
    let data_dir_expr = shell_quote_remote_path(data_dir);
    format!(
        "HOST_BIN=\"$HOME/.local/bin/goat2-host\"\n\
if [ ! -x \"$HOST_BIN\" ]; then HOST_BIN=$(command -v goat2-host 2>/dev/null || true); fi\n\
[ -n \"$HOST_BIN\" ] || {{ printf 'goat2-host binary not found\\n' >&2; exit 127; }}\n\
\"$HOST_BIN\" service {subcommand} --data-dir {data_dir_expr}"
    )
}

fn build_health_check_command(port: u16) -> String {
    // HEALTH_BODY is the running server's /health (its version is the binary that runs); VERSION is
    // the launcher's (the installed version). An upgrade is done only when the two agree.
    format!(
        "CODE=\"000\"\n\
BODY=\"\"\n\
if command -v curl >/dev/null 2>&1; then\n\
  OUT=$(curl -sS -w '\\n%{{http_code}}' --max-time 3 \"http://127.0.0.1:{port}/health\" 2>/dev/null) || OUT=\"\"\n\
  CODE=$(printf '%s\\n' \"$OUT\" | tail -n 1)\n\
  BODY=$(printf '%s\\n' \"$OUT\" | sed '$d')\n\
  [ -n \"$CODE\" ] || CODE=\"000\"\n\
elif command -v wget >/dev/null 2>&1; then\n\
  BODY=$(wget -q -T 3 -O - \"http://127.0.0.1:{port}/health\" 2>/dev/null) && CODE=\"200\" || CODE=\"000\"\n\
elif command -v python3 >/dev/null 2>&1; then\n\
  OUT=$(python3 -c 'import urllib.request,sys; r=urllib.request.urlopen(sys.argv[1],timeout=3); print(r.status); print(r.read().decode(\"utf-8\",\"replace\").replace(\"\\n\",\" \"))' \"http://127.0.0.1:{port}/health\" 2>/dev/null) || OUT=000\n\
  CODE=$(printf '%s\\n' \"$OUT\" | head -n 1)\n\
  BODY=$(printf '%s\\n' \"$OUT\" | sed '1d')\n\
fi\n\
printf 'HTTP_STATUS=%s\\n' \"$CODE\"\n\
if [ \"$CODE\" = \"200\" ]; then\n\
  printf 'HEALTH_BODY=%s\\n' \"$(printf '%s' \"$BODY\" | tr -d '\\r\\n')\"\n\
  BIN=\"\"\n\
  if [ -x \"$HOME/.local/bin/goat2-host\" ]; then\n\
    BIN=\"$HOME/.local/bin/goat2-host\"\n\
  elif command -v goat2-host >/dev/null 2>&1; then\n\
    BIN=$(command -v goat2-host)\n\
  fi\n\
  if [ -n \"$BIN\" ]; then\n\
    VER=$(\"$BIN\" version 2>/dev/null | head -n 1 | tr -d '\\r') || VER=\"\"\n\
    printf 'VERSION=%s\\n' \"$VER\"\n\
  fi\n\
fi"
    )
}

/// One health check: whether /health answered 200, the version the running server reports in its
/// /health body, and the installed launcher's version.
#[derive(Debug, Default, PartialEq, Eq)]
struct HealthReading {
    healthy: bool,
    running: Option<String>,
    installed: Option<String>,
}

fn parse_health_output(stdout: &str, join_code: Option<&str>) -> HealthReading {
    let mut reading = HealthReading::default();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == "200" {
            reading.healthy = true;
        } else if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "HTTP_STATUS" if v.trim() == "200" => {
                    reading.healthy = true;
                }
                "VERSION" => {
                    reading.installed = parse_host_version(v, join_code);
                }
                "HEALTH_BODY" => {
                    // Only the body's own top-level version; a body without one (an older build)
                    // names no running version.
                    reading.running = serde_json::from_str::<serde_json::Value>(v.trim())
                        .ok()
                        .and_then(|body| body.get("version")?.as_str().map(str::to_owned))
                        .and_then(|ver| parse_host_version(&ver, join_code));
                }
                _ => {}
            }
        }
    }
    reading
}

/// Waits for /health. With `require_installed` (an upgrade) a server still running another version
/// than the installed launcher's, or one where either version is missing (a legacy /health), is not
/// ready yet. Returns the running version, else the launcher's.
async fn wait_for_remote_health<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    health_cmd: &str,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
    require_installed: bool,
) -> Result<Option<String>, String> {
    let deadline = Instant::now() + config.health_wait_timeout;
    let mut last_reason = String::from("health endpoint did not return HTTP 200");

    loop {
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        let attempt_timeout = config
            .command_timeout
            .min(remaining.max(Duration::from_millis(100)));

        match exec_on(transport, host, health_cmd, attempt_timeout, join_code).await {
            Ok(out) if out.exit_code == 0 => {
                let reading = parse_health_output(&out.stdout, join_code);
                // An upgrade is proved only by both versions, equal.
                let stale = match (&reading.running, &reading.installed) {
                    _ if !require_installed => None,
                    (Some(running), Some(installed)) if running != installed => Some(format!(
                        "the host still runs {running}, not the installed {installed}"
                    )),
                    (Some(_), Some(_)) => None,
                    (None, _) => {
                        Some("the host does not report the version it runs in /health".to_owned())
                    }
                    (Some(_), None) => {
                        Some("the installed goat2-host does not report its version".to_owned())
                    }
                };
                if reading.healthy && stale.is_none() {
                    return Ok(reading.running.or(reading.installed));
                }
                let trimmed = out.stdout.trim();
                if let Some(stale) = stale.filter(|_| reading.healthy) {
                    last_reason = stale;
                } else if !trimmed.is_empty() {
                    last_reason = format!(
                        "health endpoint not ready ({})",
                        command_output_detail(trimmed, join_code)
                    );
                }
            }
            Ok(out) => {
                last_reason = format_exec_failure("remote health check", &out, join_code);
            }
            Err(err) => {
                last_reason = err.to_string();
            }
        }

        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let sleep_for = config
            .health_poll_interval
            .min(deadline.saturating_duration_since(now));
        if sleep_for.is_zero() {
            break;
        }
        sleep(sleep_for).await;
    }

    let timeout_label = if config.health_wait_timeout.as_secs() > 0 {
        format!("{}s", config.health_wait_timeout.as_secs())
    } else {
        format!("{}ms", config.health_wait_timeout.as_millis())
    };
    Err(format!(
        "remote host failed to become healthy within {timeout_label}: {last_reason}"
    ))
}

/// Reads (and removes) an activation's receipt, waiting up to `wait_secs` for its exit code, with
/// its output (redacted and bounded); None when this platform keeps none or it cannot be read.
async fn read_activation_result<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    platform: Platform,
    run_id: &str,
    wait_secs: u64,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
) -> Option<(upgrade::ActivationResult, String)> {
    let cmd = platform
        .activation_result_command(run_id, wait_secs)?
        .ok()?;
    let out = exec_on(transport, host, &cmd, config.command_timeout, join_code)
        .await
        .ok()?;
    if out.exit_code != 0 {
        return None;
    }
    let result = upgrade::parse_activation_result(&out.stdout)?;
    Some((result, command_output_detail(&out.stderr, join_code)))
}

/// Proves an activation whose SSH session closed (the restarted host may have ended its Pen 2
/// route, or the session timed out): Ok only for a receipt with exit code 0. A failed, unfinished,
/// missing or unreadable receipt, or a platform that keeps none (Windows), is an error naming it,
/// with what the health wait saw.
#[allow(clippy::too_many_arguments)] // reason: one call site; the proof needs the session, its drop and the health result
async fn prove_detached_activation<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    platform: Platform,
    run_id: &str,
    drop: &str,
    health: &Result<Option<String>, String>,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
) -> Result<(), String> {
    let seen = match health {
        Ok(Some(version)) => format!("the host now answers running {version}"),
        Ok(None) => "the host now answers".to_owned(),
        Err(msg) => msg.clone(),
    };
    if platform.activation_result_command(run_id, 0).is_none() {
        return Err(format!(
            "the SSH session closed during the service activation ({drop}) and this platform keeps no record of its result, so the outcome is unknown ({seen}); check goat2-host service status on the host"
        ));
    }
    let wait_secs = config
        .command_timeout
        .saturating_sub(Duration::from_secs(2))
        .as_secs()
        .min(15);
    let mut read = None;
    for _ in 0..2 {
        read = read_activation_result(
            transport, host, platform, run_id, wait_secs, config, join_code,
        )
        .await;
        if read.is_some() {
            break;
        }
    }
    let detail = |d: &str| {
        if d.is_empty() {
            String::new()
        } else {
            format!(": {d}")
        }
    };
    match read {
        Some((upgrade::ActivationResult::Exited(0), _)) => Ok(()),
        Some((upgrade::ActivationResult::Exited(code), out)) => Err(format!(
            "remote service activation failed (exit {code}) after the SSH session closed ({drop}){}",
            detail(&out)
        )),
        Some((upgrade::ActivationResult::Running, out)) => Err(format!(
            "the service activation has not finished after the SSH session closed ({drop}); {seen}{}",
            detail(&out)
        )),
        Some((upgrade::ActivationResult::Gone, _)) => Err(format!(
            "the service activation left no result after the SSH session closed ({drop}); it may never have started; {seen}"
        )),
        None => Err(format!(
            "the service activation's result could not be read after the SSH session closed ({drop}); {seen}"
        )),
    }
}

/// Joins the remote host's Pen node: the one goat2-host supervises at <data dir>/pen
/// (goat2-host-peer pen_node), as install-goat2-server.sh does with GOAT2_PEN_HOME.
fn build_pen_join_command(join_code: &str, data_dir: &str) -> String {
    let quoted_code = shell_quote(join_code);
    let pen_home = shell_quote_remote_path(&format!("{}/pen", data_dir.trim_end_matches('/')));
    format!(
        "PATH=\"$HOME/.local/bin:$PATH\"\n\
pen=$(command -v goat2-pen 2>/dev/null || true)\n\
if [ -z \"$pen\" ]; then\n\
  printf 'verified Pen 2 (goat2-pen) is not installed on remote host\\n' >&2\n\
  exit 1\n\
fi\n\
probe_code=0\n\
probe=$(\"$pen\" identity --json goat2-installer-probe 2>&1) || probe_code=$?\n\
if [ \"$probe_code\" -ne 2 ] || [ \"$probe\" != 'usage: goat2-pen identity [--json]' ]; then\n\
  printf 'goat2-pen binary could not be verified\\n' >&2\n\
  exit 1\n\
fi\n\
GOAT2_PEN_HOME={pen_home} \"$pen\" join {quoted_code}"
    )
}

fn build_provider_diagnosis_command() -> String {
    let cli_list = PROVIDER_CLIS.join(" ");
    format!(
        "PATH=\"$HOME/.local/bin:$PATH\"\n\
for cli in {cli_list}; do\n\
  p=$(command -v \"$cli\" 2>/dev/null || true)\n\
  if [ -n \"$p\" ]; then\n\
    rc=0\n\
    if command -v timeout >/dev/null 2>&1; then\n\
      out=$(timeout 5 \"$p\" --version </dev/null 2>&1) || rc=$?\n\
    else\n\
      out=$(\"$p\" --version </dev/null 2>&1) || rc=$?\n\
    fi\n\
    line=$(printf '%s\\n' \"$out\" | head -n 1 | tr '\\t\\r\\n' '   ')\n\
    clean_p=$(printf '%s' \"$p\" | tr '\\t\\r\\n' '   ')\n\
    if [ \"$rc\" -eq 0 ]; then\n\
      printf 'PROVIDER\\t%s\\t1\\t%s\\t1\\t%s\\n' \"$cli\" \"$clean_p\" \"$line\"\n\
    else\n\
      printf 'PROVIDER\\t%s\\t1\\t%s\\t0\\texit %s: %s\\n' \"$cli\" \"$clean_p\" \"$rc\" \"$line\"\n\
    fi\n\
  else\n\
    printf 'PROVIDER\\t%s\\t0\\t\\t0\\tnot installed\\n' \"$cli\"\n\
  fi\n\
done"
    )
}

fn parse_provider_diagnosis_output(
    stdout: &str,
    join_code: Option<&str>,
) -> Vec<ProviderCliDiagnosis> {
    let mut parsed: HashMap<String, ProviderCliDiagnosis> = HashMap::new();

    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 5 || fields[0] != "PROVIDER" {
            continue;
        }
        let provider = fields[1].trim().to_owned();
        if provider.is_empty() {
            continue;
        }
        let installed = matches!(fields[2].trim(), "1" | "true" | "yes");
        let path_str = fields[3].trim();
        let path = (!path_str.is_empty()).then(|| command_output_detail(path_str, join_code));
        let healthy = matches!(fields[4].trim(), "1" | "true" | "yes");
        let raw_tail = if fields.len() > 5 {
            command_output_detail(&fields[5..].join(" "), join_code)
        } else {
            String::new()
        };

        let (version, detail) = if installed && healthy {
            ((!raw_tail.is_empty()).then_some(raw_tail), None)
        } else if installed {
            (
                None,
                Some(if raw_tail.is_empty() {
                    "version check failed".into()
                } else {
                    raw_tail
                }),
            )
        } else {
            (
                None,
                Some(if raw_tail.is_empty() {
                    "not installed".into()
                } else {
                    raw_tail
                }),
            )
        };

        parsed.insert(
            provider.clone(),
            ProviderCliDiagnosis {
                provider,
                installed,
                version,
                path,
                healthy,
                detail,
            },
        );
    }

    PROVIDER_CLIS
        .iter()
        .map(|&name| {
            parsed.remove(name).unwrap_or_else(|| ProviderCliDiagnosis {
                provider: name.to_owned(),
                installed: false,
                version: None,
                path: None,
                healthy: false,
                detail: Some("not reported".into()),
            })
        })
        .collect()
}

/// The error for a remote command that exited non-zero: its stderr, else its stdout, through
/// [command_output_detail] (redacted and bounded here, before the text goes anywhere).
fn format_exec_failure(label: &str, out: &SshExecOutput, join_code: Option<&str>) -> String {
    let stderr = out.stderr.trim();
    let output = if stderr.is_empty() {
        out.stdout.trim()
    } else {
        stderr
    };
    let detail = command_output_detail(output, join_code);
    if detail.is_empty() {
        format!("{label} failed (exit {})", out.exit_code)
    } else {
        format!("{label} failed (exit {}): {detail}", out.exit_code)
    }
}

#[path = "host_prepare_upgrade.rs"]
mod upgrade;
#[cfg(all(test, unix))]
#[path = "host_prepare_upgrade_tests.rs"]
mod upgrade_tests;
#[path = "host_prepare_windows.rs"]
mod windows;

pub use windows::DEFAULT_WINDOWS_INSTALL_SCRIPT;
use windows::Platform;
pub(crate) use windows::pen_identity_command as windows_pen_identity_command;

#[cfg(test)]
mod tests {

    /// The join of an already-installed host targets the Pen node goat2-host supervises (<data dir>/pen), as the
    /// installer does, so a non-default data dir never joins ~/.goat2/pen.
    #[test]
    fn pen_join_uses_the_data_dirs_pen_home() {
        let cmd = super::build_pen_join_command("code", "/srv/goat2 data");
        assert!(
            cmd.contains(r#"GOAT2_PEN_HOME='/srv/goat2 data/pen' "$pen" join 'code'"#),
            "{cmd}"
        );
        let cmd = super::build_pen_join_command("code", "~/.goat2");
        assert!(
            cmd.contains(r#"GOAT2_PEN_HOME="$HOME"/'.goat2/pen' "$pen" join"#),
            "{cmd}"
        );
    }
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[derive(Debug, Clone)]
    struct RecordedUpload {
        host: String,
        remote_path: String,
        bytes: Vec<u8>,
    }

    type ExecResponder = Box<dyn Fn(&str, &str) -> Result<SshExecOutput, SshTransportError> + Send>;

    struct MockTransport {
        exec_calls: Mutex<Vec<(String, String)>>,
        uploads: Mutex<Vec<RecordedUpload>>,
        exec_queue: Mutex<VecDeque<ExecResponder>>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                exec_calls: Mutex::new(Vec::new()),
                uploads: Mutex::new(Vec::new()),
                exec_queue: Mutex::new(VecDeque::new()),
            }
        }

        fn push_exec_ok(&self, stdout: impl Into<String>) {
            let stdout = stdout.into();
            self.push_exec(move |_, _| {
                Ok(SshExecOutput {
                    exit_code: 0,
                    stdout: stdout.clone(),
                    stderr: String::new(),
                })
            });
        }

        fn push_exec_output(
            &self,
            exit_code: i32,
            stdout: impl Into<String>,
            stderr: impl Into<String>,
        ) {
            let stdout = stdout.into();
            let stderr = stderr.into();
            self.push_exec(move |_, _| {
                Ok(SshExecOutput {
                    exit_code,
                    stdout: stdout.clone(),
                    stderr: stderr.clone(),
                })
            });
        }

        fn push_exec_err(&self, err: SshTransportError) {
            self.push_exec(move |_, _| Err(err.clone()));
        }

        fn push_exec<F>(&self, f: F)
        where
            F: Fn(&str, &str) -> Result<SshExecOutput, SshTransportError> + Send + 'static,
        {
            self.exec_queue.lock().unwrap().push_back(Box::new(f));
        }

        fn exec_commands(&self) -> Vec<String> {
            self.exec_calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, cmd)| cmd.clone())
                .collect()
        }

        fn uploaded(&self) -> Vec<RecordedUpload> {
            self.uploads.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl SshTransport for MockTransport {
        async fn exec(
            &self,
            host: &str,
            remote_cmd: &str,
            _timeout_duration: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            self.exec_calls
                .lock()
                .unwrap()
                .push((host.to_owned(), remote_cmd.to_owned()));
            let responder = self
                .exec_queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra exec call in MockTransport");
            responder(host, remote_cmd)
        }

        async fn upload_file(
            &self,
            host: &str,
            local_path: &Path,
            remote_path: &str,
            _timeout_duration: Duration,
        ) -> Result<(), SshTransportError> {
            let bytes = fs::read(local_path)
                .map_err(|e| SshTransportError::Io(format!("mock read local failed: {e}")))?;
            self.uploads.lock().unwrap().push(RecordedUpload {
                host: host.to_owned(),
                remote_path: remote_path.to_owned(),
                bytes,
            });
            Ok(())
        }
    }

    fn sample_provider_diag_stdout() -> String {
        [
            "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\tcodex-cli 0.12.0",
            "PROVIDER\tclaude\t1\t/home/ubuntu/.local/bin/claude\t1\t2.1.3 (Claude Code)",
            "PROVIDER\tagy\t0\t\t0\tnot installed",
            "PROVIDER\tcursor\t1\t/usr/local/bin/cursor\t0\texit 1: missing token",
            "PROVIDER\topencode\t0\t\t0\tnot installed",
            "PROVIDER\tpi\t0\t\t0\tnot installed",
            "PROVIDER\tocx\t1\t/home/ubuntu/.local/bin/ocx\t1\tocx 1.0.0",
        ]
        .join("\n")
    }

    fn fast_test_config() -> SshHostPrepareConfig {
        SshHostPrepareConfig {
            command_timeout: Duration::from_secs(5),
            transfer_timeout: Duration::from_secs(5),
            install_timeout: Duration::from_secs(5),
            health_wait_timeout: Duration::from_millis(200),
            health_poll_interval: Duration::from_millis(10),
            install_script_source: Some("#!/bin/sh\necho mock-installer\n".into()),
        }
    }

    #[tokio::test]
    async fn rejects_unsafe_host_aliases_and_metacharacters() {
        let bad_hosts = [
            "",
            "   ",
            "-oProxyCommand=evil",
            "user@-host",
            "-user@host",
            "host;id",
            "host|cat",
            "host&whoami",
            "host$(whoami)",
            "host`id`",
            "host(1)",
            "host>out",
            "host<in",
            "host\\name",
            "host'name",
            "host\"name",
            "host*glob",
            "host?glob",
            "host{a,b}",
            "~host",
            "host#comment",
            "host!bang",
            "host name",
            "host\nid",
            "host\n",
            "host\r",
            "host\0",
            "a@b@c",
            "@host",
            "user@",
            "[not-ipv6]",
            "host[1]",
            "..",
            ".",
        ];

        for bad in bad_hosts {
            assert!(
                validate_ssh_host_alias(bad).is_err(),
                "expected host {bad:?} to be rejected"
            );
        }

        let too_long = "a".repeat(MAX_HOST_ALIAS_BYTES + 1);
        assert!(validate_ssh_host_alias(&too_long).is_err());

        // End-to-end orchestrator fails closed at Validate with zero SSH calls.
        let transport = MockTransport::new();
        let req = SshHostPrepareRequest {
            host: "devbox;rm -rf /".into(),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Validate);
        assert!(!res.server_healthy);
        assert!(res.error.is_some());
        assert!(transport.exec_commands().is_empty());
        assert!(transport.uploaded().is_empty());
    }

    #[test]
    fn accepts_valid_ssh_host_aliases() {
        let valid_cases = [
            ("devbox", "devbox"),
            ("  devbox  ", "devbox"),
            ("user@host", "user@host"),
            ("pen-cc-09", "pen-cc-09"),
            ("10.0.0.5", "10.0.0.5"),
            ("[::1]", "[::1]"),
            ("ubuntu@[2001:db8::1]", "ubuntu@[2001:db8::1]"),
            (
                "ops_1@prod-01.internal.example",
                "ops_1@prod-01.internal.example",
            ),
        ];

        for (raw, expected) in valid_cases {
            let parsed = validate_ssh_host_alias(raw)
                .unwrap_or_else(|e| panic!("expected {raw:?} to be accepted, got err: {e}"));
            assert_eq!(parsed, expected);
        }
    }

    #[tokio::test]
    async fn already_ready_host_skips_install_and_diagnoses_providers() {
        let transport = MockTransport::new();
        // 1. Probe reports installed, healthy, matching version
        transport.push_exec_ok(
            "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={\"version\":\"0.4.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
        );
        // 2. Provider diagnosis runs directly (no mktemp/install/service/health wait)
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            version: Some("0.4.0".into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;

        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        assert!(res.server_healthy);
        assert_eq!(res.os.as_deref(), Some("linux"));
        assert_eq!(res.arch.as_deref(), Some("x64"));
        assert_eq!(res.version.as_deref(), Some("0.4.0"));
        assert_eq!(res.error, None);
        assert_eq!(res.providers_diagnosed.len(), 7);
        assert!(res.providers_diagnosed[0].installed);
        assert!(res.providers_diagnosed[0].healthy);
        assert_eq!(res.providers_diagnosed[0].provider, "codex");
        assert_eq!(
            res.providers_diagnosed[0].version.as_deref(),
            Some("codex-cli 0.12.0")
        );
        assert!(res.providers_diagnosed[3].installed);
        assert!(!res.providers_diagnosed[3].healthy);
        assert!(!res.providers_diagnosed[2].installed);

        // Exactly 2 exec calls (Probe + ProviderDiagnosis) and zero uploads.
        assert_eq!(transport.exec_commands().len(), 2);
        assert!(transport.uploaded().is_empty());
    }

    #[tokio::test]
    async fn fresh_install_from_archive_verifies_sha256_starts_service_and_waits_health() {
        let tmp = tempfile::tempdir().unwrap();
        let archive_path = tmp.path().join("goat2-host-linux-arm64.tar.gz");
        fs::write(&archive_path, b"fake-tar-gz-payload").unwrap();
        let expected_sha = compute_file_sha256(&archive_path).unwrap();

        let transport = MockTransport::new();
        // 1. Probe: fresh host
        transport
            .push_exec_ok("OS=Linux\nARCH=aarch64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
        // 2. mktemp -d
        transport.push_exec_ok("/tmp/goat2-prepare.abc123\n");
        // 3. remote sha256 matches local digest
        transport.push_exec_ok(format!("{expected_sha}\n"));
        // 4. installer runs (without service confirmation so ServiceStart invokes service install)
        transport.push_exec_ok("Installed 0.5.0\n");
        // 5. cleanup remote staging dir
        transport.push_exec_ok("");
        // 6. service install
        transport.push_exec_ok("service installed\n");
        // 7. health poll #1: not ready yet
        transport.push_exec_ok("HTTP_STATUS=000\n");
        // 8. health poll #2: healthy + version
        transport.push_exec_ok("HTTP_STATUS=200\nVERSION={\"version\":\"0.5.0\"}\n");
        // 9. provider diagnosis
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "pen-cc-09".into(),
            archive: Some(archive_path),
            sha256: Some(expected_sha.clone()),
            version: Some("0.5.0".into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;

        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        assert!(res.server_healthy);
        assert_eq!(res.os.as_deref(), Some("linux"));
        assert_eq!(res.arch.as_deref(), Some("arm64"));
        assert_eq!(res.version.as_deref(), Some("0.5.0"));
        assert_eq!(res.error, None);
        assert_eq!(res.providers_diagnosed.len(), 7);

        let uploads = transport.uploaded();
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0].host, "pen-cc-09");
        assert_eq!(
            uploads[0].remote_path,
            "/tmp/goat2-prepare.abc123/install-goat2-server.sh"
        );
        assert_eq!(
            uploads[1].remote_path,
            "/tmp/goat2-prepare.abc123/goat2-host.tar.gz"
        );
        assert_eq!(uploads[1].bytes, b"fake-tar-gz-payload");

        let cmds = transport.exec_commands();
        assert_eq!(cmds.len(), 9);
        assert!(cmds[3].contains("--archive '/tmp/goat2-prepare.abc123/goat2-host.tar.gz'"));
        assert!(cmds[3].contains(&format!("--sha256 '{expected_sha}'")));
        assert!(cmds[3].contains("--version '0.5.0'"));
        assert!(cmds[3].contains("--yes"));
        assert!(cmds[4].contains("rm -rf -- '/tmp/goat2-prepare.abc123'"));
        assert!(cmds[5].contains("service install --data-dir"));
    }

    #[tokio::test]
    async fn upgrade_when_version_differs_or_force_upgrade_set() {
        // Case A: installed version differs from target version
        {
            let transport = MockTransport::new();
            transport.push_exec_ok(
                "OS=Darwin\nARCH=arm64\nBIN=/Users/dev/.local/bin/goat2-host\nVERSION={\"version\":\"0.4.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
            );
            transport.push_exec_ok("/tmp/goat2-prepare.upg01\n");
            transport.push_exec_ok("Service was registered but not started\n");
            transport.push_exec_ok(""); // cleanup
            transport.push_exec_ok("{\"running\":true}\n"); // activation
            transport.push_exec_ok(
                "HTTP_STATUS=200\nHEALTH_BODY={\"version\":\"0.5.0\"}\nVERSION={\"version\":\"0.5.0\"}\n",
            );
            transport.push_exec_ok("ACTIVATION_CODE=0\n"); // receipt removed
            transport.push_exec_ok(sample_provider_diag_stdout());

            let req = SshHostPrepareRequest {
                host: "mac-studio".into(),
                base_url: Some("https://releases.example.com/goat2".into()),
                version: Some("0.5.0".into()),
                force_upgrade: false,
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Ready);
            assert_eq!(res.stage, SshHostPrepareStage::Complete);
            assert_eq!(res.os.as_deref(), Some("darwin"));
            assert_eq!(res.arch.as_deref(), Some("arm64"));
            assert_eq!(res.version.as_deref(), Some("0.5.0"));
            assert!(res.server_healthy);

            let cmds = transport.exec_commands();
            assert!(cmds[2].contains("--base-url 'https://releases.example.com/goat2'"));
            assert!(cmds[2].contains("--version '0.5.0'"));
            // Files only; the activation switches the service (host_prepare_upgrade.rs).
            assert!(cmds[2].contains("--no-service"));
            assert!(cmds[4].contains("service install --data-dir"));
            assert!(!cmds[4].contains("service restart"));
        }

        // Case B: same version installed, but force_upgrade = true
        {
            let transport = MockTransport::new();
            transport.push_exec_ok(
                "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={\"version\":\"0.5.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
            );
            transport.push_exec_ok("/tmp/goat2-prepare.force01\n");
            transport.push_exec_ok("Installed 0.5.0\n");
            transport.push_exec_ok(""); // cleanup
            transport.push_exec_ok("{\"running\":true}\n"); // activation
            transport.push_exec_ok(
                "HTTP_STATUS=200\nHEALTH_BODY={\"version\":\"0.5.0\"}\nVERSION={\"version\":\"0.5.0\"}\n",
            );
            transport.push_exec_ok("ACTIVATION_CODE=0\n"); // receipt removed
            transport.push_exec_ok(sample_provider_diag_stdout());

            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                base_url: Some("https://releases.example.com/goat2".into()),
                version: Some("0.5.0".into()),
                force_upgrade: true,
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Ready);
            assert_eq!(res.stage, SshHostPrepareStage::Complete);
            assert_eq!(res.version.as_deref(), Some("0.5.0"));
            assert!(transport.exec_commands()[4].contains("service install --data-dir"));
        }
    }

    #[tokio::test]
    async fn sha256_mismatch_local_and_remote_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let archive_path = tmp.path().join("goat2-host.tar.gz");
        fs::write(&archive_path, b"authentic-bytes").unwrap();
        let real_sha = compute_file_sha256(&archive_path).unwrap();
        let wrong_sha = "0".repeat(64);
        assert_ne!(real_sha, wrong_sha);

        // Part 1: Local SHA-256 mismatch fails closed immediately at Verify without SSH calls.
        {
            let transport = MockTransport::new();
            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                archive: Some(archive_path.clone()),
                sha256: Some(wrong_sha.clone()),
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Failed);
            assert_eq!(res.stage, SshHostPrepareStage::Verify);
            assert!(!res.server_healthy);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("SHA-256 mismatch"))
            );
            assert!(transport.exec_commands().is_empty());
            assert!(transport.uploaded().is_empty());
        }

        // Part 2: Remote SHA-256 mismatch cleans up remote staging dir and fails closed at Verify.
        {
            let transport = MockTransport::new();
            transport
                .push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
            transport.push_exec_ok("/tmp/goat2-prepare.badsha\n");
            transport.push_exec_ok(format!("{wrong_sha}\n")); // corrupted remote file
            transport.push_exec_ok(""); // rm -rf cleanup

            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                archive: Some(archive_path),
                sha256: Some(real_sha),
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Failed);
            assert_eq!(res.stage, SshHostPrepareStage::Verify);
            assert!(!res.server_healthy);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("remote SHA-256 mismatch"))
            );

            let cmds = transport.exec_commands();
            assert_eq!(cmds.len(), 4);
            assert!(cmds[3].contains("rm -rf -- '/tmp/goat2-prepare.badsha'"));
            assert!(!cmds.iter().any(|c| c.contains("install-goat2-server.sh")));
        }
    }

    #[tokio::test]
    async fn ssh_auth_failure_fails_closed_at_probe_without_prompting() {
        // Verify stderr classification for all non-interactive key auth failures.
        for sample in [
            "Permission denied (publickey).",
            "Authentication failed.",
            "BatchMode=yes: cannot prompt for password",
            "No more authentication methods to try.",
        ] {
            let err = classify_ssh_exec_failure(255, sample, None)
                .expect("exit 255 must classify as transport error");
            assert!(
                matches!(err, SshTransportError::AuthFailed(_)),
                "expected AuthFailed for {sample:?}, got {err:?}"
            );
        }

        let transport = MockTransport::new();
        transport.push_exec_err(SshTransportError::AuthFailed(
            "non-interactive SSH key authentication failed: Permission denied (publickey).".into(),
        ));

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Probe);
        assert!(!res.server_healthy);
        assert!(
            res.error
                .as_deref()
                .is_some_and(|e| e.contains("authentication failed"))
        );
        assert_eq!(transport.exec_commands().len(), 1);
    }

    #[tokio::test]
    async fn health_wait_timeout_fails_closed_at_health_wait() {
        let transport = MockTransport::new();
        transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
        transport.push_exec_ok("/tmp/goat2-prepare.hlth\n");
        transport.push_exec_ok(format!("{SERVICE_RUNNING_CONFIRMATION}\n"));
        transport.push_exec_ok(""); // cleanup
        // Push plenty of unhealthy poll responses until the 50ms timeout expires.
        for _ in 0..20 {
            transport.push_exec_ok("HTTP_STATUS=503\n");
        }

        let cfg = SshHostPrepareConfig {
            health_wait_timeout: Duration::from_millis(50),
            health_poll_interval: Duration::from_millis(15),
            ..fast_test_config()
        };
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &cfg).await;

        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::HealthWait);
        assert!(!res.server_healthy);
        assert!(res.providers_diagnosed.is_empty());
        assert!(
            res.error
                .as_deref()
                .is_some_and(|e| e.contains("failed to become healthy"))
        );
    }

    #[tokio::test]
    async fn join_code_is_passed_to_installer_and_never_leaked_in_errors() {
        let secret_join = "pen-join-super-secret-987654321";

        // Debug representation must never print join_code.
        let debug_req = SshHostPrepareRequest {
            host: "devbox".into(),
            join_code: Some(secret_join.into()),
            ..Default::default()
        };
        let dbg_str = format!("{debug_req:?}");
        assert!(!dbg_str.contains(secret_join));
        assert!(dbg_str.contains(REDACTED_MARKER));

        // Invalid join_code must fail at Validate without echoing the value.
        {
            let transport = MockTransport::new();
            let bad_join = "secret with spaces";
            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                join_code: Some(bad_join.into()),
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Failed);
            assert_eq!(res.stage, SshHostPrepareStage::Validate);
            assert!(!res.error.as_deref().unwrap_or_default().contains(bad_join));
        }

        // Success path: --join is passed quoted to installer and never appears in result.
        {
            let transport = MockTransport::new();
            transport
                .push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
            transport.push_exec_ok("/tmp/goat2-prepare.joinok\n");
            transport.push_exec_ok(format!("{SERVICE_RUNNING_CONFIRMATION}\n"));
            transport.push_exec_ok(""); // cleanup
            transport.push_exec_ok("HTTP_STATUS=200\nVERSION={\"version\":\"0.6.0\"}\n");
            transport.push_exec_ok(sample_provider_diag_stdout());

            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                base_url: Some("https://releases.example.com/goat2".into()),
                join_code: Some(secret_join.into()),
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Ready);
            assert_eq!(res.stage, SshHostPrepareStage::Complete);
            assert_eq!(res.error, None);

            let cmds = transport.exec_commands();
            assert!(cmds[2].contains(&format!("--join '{secret_join}'")));
        }

        // Failure path: stderr echoes join_code, private key, and bearer token -> all scrubbed.
        {
            let transport = MockTransport::new();
            transport
                .push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
            transport.push_exec_ok("/tmp/goat2-prepare.joinfail\n");
            transport.push_exec_output(
                1,
                "",
                format!(
                    "Pen join failed for --join '{secret_join}' ({secret_join})\n\
                     Authorization: Bearer super_secret_token_value_123456\n\
                     -----BEGIN OPENSSH PRIVATE KEY-----\n\
                     b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\n\
                     -----END OPENSSH PRIVATE KEY-----"
                ),
            );
            transport.push_exec_ok(""); // cleanup

            let req = SshHostPrepareRequest {
                host: "devbox".into(),
                base_url: Some("https://releases.example.com/goat2".into()),
                join_code: Some(secret_join.into()),
                ..Default::default()
            };
            let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
            assert_eq!(res.status, SshHostPrepareStatus::Failed);
            assert_eq!(res.stage, SshHostPrepareStage::Install);

            let err = res.error.as_deref().expect("error must be present");
            assert!(
                !err.contains(secret_join),
                "join_code leaked in error: {err}"
            );
            assert!(
                !err.contains("b3BlbnNzaC1rZXktdjEAAAAABG5vbmU="),
                "private key leaked in error: {err}"
            );
            assert!(
                !err.contains("super_secret_token_value_123456"),
                "bearer token leaked in error: {err}"
            );
            assert!(err.contains(REDACTED_MARKER));
        }
    }

    #[tokio::test]
    async fn join_code_runs_on_already_ready_host_and_redacts_errors() {
        let secret_join = "pen2-ready-host-secret-9999";
        let healthy_probe = "\
OS=Linux
ARCH=x86_64
BIN=/home/ubuntu/.local/bin/goat2-host
VERSION=0.2.0
HEALTHY=yes
WRITABLE=yes";

        // 1. Healthy host with joinCode runs goat2-pen join and proceeds to Ready.
        let transport = MockTransport::new();
        transport.push_exec_ok(healthy_probe);
        transport.push_exec_ok("joined\n");
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            join_code: Some(secret_join.into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        let cmds = transport.exec_commands();
        assert_eq!(cmds.len(), 3, "expected probe + pen join + diagnosis");
        assert!(cmds[1].contains("goat2-pen") && cmds[1].contains("join"));

        // 2. If Pen 2 join fails on an already-ready host, fail closed and redact joinCode.
        let fail_transport = MockTransport::new();
        fail_transport.push_exec_ok(healthy_probe);
        fail_transport.push_exec(move |_, _| {
            Ok(SshExecOutput {
                exit_code: 1,
                stdout: String::new(),
                stderr: format!("join rejected for {secret_join}"),
            })
        });

        let fail_res = prepare_host_with_config(&fail_transport, &req, &fast_test_config()).await;
        assert_eq!(fail_res.status, SshHostPrepareStatus::Failed);
        assert_eq!(fail_res.stage, SshHostPrepareStage::Install);
        let err = fail_res.error.as_deref().expect("error");
        assert!(!err.contains(secret_join), "join_code leaked: {err}");
        assert!(err.contains(REDACTED_MARKER));
    }

    const LEAKED_TOKEN: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";

    fn noisy_output_with_token() -> String {
        format!(
            "installer: starting\nfatal: Authorization: Bearer {LEAKED_TOKEN}\n{}\nerror: done\n",
            "x".repeat(100_000)
        )
    }

    /// GOAT 1 #3262 (P0-01.5): remote output is redacted and bounded where the error text is
    /// built, whether the remote command wrote it to stderr or only to stdout.
    #[test]
    fn exec_failure_text_is_redacted_and_bounded_where_it_is_built() {
        for (stdout, stderr) in [
            (noisy_output_with_token(), String::new()),
            (String::new(), noisy_output_with_token()),
        ] {
            let out = SshExecOutput {
                exit_code: 1,
                stdout,
                stderr,
            };
            let message = format_exec_failure("remote installer", &out, None);
            assert!(
                !message.contains(LEAKED_TOKEN),
                "remote output kept a token"
            );
            assert!(
                message.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES + 64,
                "remote output kept unbounded: {} bytes",
                message.len()
            );
            assert!(message.starts_with("remote installer failed (exit 1): "));
        }
    }

    /// The failed result (sent to the UI and MCP callers) carries a bounded, redacted error.
    #[tokio::test]
    async fn failed_prepare_result_error_is_redacted_and_bounded() {
        let transport = MockTransport::new();
        transport.push_exec_output(1, String::new(), noisy_output_with_token());
        // A failed POSIX probe is asked again through PowerShell (Windows OpenSSH); a POSIX host has none.
        transport.push_exec_output(127, "", "sh: 1: powershell.exe: not found");
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Probe);
        let err = res.error.expect("error");
        assert!(!err.contains(LEAKED_TOKEN), "result error kept a token");
        assert!(
            err.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES + 64,
            "result error unbounded: {} bytes",
            err.len()
        );
    }

    const JOIN: &str = "join-QwErTy0987654321ZxCv";

    /// Output that puts [JOIN] across the place [cut_middle] cuts a long detail.
    fn join_across_the_cut() -> String {
        let head = (MAX_COMMAND_OUTPUT_DETAIL_BYTES - "\n[... output cut ...]\n".len()) / 2;
        format!("{}{JOIN}{}", "a".repeat(head - 6), "b".repeat(10_000))
    }

    fn assert_no_join_fragment(text: &str) {
        for start in 0..=JOIN.len() - 6 {
            let fragment = &JOIN[start..start + 6];
            assert!(
                !text.contains(fragment),
                "join code fragment {fragment:?} kept"
            );
        }
    }

    struct AlwaysTransport(SshExecOutput);

    #[async_trait]
    impl SshTransport for AlwaysTransport {
        async fn exec(
            &self,
            _: &str,
            _: &str,
            _: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            Ok(self.0.clone())
        }
        async fn upload_file(
            &self,
            _: &str,
            _: &Path,
            _: &str,
            _: Duration,
        ) -> Result<(), SshTransportError> {
            Ok(())
        }
    }

    /// Review R1 P1: the join code is redacted before any cut, so no piece of it survives.
    #[tokio::test]
    async fn join_code_across_the_cut_leaves_no_fragment() {
        // ssh exit 255 (transport error), then the failed result.
        let transport_err =
            classify_ssh_exec_failure(255, &join_across_the_cut(), Some(JOIN)).expect("255");
        let res = RunState::new("devbox".into(), Some(JOIN.into()))
            .fail(SshHostPrepareStage::Probe, transport_err.to_string());
        let err = res.error.expect("error");
        assert_no_join_fragment(&err);
        assert!(err.len() <= MAX_ERROR_BYTES, "{} bytes", err.len());

        // A health check that keeps failing with the join code in its output.
        let transport = AlwaysTransport(SshExecOutput {
            exit_code: 1,
            stdout: join_across_the_cut(),
            stderr: String::new(),
        });
        let reason = wait_for_remote_health(
            &transport,
            "devbox",
            "health",
            &fast_test_config(),
            Some(JOIN),
            false,
        )
        .await
        .expect_err("never healthy");
        assert_no_join_fragment(&reason);

        // The staging folder step.
        let reason =
            create_remote_staging_dir(&transport, "devbox", Duration::from_secs(5), Some(JOIN))
                .await
                .expect_err("mktemp failed");
        assert_no_join_fragment(&reason);
    }

    /// Review R1 P1: values a successful diagnosis keeps are redacted and bounded too.
    #[test]
    fn provider_paths_and_versions_from_output_are_redacted_and_bounded() {
        let long = "p".repeat(10_000);
        let stdout = format!(
            "PROVIDER\tcodex\t1\t/opt/{JOIN}/Bearer {LEAKED_TOKEN}/{long}\t1\tcodex-cli 0.12.0\n"
        );
        let parsed = parse_provider_diagnosis_output(&stdout, Some(JOIN));
        let codex = parsed
            .iter()
            .find(|p| p.provider == "codex")
            .expect("codex");
        let path = codex.path.as_deref().expect("path");
        assert!(
            !path.contains(LEAKED_TOKEN) && !path.contains(JOIN),
            "{path}"
        );
        assert!(path.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES);

        let version =
            parse_host_version(&format!("Bearer {LEAKED_TOKEN}{long}"), None).expect("version");
        assert!(!version.contains(LEAKED_TOKEN));
        assert!(version.len() <= MAX_VERSION_BYTES);
        assert_eq!(
            parse_host_version("goat2-host 0.4.0", None).as_deref(),
            Some("0.4.0")
        );
    }

    #[test]
    fn cut_middle_keeps_its_bound_for_any_limit() {
        let text = "\u{e9}".repeat(100);
        for max in [0, 1, 5, 21, 43, 44, 45, 100, 199, 200, 1000] {
            let cut = cut_middle(&text, max);
            assert!(cut.len() <= max, "max {max}: {} bytes", cut.len());
        }
        assert_eq!(cut_middle("", 10), "");
        assert_eq!(cut_middle("short", 10), "short");
    }

    /// Review R2 P1: a version a remote printed is redacted with the join code before it is kept.
    #[tokio::test]
    async fn probe_and_health_versions_never_keep_the_join_code() {
        let transport = MockTransport::new();
        transport.push_exec_ok(format!(
            "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={{\"version\":\"{JOIN}\"}}\nHEALTHY=yes\nWRITABLE=yes\n"
        ));
        transport.push_exec_ok("joined\n");
        transport.push_exec_ok(sample_provider_diag_stdout());
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            join_code: Some(JOIN.into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        let version = res.version.unwrap_or_default();
        assert_no_join_fragment(&version);
        assert!(!version.contains(JOIN), "probe version kept the join code");
    }

    /// Review R2 P1: an ssh exit 255 builds its transport error with the join code redacted.
    #[test]
    fn exit_255_transport_error_never_keeps_the_join_code() {
        let err = classify_ssh_exec_failure(255, &format!("echoed {JOIN} then failed"), Some(JOIN))
            .expect("255");
        assert!(
            !err.to_string().contains(JOIN),
            "transport error kept the join code"
        );
    }
}
