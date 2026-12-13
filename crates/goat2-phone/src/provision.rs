//! Atomic, SHA-256-verified cross-OS `agent-iphone` sidecar provisioning.
//!
//! Deterministic resolution order ([`provision_sidecar`]):
//! 1. Bundled `agent-iphone(.exe)` beside `host_exe` (regular non-symlink file, verified
//!    `--version` matching [`crate::pin::SIDECAR_VERSION`]).
//! 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`
//!    (`.verified-manifest.json` matching the pinned SHA-256 and current file SHA-256).
//! 3. Opt-in atomic HTTPS auto-install (`GOAT2_PHONE_AUTO_INSTALL=1`, strictly HTTPS,
//!    bounded size & timeout, SHA-256 verified BEFORE extraction, rejecting `..`, symlinks,
//!    hardlinks, and zip bombs, atomic rename under exclusive lock). Fails closed when the
//!    pinned `sha256` is `None` (unreleased) or auto-install is off.
//! 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`) ONLY when
//!    `!is_packaged_host(host_exe)` (never on packaged hosts — fail-closed).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::pin::{self, ArchiveDescriptor};
use crate::protocol::PhoneError;
use crate::sidecar_failure::{self, SidecarFailure, SidecarFailureKind};

/// Environment variable enabling opt-in atomic HTTPS sidecar auto-install.
pub const AUTO_INSTALL_ENV: &str = "GOAT2_PHONE_AUTO_INSTALL";

/// Primary unpackaged dev-host binary override environment variable.
pub const DEV_BIN_ENV: &str = "GOAT2_PHONE_BIN";

/// Secondary unpackaged dev-host binary override environment variable.
pub const LEGACY_DEV_BIN_ENV: &str = "AGENT_IPHONE_BIN";

/// Unpackaged dev-host companion Android `classes.dex` override environment variable.
pub const ANDROID_DEX_ENV: &str = "AGENT_IPHONE_ANDROID_DEX";

/// Maximum wall-clock duration allowed for downloading a pinned sidecar archive.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Hard byte cap for downloaded sidecar archives (128 MiB).
pub const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

/// Hard byte cap for total extracted archive bytes (256 MiB, defends against zip bombs).
pub const MAX_EXTRACTED_BYTES: u64 = 256 * 1024 * 1024;

/// Bounded timeout for `--version` and archive inspection/extraction commands.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

/// Verification manifest filename inside a verified cache directory (`0600` on Unix).
pub const VERIFIED_MANIFEST_FILE: &str = ".verified-manifest.json";

/// Companion Android DEX filename looked up beside the resolved binary.
pub const ANDROID_DEX_FILE: &str = "classes.dex";

/// Supported host platforms for `agent-iphone` sidecar release archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    DarwinArm64,
    LinuxX86_64,
    LinuxArm64,
    WindowsX86_64,
    WindowsArm64,
}

impl TargetPlatform {
    pub fn from_os_arch(os: &str, arch: &str) -> Option<Self> {
        match (os, arch) {
            ("macos", "aarch64") => Some(Self::DarwinArm64),
            ("linux", "x86_64") => Some(Self::LinuxX86_64),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("windows", "x86_64") => Some(Self::WindowsX86_64),
            ("windows", "aarch64") => Some(Self::WindowsArm64),
            _ => None,
        }
    }

    pub fn current() -> Option<Self> {
        Self::from_os_arch(std::env::consts::OS, std::env::consts::ARCH)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::DarwinArm64 => "darwin-arm64",
            Self::LinuxX86_64 => "linux-x86_64",
            Self::LinuxArm64 => "linux-arm64",
            Self::WindowsX86_64 => "windows-x86_64",
            Self::WindowsArm64 => "windows-arm64",
        }
    }

    pub fn archive(self) -> ArchiveDescriptor {
        match self {
            Self::DarwinArm64 => pin::DARWIN_ARM64,
            Self::LinuxX86_64 => pin::LINUX_X86_64,
            Self::LinuxArm64 => pin::LINUX_ARM64,
            Self::WindowsX86_64 => pin::WINDOWS_X86_64,
            Self::WindowsArm64 => pin::WINDOWS_ARM64,
        }
    }

    pub fn binary_file_name(self) -> &'static str {
        match self {
            Self::WindowsX86_64 | Self::WindowsArm64 => "agent-iphone.exe",
            Self::DarwinArm64 | Self::LinuxX86_64 | Self::LinuxArm64 => "agent-iphone",
        }
    }

    pub fn is_zip(self) -> bool {
        matches!(self, Self::WindowsX86_64 | Self::WindowsArm64)
    }
}

/// Resolution source of the verified `agent-iphone` executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisionSource {
    Bundled,
    VerifiedCache,
    AutoInstalled,
    DevOverride,
}

/// Verified `agent-iphone` sidecar resolution result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisionedSidecar {
    pub executable: PathBuf,
    pub root_dir: PathBuf,
    pub dex_path: Option<PathBuf>,
    pub source: ProvisionSource,
    pub platform: TargetPlatform,
}

