//! Headless SSH host preparation (`ssh_host_prepare` / `ssh.host_prepare`).
//!
//! Prepares a remote macOS, Linux or native Windows (OpenSSH) host over non-interactive SSH
//! (`BatchMode=yes`, key-based auth only): validates inputs, probes OS/arch/existing installation,
//! stages and SHA-256-verifies the release artifact or delegates to a validated release base URL,
//! runs `install-goat2-server.sh` (`install-goat2-server.ps1` on Windows, see [windows]), ensures
//! the host service is running, waits for it to answer (HTTP 200 on `/health` at a given port; with no port on
//! macOS and Linux, the installed launcher's `status` for the data folder, #5677), and diagnoses installed
//! provider CLIs.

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
    SshHostServiceMode,
};
use goat2_engine_api::vault_fence::HostFolder;
use goat2_secret_redaction::{redact_exact_needles, redact_text};
use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};

/// Default remote data directory when not specified in [`SshHostPrepareRequest`].
pub const DEFAULT_DATA_DIR: &str = "~/.goat2";

/// The local health-check port a native Windows host is asked on when none is given. A macOS or Linux host started
/// without `--port` listens on a port the OS picks, so there the data folder's host is asked instead (#5677).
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
/// What install-goat2-server.sh prints once the host its keepalive started answers status, on a Linux host without a
/// systemd user manager (a container): the host runs, so no service install follows (#5900).
const KEEPALIVE_RUNNING_CONFIRMATION: &str = "Keepalive status confirms a running host.";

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
    /// Reads the release a host feed names now (its tag), for an install from a feed given without a version.
    pub release_feed_tag: ReleaseFeedTagReader,
}

/// Reads a host feed's current release tag ([`SshHostPrepareConfig::release_feed_tag`]).
pub type ReleaseFeedTagReader =
    fn(
        url::Url,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

/// A [`ReleaseFeedTagReader`] for tests: refuses, so a test that installs from a host feed without a version must
/// give its own reader and never reaches the network.
#[cfg(test)]
pub(crate) fn no_release_feed_in_tests(
    feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async move { Err(format!("this test reads no release feed ({feed})")) })
}

/// How long reading a host feed's tag may take.
const RELEASE_FEED_TIMEOUT: Duration = Duration::from_secs(15);

/// The default [`ReleaseFeedTagReader`]: the feed over HTTPS, as the fleet updater reads it.
pub fn read_release_feed_tag(
    feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async move {
        crate::service::fleet_updater::current_host_feed_tag(&feed, RELEASE_FEED_TIMEOUT).await
    })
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
            release_feed_tag: read_release_feed_tag,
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

/// What the host-key probe and the sign-in check run on the host: nothing, successfully. sh, cmd.exe and PowerShell (the
/// default shells of OpenSSH hosts) all know `exit 0`. `true` is no command in cmd.exe or PowerShell, so a Windows host
/// that accepted the key answered 1 and read as unreachable (goat2-releases#3).
pub(super) const NOOP_COMMAND: &str = "exit 0";

/// How every [SshTransportError::TimedOut] starts, and so the error of a run that one ended ([ended_in_timeout]).
const SSH_TIMED_OUT: &str = "SSH operation timed out: ";

/// Whether a run failed only because GOAT stopped waiting for an ssh command, so what the host did is still open: the
/// host may have finished meanwhile (goat2-releases#3). A command's own failure is labelled and never starts this way.
pub(super) fn ended_in_timeout(result: &SshHostPrepareResult) -> bool {
    result.status == SshHostPrepareStatus::Failed
        && result
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with(SSH_TIMED_OUT))
}

/// Transport-level failure while running SSH or SCP.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshTransportError {
    #[error("SSH authentication failed: {0}")]
    AuthFailed(String),
    #[error("SSH host unreachable: {0}")]
    Unreachable(String),
    #[error("{prefix}{0}", prefix = SSH_TIMED_OUT)]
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

    /// [Self::upload_file] for a file that GOAT made in a [HostFolder], which agents do not see.
    async fn upload_own_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
    ) -> Result<(), SshTransportError> {
        self.upload_file(host, local_path, remote_path, timeout_duration)
            .await
    }

    /// This transport with extra `-o` options on every ssh and scp (Add a machine: the host-key pin and the
    /// flattened jump route), or None when it takes none (test doubles).
    fn with_options(&self, _options: Vec<String>) -> Option<std::sync::Arc<dyn SshTransport>> {
        None
    }
}

