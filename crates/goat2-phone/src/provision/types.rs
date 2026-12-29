//! Sidecar provisioning constants, target platform metadata, error types, and environment helpers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use crate::pin::{self, ArchiveDescriptor};
use crate::protocol::PhoneError;
use crate::sidecar_failure::{SidecarFailure, SidecarFailureKind};

use super::cache::is_regular_non_symlink_file;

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

/// Input to [`super::provision_sidecar`].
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

/// Operations abstracted for deterministic unit testing of [`super::provision_sidecar_with_ops`].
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

pub(super) fn expected_version_line() -> String {
    format!("agent-iphone {}", pin::SIDECAR_VERSION)
}

pub(super) fn version_matches(actual: &str) -> bool {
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