/// Input to [`provision_sidecar`].
#[derive(Debug, Clone)]
pub struct ProvisionRequest<'a> {
    pub data_dir: &'a Path,
    pub host_exe: Option<&'a Path>,
    pub platform: TargetPlatform,
    pub auto_install: bool,
    pub dev_bin_override: Option<PathBuf>,
    pub dev_dex_override: Option<PathBuf>,
    pub archive_override: Option<ArchiveDescriptor>,
}

/// Failure modes for sidecar provisioning.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProvisionError {
    #[error("pinned agent-iphone release SHA-256 is not published yet for {platform}")]
    UnpinnedRelease { platform: String },
    #[error("agent-iphone sidecar is not provisioned: {0}")]
    NotProvisioned(String),
    #[error("refusing non-HTTPS or malformed download URL: {0}")]
    InvalidUrl(String),
    #[error("failed to download pinned agent-iphone archive: {0}")]
    DownloadFailed(String),
    #[error("pinned agent-iphone archive exceeded maximum size of {max_bytes} bytes")]
    DownloadTooLarge { max_bytes: u64 },
    #[error("SHA-256 mismatch for pinned archive (expected {expected}, got {actual})")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("refusing unsafe archive entry: {0}")]
    UnsafeArchiveEntry(String),
    #[error("failed to extract pinned archive: {0}")]
    ExtractFailed(String),
    #[error("agent-iphone version mismatch (expected '{expected}', got '{actual}')")]
    VersionMismatch { expected: String, actual: String },
    #[error("failed to acquire sidecar install lock: {0}")]
    LockFailed(String),
    #[error("I/O error during sidecar provisioning: {0}")]
    Io(String),
    /// The sidecar binary could not run on this host (loader/ABI failure, bad exit, spawn
    /// error). Carries only safe tokens, never raw stderr (#5820).
    #[error("agent-iphone sidecar cannot run on this host: {} ({})", .0.kind.code(), .0.detail())]
    Unrunnable(SidecarFailure),
}

impl ProvisionError {
    /// The pre-dispatch sidecar failure this provisioning error stands for.
    pub fn sidecar_failure(&self) -> SidecarFailure {
        use SidecarFailureKind::{Launch, Provision};
        match self {
            Self::Unrunnable(failure) => failure.clone(),
            Self::VersionMismatch { .. } => SidecarFailure::new(Launch, "version_mismatch"),
            Self::UnpinnedRelease { .. } => SidecarFailure::new(Provision, "unpinned_release"),
            Self::NotProvisioned(_) => SidecarFailure::new(Provision, "not_provisioned"),
            Self::InvalidUrl(_) => SidecarFailure::new(Provision, "invalid_url"),
            Self::DownloadFailed(_) => SidecarFailure::new(Provision, "download_failed"),
            Self::DownloadTooLarge { .. } => SidecarFailure::new(Provision, "download_too_large"),
            Self::Sha256Mismatch { .. } => SidecarFailure::new(Provision, "sha256_mismatch"),
            Self::UnsafeArchiveEntry(_) => SidecarFailure::new(Provision, "unsafe_archive_entry"),
            Self::ExtractFailed(_) => SidecarFailure::new(Provision, "extract_failed"),
            Self::LockFailed(_) => SidecarFailure::new(Provision, "install_lock_failed"),
            Self::Io(_) => SidecarFailure::new(Provision, "io_error"),
        }
    }
}

impl From<ProvisionError> for PhoneError {
    fn from(err: ProvisionError) -> Self {
        match err {
            ProvisionError::UnpinnedRelease { .. } | ProvisionError::NotProvisioned(_) => {
                PhoneError::Unimplemented(err.to_string())
            }
            // Provisioning runs before any request reaches a device: mark it so a bind can
            // refuse with "nothing was sent" and a specific reason (#5820). The human text
            // follows the marker for logs.
            other => {
                PhoneError::Transport(format!("{}: {other}", other.sidecar_failure().to_message()))
            }
        }
    }
}