/// Production [`SshTransport`] backed by OpenSSH `ssh` and `scp` in strict `BatchMode=yes` by
/// default (or opt-in `SSH_ASKPASS` / `-sk` hardware-key mode), never through a shared connection
/// (`ControlMaster=no`, `ControlPath=none`), so every run checks the host key itself.
#[derive(Debug, Clone, Default)]
pub struct ProcessSshTransport {
    /// Extra arguments (`-o key=value` pairs) placed before the destination.
    pub extra: Vec<String>,
    /// Where the ssh and scp programs are found.
    pub client: super::host_key::OpenSshClient,
    /// The home whose GOAT files are secured before each start ([super::pin::secure_all]); None: the person's.
    pub home: Option<std::path::PathBuf>,
    /// Authentication prompt policy (defaults to strict [`super::host_key::SshAuthMode::BatchOnly`]).
    pub auth_mode: super::host_key::SshAuthMode,
}

impl ProcessSshTransport {
    /// The ssh arguments of [SshTransport::exec]: keys only, strict host keys, never a shared
    /// connection, then the extra options and the destination.
    pub fn exec_args(&self, host: &str, remote_cmd: &str) -> Vec<String> {
        let mut args: Vec<String> = Vec::with_capacity(24 + self.extra.len());
        match &self.auth_mode {
            super::host_key::SshAuthMode::BatchOnly => {
                args.extend(["-o".to_owned(), "BatchMode=yes".to_owned()]);
            }
            super::host_key::SshAuthMode::Askpass(cfg) => {
                args.extend([
                    "-o".to_owned(),
                    "BatchMode=no".to_owned(),
                    "-o".to_owned(),
                    "NumberOfPasswordPrompts=0".to_owned(),
                ]);
                if let Some(sk_opt) = cfg.security_key_provider_option() {
                    args.extend(["-o".to_owned(), sk_opt]);
                }
            }
        }
        args.extend(
            [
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
            .map(str::to_owned),
        );
        args.extend(self.extra.iter().cloned());
        args.extend(["--".to_owned(), host.to_owned(), remote_cmd.to_owned()]);
        args
    }

    /// The scp arguments of [SshTransport::upload_file], with the same floor and extra options.
    pub fn scp_args(&self, local_path: &Path, scp_target: &str) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = Vec::with_capacity(24 + self.extra.len());
        match &self.auth_mode {
            super::host_key::SshAuthMode::BatchOnly => {
                args.extend(["-B", "-o", "BatchMode=yes"].into_iter().map(Into::into));
            }
            super::host_key::SshAuthMode::Askpass(cfg) => {
                args.extend(
                    ["-o", "BatchMode=no", "-o", "NumberOfPasswordPrompts=0"]
                        .into_iter()
                        .map(Into::into),
                );
                if let Some(sk_opt) = cfg.security_key_provider_option() {
                    args.push("-o".into());
                    args.push(sk_opt.into());
                }
            }
        }
        args.extend(
            [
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
            .map(std::ffi::OsString::from),
        );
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
            auth_mode: self.auth_mode.clone(),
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
        let exec_args = self.exec_args(host, remote_cmd);
        let mut cmd = Command::new(self.client.program("ssh")?);
        cmd.no_console_window();
        super::host_key::apply_auth_env(&mut cmd, &self.auth_mode, &exec_args);
        cmd.args(&exec_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = super::host_key::start_ssh(&mut cmd, &self.auth_mode, &exec_args, None)
            .await
            .map_err(|e| SshTransportError::Io(format!("failed to spawn ssh: {e}")))?;

        let output = timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                SshTransportError::TimedOut(format!(
                    "ssh command on '{host}' timed out after {}",
                    timeout_label(timeout_duration)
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
        self.upload(host, local_path, remote_path, timeout_duration, None)
            .await
    }

    async fn upload_own_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
    ) -> Result<(), SshTransportError> {
        let folder = local_path.parent();
        self.upload(host, local_path, remote_path, timeout_duration, folder)
            .await
    }
}

impl ProcessSshTransport {
    async fn upload(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
        private_folder: Option<&Path>,
    ) -> Result<(), SshTransportError> {
        let scp_target = format_scp_target(host, remote_path);
        super::pin::secure_all_in(self.home.as_deref()).map_err(SshTransportError::Io)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let scp_args = self.scp_args(local_path, &scp_target);
        let scp_args_text: Vec<String> = scp_args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let mut cmd = Command::new(self.client.program("scp")?);
        cmd.no_console_window();
        super::host_key::apply_auth_env(&mut cmd, &self.auth_mode, &scp_args_text);
        cmd.args(&scp_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child =
            super::host_key::start_ssh(&mut cmd, &self.auth_mode, &scp_args_text, private_folder)
                .await
                .map_err(|e| SshTransportError::Io(format!("failed to spawn scp: {e}")))?;

        let output = timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                SshTransportError::TimedOut(format!(
                    "scp upload to '{host}' timed out after {}",
                    timeout_label(timeout_duration)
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
    /// The host feed `base_url` came from, when the installer needs its tag pinned: a GitHub raw feed becomes the
    /// repository's releases/download base (no unsigned feed URL reaches the remote), and there an installer without a
    /// version would ask for <base>/latest, which GitHub does not serve.
    version_feed: Option<url::Url>,
    data_dir: String,
    join_code: Option<String>,
    /// `None` when the caller left it unset: the host then picks its own port, so readiness is keyed on the
    /// data folder's host record instead of a fixed port (#5677).
    port: Option<u16>,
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
    service_mode: Option<SshHostServiceMode>,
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
            service_mode: None,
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
            service_mode: self.service_mode,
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

/// A script that runs on another machine, in a folder that agents do not see. It goes with this value.
struct LocalTempFile {
    path: PathBuf,
    _folder: HostFolder,
}

impl LocalTempFile {
    fn create_with_contents(contents: &str) -> Result<Self, String> {
        let folder = HostFolder::new("goat2-install-")
            .map_err(|e| format!("failed to create a temporary installer folder: {e}"))?;
        let path = folder.path().join("install.sh");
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
        Ok(Self {
            path,
            _folder: folder,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

/// One health check: whether /health answered 200 (or, with no port, whether `goat2-host status` found the data
/// folder's host answering as itself), the version the running server reports, the installed launcher's version,
/// and whether no goat2-host is installed at all.
#[derive(Debug, Default, PartialEq, Eq)]
struct HealthReading {
    healthy: bool,
    running: Option<String>,
    installed: Option<String>,
    /// `INSTALLED=no`: neither ~/.local/bin/goat2-host nor a goat2-host on PATH exists.
    missing: bool,
    /// Why `goat2-host status` found no host answering for the data folder (its `reason`, bounded and redacted).
    not_ready: Option<String>,
}

/// A timeout as a person reads it: whole seconds, or milliseconds under one second (#5517: a 100 ms
/// budget read "timed out after 0s").
pub(crate) fn timeout_label(duration: Duration) -> String {
    if duration >= Duration::from_secs(1) {
        format!("{}s", duration.as_secs())
    } else {
        format!("{}ms", duration.as_millis())
    }
}

mod checks;
pub(crate) use checks::command_output_detail;
pub(crate) use checks::command_output_text;
pub(crate) use checks::is_ssh_client_notice;
pub use checks::redact_sensitive;
pub use checks::shell_quote;
pub use checks::validate_ssh_host_alias;
use checks::*;
mod run;
pub use run::prepare_host;
pub use run::prepare_host_with_config;
mod remote;
use remote::*;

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

#[cfg(all(test, unix))]
mod install_check_tests;
#[cfg(test)]
mod tests;