/// Parses a boolean override value from [`AUTO_INSTALL_ENV`], returning `None` when unrecognized.
pub(crate) fn parse_auto_install_override(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Reads an explicit boolean override from [`AUTO_INSTALL_ENV`], returning `None` when unset or unrecognized.
pub fn auto_install_override_from_env() -> Option<bool> {
    let raw = std::env::var(AUTO_INSTALL_ENV).ok()?;
    parse_auto_install_override(&raw)
}

/// Returns whether opt-in auto-install is enabled via [`AUTO_INSTALL_ENV`].
pub fn auto_install_enabled_from_env() -> bool {
    auto_install_override_from_env().unwrap_or(false)
}

/// Reads the unpackaged dev binary override from `GOAT2_PHONE_BIN` or `AGENT_IPHONE_BIN`.
pub fn dev_bin_override_from_env() -> Option<PathBuf> {
    std::env::var_os(DEV_BIN_ENV)
        .or_else(|| std::env::var_os(LEGACY_DEV_BIN_ENV))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Reads the unpackaged dev `classes.dex` override from `AGENT_IPHONE_ANDROID_DEX`.
pub fn dev_dex_override_from_env() -> Option<PathBuf> {
    std::env::var_os(ANDROID_DEX_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Canonical verified cache directory `<data_dir>/tools/agent-iphone/<version>/<platform>/`.
pub fn cache_dir_for(data_dir: &Path, platform: TargetPlatform) -> PathBuf {
    data_dir
        .join("tools")
        .join("agent-iphone")
        .join(pin::SIDECAR_VERSION)
        .join(platform.key())
}

/// Returns `true` when `host_exe` resides inside a packaged GOAT 2 desktop app bundle
/// (`.app/Contents/...`, `resources/bin/`) or packaged server archive (`runtime-manifest.json`).
pub fn is_packaged_host(host_exe: &Path) -> bool {
    if host_exe.ancestors().any(|anc| {
        anc.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".app"))
    }) {
        return true;
    }
    let Some(parent) = host_exe.parent() else {
        return false;
    };
    if parent.file_name().is_some_and(|n| n == "bin")
        && parent
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "resources")
    {
        return true;
    }
    is_regular_non_symlink_file(&parent.join("runtime-manifest.json"))
}

/// Operations abstracted for deterministic unit testing of [`provision_sidecar_with_ops`].
#[async_trait]
pub trait ProvisionOps: Send + Sync {
    async fn download_to_file(
        &self,
        url: &str,
        dest_file: &Path,
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<String, ProvisionError>;

    async fn read_sidecar_version(&self, sidecar_exe: &Path) -> Result<String, ProvisionError>;
}

/// Production provisioning operations backed by system `curl` over HTTPS and `<exe> --version`.
pub struct SystemProvisionOps;

fn curl_program() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/usr/bin/curl")
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let sys = PathBuf::from(root).join("System32").join("curl.exe");
            if sys.is_file() {
                return sys;
            }
        }
        PathBuf::from("curl.exe")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        for candidate in ["/usr/bin/curl", "/bin/curl"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
        PathBuf::from("curl")
    }
}

#[async_trait]
impl ProvisionOps for SystemProvisionOps {
    async fn download_to_file(
        &self,
        url: &str,
        dest_file: &Path,
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<String, ProvisionError> {
        validate_https_url(url)?;
        let secs = timeout.as_secs().max(1).to_string();
        let max_bytes_str = max_bytes.to_string();
        let mut std_cmd = std::process::Command::new(curl_program());
        std_cmd.no_console_window();
        std_cmd.env_clear();
        for (k, v) in std::env::vars() {
            if [
                "PATH",
                "SYSTEMROOT",
                "WINDIR",
                "HTTPS_PROXY",
                "https_proxy",
                "NO_PROXY",
                "no_proxy",
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
            ]
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&k))
            {
                std_cmd.env(k, v);
            }
        }
        scrub_host_runtime_env(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        NoConsoleWindow::no_console_window(&mut cmd);
        cmd.args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            &secs,
            "--max-filesize",
            &max_bytes_str,
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = spawn_locked(|| cmd.spawn())
            .map_err(|e| ProvisionError::DownloadFailed(format!("failed to start curl: {e}")))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProvisionError::DownloadFailed("curl stdout unavailable".into()))?;
        let mut stderr = child.stderr.take();

        let std_file = create_private_file(dest_file)?;
        let mut out_file = tokio::fs::File::from_std(std_file);

        let stream_result = tokio::time::timeout(timeout, async {
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = stdout
                    .read(&mut buf)
                    .await
                    .map_err(|e| ProvisionError::DownloadFailed(e.to_string()))?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > max_bytes {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err(ProvisionError::DownloadTooLarge { max_bytes });
                }
                hasher.update(&buf[..n]);
                out_file
                    .write_all(&buf[..n])
                    .await
                    .map_err(|e| ProvisionError::Io(e.to_string()))?;
            }
            out_file
                .flush()
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            let status = child
                .wait()
                .await
                .map_err(|e| ProvisionError::DownloadFailed(e.to_string()))?;
            if !status.success() {
                let mut err_buf = Vec::new();
                if let Some(ref mut s) = stderr {
                    let _ = s.take(2048).read_to_end(&mut err_buf).await;
                }
                let msg = String::from_utf8_lossy(&err_buf).trim().to_owned();
                return Err(ProvisionError::DownloadFailed(if msg.is_empty() {
                    format!("curl exited with status {status}")
                } else {
                    msg
                }));
            }
            Ok(hex_lower(&hasher.finalize()))
        })
        .await;

        match stream_result {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(ProvisionError::DownloadFailed(format!(
                    "download timed out after {}s",
                    timeout.as_secs()
                )))
            }
        }
    }

    async fn read_sidecar_version(&self, sidecar_exe: &Path) -> Result<String, ProvisionError> {
        let mut std_cmd = std::process::Command::new(sidecar_exe);
        std_cmd.no_console_window();
        std_cmd.env_clear();
        for (k, v) in std::env::vars() {
            if k.eq_ignore_ascii_case("SYSTEMROOT") || k.eq_ignore_ascii_case("WINDIR") {
                std_cmd.env(k, v);
            }
        }
        scrub_host_runtime_env(&mut std_cmd);
        let mut cmd = tokio::process::Command::from(std_cmd);
        NoConsoleWindow::no_console_window(&mut cmd);
        cmd.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = spawn_locked(|| cmd.spawn()).map_err(|e| {
            ProvisionError::Unrunnable(sidecar_failure::classify_spawn_error(&e, sidecar_exe))
        })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProvisionError::Io("sidecar stdout unavailable".into()))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| ProvisionError::Io("sidecar stderr unavailable".into()))?;
        let out = tokio::time::timeout(TOOL_TIMEOUT, async {
            let mut buf = Vec::new();
            let mut err_buf = Vec::new();
            // Drain both pipes together so a chatty loader cannot block on a full stderr pipe.
            let (out_read, err_read) = tokio::join!(
                read_capped_then_drain(&mut stdout, &mut buf),
                read_capped_then_drain(&mut stderr, &mut err_buf),
            );
            out_read.map_err(|e| ProvisionError::Io(e.to_string()))?;
            err_read.map_err(|e| ProvisionError::Io(e.to_string()))?;
            let status = child
                .wait()
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            if !status.success() {
                // A binary that cannot even print its version (an old glibc on Ubuntu 22.04,
                // a missing shared library) is classified from the loader's stderr (#5820).
                return Err(ProvisionError::Unrunnable(sidecar_failure::classify_exit(
                    &String::from_utf8_lossy(&err_buf),
                    status.code(),
                )));
            }
            Ok(String::from_utf8_lossy(&buf).trim().to_owned())
        })
        .await;

        match out {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(ProvisionError::Unrunnable(SidecarFailure::new(
                    SidecarFailureKind::Launch,
                    "version_timed_out",
                )))
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct VerifiedCacheManifest {
    sidecar_version: String,
    platform: String,
    archive_name: String,
    archive_sha256: String,
    files: BTreeMap<String, String>,
}

fn expected_version_line() -> String {
    format!("agent-iphone {}", pin::SIDECAR_VERSION)
}

fn version_matches(actual: &str) -> bool {
    let trimmed = actual.trim();
    if trimmed == expected_version_line() || trimmed == pin::SIDECAR_VERSION {
        return true;
    }
    // Prerelease release tags (e.g. `0.1.0-alpha.1`) may ship binaries compiled from the matching
    // base crate semver (`agent-iphone 0.1.0`). Only accept that exact base semver when the pin
    // has a prerelease suffix; any different version or prerelease still fails closed.
    if let Some((base, _prerelease)) = pin::SIDECAR_VERSION.split_once('-') {
        return trimmed == format!("agent-iphone {base}") || trimmed == base;
    }
    false
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

pub(crate) fn sha256_file_sync(path: &Path) -> Result<String, ProvisionError> {
    if !is_regular_non_symlink_file(path) {
        return Err(ProvisionError::Io(format!(
            "{} is not a regular non-symlink file",
            path.display()
        )));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| ProvisionError::Io(format!("open {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| ProvisionError::Io(format!("read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn ensure_private_dir(dir: &Path) -> Result<(), ProvisionError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))?;
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", dir.display())))?;
        if !meta.file_type().is_dir() {
            return Err(ProvisionError::Io(format!(
                "{} is not a real directory",
                dir.display()
            )));
        }
        // Verify directory ownership safely without unsafe geteuid() via a create_new probe file.
        let probe = dir.join(format!(
            ".owner-probe-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let probe_file = create_private_file(&probe)?;
        let probe_uid = probe_file
            .metadata()
            .map_err(|e| ProvisionError::Io(format!("stat probe: {e}")))?
            .uid();
        drop(probe_file);
        let _ = std::fs::remove_file(&probe);
        if meta.uid() != probe_uid {
            return Err(ProvisionError::Io(format!(
                "{} is not owned by the current user",
                dir.display()
            )));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", dir.display())))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))
    }
}

fn create_private_file(path: &Path) -> Result<std::fs::File, ProvisionError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
        .map_err(|e| ProvisionError::Io(format!("create {}: {e}", path.display())))
}

/// Validates a download URL is strictly HTTPS without whitespace or control characters.
pub fn validate_https_url(url: &str) -> Result<(), ProvisionError> {
    if !url.starts_with("https://")
        || url.len() <= "https://".len()
        || url.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(ProvisionError::InvalidUrl(url.to_owned()));
    }
    Ok(())
}

/// Validates a single archive entry path against traversal, absolute paths, drive letters, and
/// backslashes.
pub fn validate_archive_entry_path(raw: &str) -> Result<PathBuf, ProvisionError> {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }
    if raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
    }
    let mut clean = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(seg) if !seg.is_empty() => clean.push(seg),
            Component::CurDir => {}
            _ => return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned())),
        }
    }
    Ok(clean)
}

/// Pure-Rust ZIP Central Directory validator rejecting traversal, symlinks, encryption,
/// and zip bombs exceeding [`MAX_EXTRACTED_BYTES`] before extraction.
pub fn validate_zip_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let data = std::fs::read(archive_path)
        .map_err(|e| ProvisionError::ExtractFailed(format!("read zip: {e}")))?;
    if data.len() < 22 {
        return Err(ProvisionError::ExtractFailed(
            "zip archive truncated".into(),
        ));
    }
    let search_start = data.len().saturating_sub(65_557);
    let eocd = (search_start..=data.len() - 22)
        .rev()
        .find(|&pos| {
            &data[pos..pos + 4] == b"PK\x05\x06"
                && pos + 22 + u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize
                    == data.len()
        })
        .ok_or_else(|| {
            ProvisionError::ExtractFailed("zip archive missing End of Central Directory".into())
        })?;
    let entry_count = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd + 12],
        data[eocd + 13],
        data[eocd + 14],
        data[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;
    if entry_count == 0 {
        return Err(ProvisionError::ExtractFailed("zip archive is empty".into()));
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|end| *end <= eocd)
        .ok_or_else(|| ProvisionError::ExtractFailed("invalid zip central directory".into()))?;
    let mut cursor = cd_offset;
    let mut total_uncompressed: u64 = 0;
    for _ in 0..entry_count {
        if cursor + 46 > cd_end || &data[cursor..cursor + 4] != b"PK\x01\x02" {
            return Err(ProvisionError::ExtractFailed(
                "corrupt zip central directory entry".into(),
            ));
        }
        let flags = u16::from_le_bytes([data[cursor + 8], data[cursor + 9]]);
        if flags & 0x0001 != 0 {
            return Err(ProvisionError::UnsafeArchiveEntry(
                "encrypted zip entry refused".into(),
            ));
        }
        let uncompressed = u32::from_le_bytes([
            data[cursor + 24],
            data[cursor + 25],
            data[cursor + 26],
            data[cursor + 27],
        ]) as u64;
        let name_len = u16::from_le_bytes([data[cursor + 28], data[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[cursor + 30], data[cursor + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[cursor + 32], data[cursor + 33]]) as usize;
        let ext_attr = u32::from_le_bytes([
            data[cursor + 38],
            data[cursor + 39],
            data[cursor + 40],
            data[cursor + 41],
        ]);
        let name_start = cursor + 46;
        let name_end = name_start
            .checked_add(name_len)
            .filter(|end| *end <= cd_end)
            .ok_or_else(|| ProvisionError::ExtractFailed("truncated zip entry filename".into()))?;
        let name = std::str::from_utf8(&data[name_start..name_end]).map_err(|_| {
            ProvisionError::UnsafeArchiveEntry("non-UTF-8 zip entry filename".into())
        })?;
        validate_archive_entry_path(name)?;
        let unix_mode = (ext_attr >> 16) & 0o170000;
        if unix_mode != 0 && unix_mode != 0o100000 && unix_mode != 0o040000 {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip entry '{name}' has unsupported file type 0o{unix_mode:o}"
            )));
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncompressed)
            .ok_or_else(|| ProvisionError::UnsafeArchiveEntry("zip size overflow".into()))?;
        if total_uncompressed > MAX_EXTRACTED_BYTES {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip archive exceeds max extracted bytes ({MAX_EXTRACTED_BYTES})"
            )));
        }
        cursor = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .filter(|end| *end <= cd_end)
            .ok_or_else(|| ProvisionError::ExtractFailed("truncated zip entry metadata".into()))?;
    }
    Ok(())
}

/// Keeps the first 4 KiB of `pipe` in `buf` and discards the rest, so a chatty child never
/// blocks on a full pipe before it exits (the caller bounds the whole read with a timeout).
async fn read_capped_then_drain<R: tokio::io::AsyncRead + Unpin>(
    pipe: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<()> {
    (&mut *pipe).take(4096).read_to_end(buf).await?;
    tokio::io::copy(pipe, &mut tokio::io::sink()).await?;
    Ok(())
}

async fn run_tool_bounded(
    program: &Path,
    args: &[&Path],
) -> Result<std::process::Output, ProvisionError> {
    let mut std_cmd = std::process::Command::new(program);
    std_cmd.no_console_window();
    scrub_host_runtime_env(&mut std_cmd);
    let mut cmd = tokio::process::Command::from(std_cmd);
    NoConsoleWindow::no_console_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let child = spawn_locked(|| cmd.spawn())
        .map_err(|e| ProvisionError::ExtractFailed(format!("spawn {}: {e}", program.display())))?;
    match tokio::time::timeout(TOOL_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(ProvisionError::ExtractFailed(e.to_string())),
        Err(_) => Err(ProvisionError::ExtractFailed(format!(
            "{} timed out after {}s",
            program.display(),
            TOOL_TIMEOUT.as_secs()
        ))),
    }
}

fn tar_program() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let sys = PathBuf::from(root).join("System32").join("tar.exe");
            if sys.is_file() {
                return sys;
            }
        }
        PathBuf::from("tar.exe")
    }
    #[cfg(not(target_os = "windows"))]
    {
        for candidate in ["/usr/bin/tar", "/bin/tar"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
        PathBuf::from("tar")
    }
}

async fn validate_tar_gz_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let tar = tar_program();
    let list = run_tool_bounded(&tar, &[Path::new("-tzf"), archive_path]).await?;
    if !list.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tzf failed: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        )));
    }
    let mut count = 0usize;
    for line in String::from_utf8_lossy(&list.stdout).lines() {
        if line.is_empty() {
            continue;
        }
        count += 1;
        validate_archive_entry_path(line)?;
    }
    if count == 0 {
        return Err(ProvisionError::ExtractFailed(
            "tar.gz archive is empty".into(),
        ));
    }
    let verbose = run_tool_bounded(&tar, &[Path::new("-tvzf"), archive_path]).await?;
    if !verbose.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tvzf failed: {}",
            String::from_utf8_lossy(&verbose.stderr).trim()
        )));
    }
    for line in String::from_utf8_lossy(&verbose.stdout).lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let first = trimmed.as_bytes()[0];
        if first != b'-' && first != b'd' {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "tar entry is not a regular file or directory: {trimmed}"
            )));
        }
    }
    Ok(())
}

/// Validates and safely extracts a verified archive into `dest_dir`, rejecting traversal,
/// symlinks, hardlinks, special files, and zip bombs.
pub async fn safe_extract_archive(
    archive_path: &Path,
    is_zip: bool,
    dest_dir: &Path,
) -> Result<(), ProvisionError> {
    if is_zip {
        let path = archive_path.to_path_buf();
        tokio::task::spawn_blocking(move || validate_zip_archive(&path))
            .await
            .map_err(|e| ProvisionError::ExtractFailed(e.to_string()))??;
        let out = if cfg!(windows) {
            let tar = tar_program();
            run_tool_bounded(
                &tar,
                &[Path::new("-xf"), archive_path, Path::new("-C"), dest_dir],
            )
            .await?
        } else {
            run_tool_bounded(
                Path::new("unzip"),
                &[Path::new("-qo"), archive_path, Path::new("-d"), dest_dir],
            )
            .await?
        };
        if !out.status.success() {
            return Err(ProvisionError::ExtractFailed(format!(
                "zip extraction failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    } else {
        validate_tar_gz_archive(archive_path).await?;
        let tar = tar_program();
        let out = run_tool_bounded(
            &tar,
            &[Path::new("-xzf"), archive_path, Path::new("-C"), dest_dir],
        )
        .await?;
        if !out.status.success() {
            return Err(ProvisionError::ExtractFailed(format!(
                "tar extraction failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    let check_dir = dest_dir.to_path_buf();
    tokio::task::spawn_blocking(move || verify_extracted_tree_safe(&check_dir))
        .await
        .map_err(|e| ProvisionError::ExtractFailed(e.to_string()))??;
    Ok(())
}

fn verify_extracted_tree_safe(root: &Path) -> Result<u64, ProvisionError> {
    let mut total: u64 = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| ProvisionError::Io(format!("read_dir {}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| ProvisionError::Io(e.to_string()))?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(ProvisionError::UnsafeArchiveEntry(format!(
                    "extracted symlink refused: {}",
                    path.display()
                )));
            }
            if meta.file_type().is_dir() {
                stack.push(path);
            } else if meta.file_type().is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() > 1 {
                        return Err(ProvisionError::UnsafeArchiveEntry(format!(
                            "extracted hardlink refused: {}",
                            path.display()
                        )));
                    }
                }
                total = total.checked_add(meta.len()).ok_or_else(|| {
                    ProvisionError::UnsafeArchiveEntry("extracted size overflow".into())
                })?;
                if total > MAX_EXTRACTED_BYTES {
                    return Err(ProvisionError::UnsafeArchiveEntry(format!(
                        "extracted tree exceeds max size ({MAX_EXTRACTED_BYTES})"
                    )));
                }
            } else {
                return Err(ProvisionError::UnsafeArchiveEntry(format!(
                    "extracted special file refused: {}",
                    path.display()
                )));
            }
        }
    }
    Ok(total)
}

fn resolve_companion_dex(
    exe_dir: &Path,
    packaged: bool,
    dev_dex_override: Option<&Path>,
) -> Option<PathBuf> {
    let beside = exe_dir.join(ANDROID_DEX_FILE);
    if is_regular_non_symlink_file(&beside) {
        return Some(beside);
    }
    if !packaged
        && let Some(override_path) = dev_dex_override
        && is_regular_non_symlink_file(override_path)
    {
        return Some(override_path.to_path_buf());
    }
    None
}

async fn verify_cached_sidecar(
    cache_dir: &Path,
    platform: TargetPlatform,
    archive: ArchiveDescriptor,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let Some(expected_archive_sha) = archive.sha256 else {
        return Err(ProvisionError::UnpinnedRelease {
            platform: platform.key().to_owned(),
        });
    };
    if !is_real_directory(cache_dir) {
        return Err(ProvisionError::NotProvisioned(
            "cache directory absent".into(),
        ));
    }
    let manifest_path = cache_dir.join(VERIFIED_MANIFEST_FILE);
    if !is_regular_non_symlink_file(&manifest_path) {
        return Err(ProvisionError::NotProvisioned(
            "cache lacks verified manifest".into(),
        ));
    }
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| ProvisionError::Io(format!("read cache manifest: {e}")))?;
    let manifest: VerifiedCacheManifest = serde_json::from_str(&raw)
        .map_err(|e| ProvisionError::Io(format!("corrupt cache manifest: {e}")))?;
    if manifest.sidecar_version != pin::SIDECAR_VERSION
        || manifest.platform != platform.key()
        || manifest.archive_name != archive.name
        || manifest.archive_sha256 != expected_archive_sha
    {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_archive_sha.to_owned(),
            actual: manifest.archive_sha256,
        });
    }
    let bin_name = platform.binary_file_name();
    let expected_bin_hash =
        manifest.files.get(bin_name).cloned().ok_or_else(|| {
            ProvisionError::NotProvisioned("manifest missing sidecar binary".into())
        })?;
    let bin_path = cache_dir.join(bin_name);
    let check_path = bin_path.clone();
    let actual_hash = tokio::task::spawn_blocking(move || sha256_file_sync(&check_path))
        .await
        .map_err(|e| ProvisionError::Io(e.to_string()))??;
    if actual_hash != expected_bin_hash {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_bin_hash,
            actual: actual_hash,
        });
    }
    let got_ver = ops.read_sidecar_version(&bin_path).await?;
    if !version_matches(&got_ver) {
        return Err(ProvisionError::VersionMismatch {
            expected: expected_version_line(),
            actual: got_ver,
        });
    }
    Ok(bin_path)
}

struct PartDirGuard(PathBuf);

impl Drop for PartDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct InstallLockGuard(std::fs::File);

impl Drop for InstallLockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

async fn acquire_install_lock(lock_path: &Path) -> Result<InstallLockGuard, ProvisionError> {
    let lock_path = lock_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts
            .open(&lock_path)
            .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
        file.lock()
            .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
        Ok(InstallLockGuard(file))
    })
    .await
    .map_err(|e| ProvisionError::LockFailed(e.to_string()))?
}

static IN_PROCESS_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn find_extracted_payload_root(extract_dir: &Path, platform: TargetPlatform) -> PathBuf {
    let bin = platform.binary_file_name();
    if is_regular_non_symlink_file(&extract_dir.join(bin)) {
        return extract_dir.to_path_buf();
    }
    if let Ok(entries) = std::fs::read_dir(extract_dir) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        children.sort();
        if children.len() == 1
            && is_real_directory(&children[0])
            && is_regular_non_symlink_file(&children[0].join(bin))
        {
            return children.remove(0);
        }
    }
    extract_dir.to_path_buf()
}

/// Resolves and verifies the `agent-iphone` sidecar binary using production [`SystemProvisionOps`].
pub async fn provision_sidecar(
    req: &ProvisionRequest<'_>,
) -> Result<ProvisionedSidecar, ProvisionError> {
    provision_sidecar_with_ops(req, &SystemProvisionOps).await
}

/// Deterministic 4-step sidecar resolution and verification:
/// 1. Bundled beside `host_exe`
/// 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`
/// 3. Opt-in atomic HTTPS auto-install (`GOAT2_PHONE_AUTO_INSTALL=1`, fail-closed if `sha256` is `None`)
/// 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`, refused on packaged hosts)
pub async fn provision_sidecar_with_ops(
    req: &ProvisionRequest<'_>,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedSidecar, ProvisionError> {
    let packaged = req.host_exe.is_some_and(is_packaged_host);
    let bin_name = req.platform.binary_file_name();
    let archive = req
        .archive_override
        .unwrap_or_else(|| req.platform.archive());

    // 1. Bundled binary beside `host_exe`.
    if let Some(host_exe) = req.host_exe
        && let Some(host_dir) = host_exe.parent()
    {
        let bundled = host_dir.join(bin_name);
        if std::fs::symlink_metadata(&bundled).is_ok() {
            if !is_regular_non_symlink_file(&bundled) {
                return Err(ProvisionError::NotProvisioned(format!(
                    "bundled {} is not a regular non-symlink file",
                    bundled.display()
                )));
            }
            let got = ops.read_sidecar_version(&bundled).await?;
            if !version_matches(&got) {
                return Err(ProvisionError::VersionMismatch {
                    expected: expected_version_line(),
                    actual: got,
                });
            }
            let dex_path =
                resolve_companion_dex(host_dir, packaged, req.dev_dex_override.as_deref());
            return Ok(ProvisionedSidecar {
                executable: bundled,
                root_dir: host_dir.to_path_buf(),
                dex_path,
                source: ProvisionSource::Bundled,
                platform: req.platform,
            });
        }
    }

    // 2. Verified SHA-256 cache `<data_dir>/tools/agent-iphone/<version>/<platform>/`.
    let cache_dir = cache_dir_for(req.data_dir, req.platform);
    if archive.sha256.is_some() {
        match verify_cached_sidecar(&cache_dir, req.platform, archive, ops).await {
            Ok(exe) => {
                let dex_path =
                    resolve_companion_dex(&cache_dir, packaged, req.dev_dex_override.as_deref());
                return Ok(ProvisionedSidecar {
                    executable: exe,
                    root_dir: cache_dir,
                    dex_path,
                    source: ProvisionSource::VerifiedCache,
                    platform: req.platform,
                });
            }
            // The verified pinned binary cannot load on this OS: downloading the same bytes
            // again cannot help, so report why (#5820).
            Err(ProvisionError::Unrunnable(failure))
                if failure.kind == SidecarFailureKind::HostAbi =>
            {
                return Err(ProvisionError::Unrunnable(failure));
            }
            Err(_) => {}
        }
    }

    // 3. Opt-in atomic HTTPS auto-install (strictly fail-closed when pin sha256 is None).
    if req.auto_install {
        if let Some(expected_sha) = archive.sha256 {
            let exe = auto_install_pinned(req, archive, expected_sha, ops).await?;
            let dex_path =
                resolve_companion_dex(&cache_dir, packaged, req.dev_dex_override.as_deref());
            return Ok(ProvisionedSidecar {
                executable: exe,
                root_dir: cache_dir,
                dex_path,
                source: ProvisionSource::AutoInstalled,
                platform: req.platform,
            });
        }
        // On packaged hosts, never fall back to dev overrides; fail closed immediately.
        if packaged || req.dev_bin_override.is_none() {
            return Err(ProvisionError::UnpinnedRelease {
                platform: req.platform.key().to_owned(),
            });
        }
    }

    // 4. Unpackaged dev override (`GOAT2_PHONE_BIN` / `AGENT_IPHONE_BIN`) — NEVER on packaged hosts.
    if !packaged
        && let Some(override_bin) = req.dev_bin_override.as_deref()
        && is_regular_non_symlink_file(override_bin)
    {
        let root_dir = override_bin
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let dex_path = resolve_companion_dex(&root_dir, false, req.dev_dex_override.as_deref());
        return Ok(ProvisionedSidecar {
            executable: override_bin.to_path_buf(),
            root_dir,
            dex_path,
            source: ProvisionSource::DevOverride,
            platform: req.platform,
        });
    }

    if archive.sha256.is_none() {
        Err(ProvisionError::UnpinnedRelease {
            platform: req.platform.key().to_owned(),
        })
    } else {
        Err(ProvisionError::NotProvisioned(format!(
            "enable {AUTO_INSTALL_ENV}=1 or bundle {bin_name} beside the host"
        )))
    }
}

async fn auto_install_pinned(
    req: &ProvisionRequest<'_>,
    archive: ArchiveDescriptor,
    expected_sha: &str,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;
    let cache_dir = cache_dir_for(req.data_dir, req.platform);
    let version_dir = cache_dir
        .parent()
        .ok_or_else(|| ProvisionError::Io("cache dir has no parent".into()))?;
    ensure_private_dir(version_dir)?;

    let lock_path = version_dir.join(format!("{}.install.lock", req.platform.key()));
    let _lock = acquire_install_lock(&lock_path).await?;

    // Re-check cache after acquiring the install lock.
    if let Ok(exe) = verify_cached_sidecar(&cache_dir, req.platform, archive, ops).await {
        return Ok(exe);
    }

    let nonce = uuid::Uuid::new_v4().simple();
    let part_dir = version_dir.join(format!(
        "{}.part-{}-{}",
        req.platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_dir)?;
    let _part_guard = PartDirGuard(part_dir.clone());

    let archive_path = part_dir.join(archive.name);
    let url = pin::archive_download_url(archive);
    let actual_sha = ops
        .download_to_file(&url, &archive_path, MAX_ARCHIVE_BYTES, DOWNLOAD_TIMEOUT)
        .await?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_sha.to_owned(),
            actual: actual_sha,
        });
    }

    let extract_dir = part_dir.join("extracted");
    ensure_private_dir(&extract_dir)?;
    safe_extract_archive(&archive_path, req.platform.is_zip(), &extract_dir).await?;

    let payload_root = find_extracted_payload_root(&extract_dir, req.platform);
    let bin_name = req.platform.binary_file_name();
    let staged_bin = payload_root.join(bin_name);
    if !is_regular_non_symlink_file(&staged_bin) {
        return Err(ProvisionError::ExtractFailed(format!(
            "extracted archive missing {bin_name}"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged_bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", staged_bin.display())))?;
    }

    let got_ver = ops.read_sidecar_version(&staged_bin).await?;
    if !version_matches(&got_ver) {
        return Err(ProvisionError::VersionMismatch {
            expected: expected_version_line(),
            actual: got_ver,
        });
    }

    let mut files = BTreeMap::new();
    let bin_hash = {
        let p = staged_bin.clone();
        tokio::task::spawn_blocking(move || sha256_file_sync(&p))
            .await
            .map_err(|e| ProvisionError::Io(e.to_string()))??
    };
    files.insert(bin_name.to_owned(), bin_hash);
    let dex_candidate = payload_root.join(ANDROID_DEX_FILE);
    if is_regular_non_symlink_file(&dex_candidate) {
        let dex_hash = tokio::task::spawn_blocking(move || sha256_file_sync(&dex_candidate))
            .await
            .map_err(|e| ProvisionError::Io(e.to_string()))??;
        files.insert(ANDROID_DEX_FILE.to_owned(), dex_hash);
    }

    let manifest = VerifiedCacheManifest {
        sidecar_version: pin::SIDECAR_VERSION.to_owned(),
        platform: req.platform.key().to_owned(),
        archive_name: archive.name.to_owned(),
        archive_sha256: expected_sha.to_owned(),
        files,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| ProvisionError::Io(format!("serialize manifest: {e}")))?;
    let mut mf = create_private_file(&payload_root.join(VERIFIED_MANIFEST_FILE))?;
    std::io::Write::write_all(&mut mf, &manifest_bytes)
        .map_err(|e| ProvisionError::Io(format!("write manifest: {e}")))?;
    drop(mf);

    if std::fs::symlink_metadata(&cache_dir).is_ok() {
        let _ = std::fs::remove_dir_all(&cache_dir);
    }
    std::fs::rename(&payload_root, &cache_dir).map_err(|e| {
        ProvisionError::Io(format!(
            "atomic rename {} -> {}: {e}",
            payload_root.display(),
            cache_dir.display()
        ))
    })?;

    Ok(cache_dir.join(bin_name))
}
