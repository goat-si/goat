//! Atomic, SHA-256-verified cross-OS `cua-driver` provisioning for non-macOS and unpackaged hosts.
//!
//! Deterministic resolution order ([provision_driver]):
//! 1. Bundled `cua-driver(.exe)` beside `host_exe`: regular non-symlink file, every required
//!    platform companion present as a regular non-symlink file, and `--version` matching
//!    [super::pin::DRIVER_VERSION]. Packaged builds whose platform bundles `cua-driver` (Windows /
//!    macOS) fail closed ([ProvisionError::PackagedDriverUnavailable]) if missing or corrupt and
//!    never execute unverified `PATH` binaries. Packaged Linux releases intentionally omit the
//!    bundled driver while the Linux ABI floor stays at glibc 2.28; if a bundled Linux driver is
//!    present it is still verified fail-closed, and if absent packaged Linux falls through to the
//!    pinned SHA-256 verified cache (step 2) and opt-in atomic HTTPS auto-install (step 3) without
//!    ever consulting unverified `GOAT2_CUA_DRIVER` / `PATH` overrides.
//! 2. Verified cache `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`: private non-symlink
//!    directory whose `.verified-manifest.json` matches the pinned [super::pin::Archive] SHA-256
//!    and every required file's current SHA-256, plus `--version` matching [super::pin::DRIVER_VERSION].
//! 3. Opt-in atomic HTTPS auto-install from [super::pin::Archive] (zero `gh` CLI runtime
//!    dependency): bounded timeout and byte cap, SHA-256 verified BEFORE extraction, safe
//!    pre- and post-extraction validation rejecting `..`, absolute paths, drive prefixes,
//!    symlinks, and hardlinks into `<dest>.part-<pid>-<nonce>`, companion and `--version`
//!    verification, and atomic rename under an exclusive install lock (self-healing corrupt
//!    caches when auto-install is opted in).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::pin;

/// Environment variable enabling opt-in atomic HTTPS driver auto-install on unpackaged hosts.
pub const AUTO_INSTALL_ENV: &str = "GOAT2_CUA_AUTO_INSTALL";

/// Release download base URL for pinned `goat-cu` archives (strictly HTTPS): the public binary
/// mirror [pin::RELEASES_REPO], since the source repository is private.
pub const RELEASE_DOWNLOAD_BASE_URL: &str =
    "https://github.com/goat-si/goat-cu-releases/releases/download";

/// Maximum wall-clock time allowed for downloading a pinned driver archive.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Hard byte cap for downloaded driver archives (256 MiB).
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

/// Hard byte cap for total extracted archive bytes (512 MiB, defends against zip bombs).
pub const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;

/// Bounded timeout for `cua-driver --version` and archive inspection/extraction tools.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

/// Verification manifest written inside a verified cache directory (`0600` on Unix).
pub const VERIFIED_MANIFEST_FILE: &str = ".verified-manifest.json";

/// Linux companion layout shipped in `cua-driver-rs-<ver>-linux-<arch>-binary.tar.gz`.
pub const LINUX_REQUIRED_ENTRIES: &[&str] = &[
    "cua-driver",
    "cua-cursor-theme",
    "wayland-helper/install.sh",
    "wayland-helper/winrects@cua/metadata.json",
    "wayland-helper/winrects@cua/extension.js",
];

/// Windows companion layout shipped in `cua-driver-rs-<ver>-windows-<arch>-binary.zip`.
pub const WINDOWS_REQUIRED_ENTRIES: &[&str] = &[
    "cua-driver.exe",
    "cua-cursor-theme.exe",
    "cua-driver-uia.exe",
];

/// Unpackaged macOS companion layout shipped in `cua-driver-rs-<ver>-darwin-universal-binary.tar.gz`.
pub const DARWIN_REQUIRED_ENTRIES: &[&str] = &["cua-driver", "cua-cursor-theme"];

/// Supported host platforms that have a pinned `cua-driver` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    DarwinUniversal,
    LinuxArm64,
    LinuxX86_64,
    WindowsArm64,
    WindowsX86_64,
}

impl TargetPlatform {
    pub fn from_os_arch(os: &str, arch: &str) -> Option<Self> {
        match (os, arch) {
            ("macos", "aarch64" | "x86_64") => Some(Self::DarwinUniversal),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("linux", "x86_64") => Some(Self::LinuxX86_64),
            ("windows", "aarch64") => Some(Self::WindowsArm64),
            ("windows", "x86_64") => Some(Self::WindowsX86_64),
            _ => None,
        }
    }

    pub fn current() -> Option<Self> {
        Self::from_os_arch(std::env::consts::OS, std::env::consts::ARCH)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::DarwinUniversal => "darwin-universal",
            Self::LinuxArm64 => "linux-arm64",
            Self::LinuxX86_64 => "linux-x86_64",
            Self::WindowsArm64 => "windows-arm64",
            Self::WindowsX86_64 => "windows-x86_64",
        }
    }

    pub fn archive(self) -> pin::Archive {
        match self {
            Self::DarwinUniversal => pin::DARWIN_UNIVERSAL,
            Self::LinuxArm64 => pin::LINUX_ARM64,
            Self::LinuxX86_64 => pin::LINUX_X86_64,
            Self::WindowsArm64 => pin::WINDOWS_ARM64,
            Self::WindowsX86_64 => pin::WINDOWS_X86_64,
        }
    }

    pub fn driver_file_name(self) -> &'static str {
        match self {
            Self::WindowsArm64 | Self::WindowsX86_64 => "cua-driver.exe",
            Self::DarwinUniversal | Self::LinuxArm64 | Self::LinuxX86_64 => "cua-driver",
        }
    }

    pub fn required_entries(self) -> &'static [&'static str] {
        match self {
            Self::LinuxArm64 | Self::LinuxX86_64 => LINUX_REQUIRED_ENTRIES,
            Self::WindowsArm64 | Self::WindowsX86_64 => WINDOWS_REQUIRED_ENTRIES,
            Self::DarwinUniversal => DARWIN_REQUIRED_ENTRIES,
        }
    }

    pub fn executable_entries(self) -> &'static [&'static str] {
        match self {
            Self::LinuxArm64 | Self::LinuxX86_64 => &[
                "cua-driver",
                "cua-cursor-theme",
                "wayland-helper/install.sh",
            ],
            Self::DarwinUniversal => &["cua-driver", "cua-cursor-theme"],
            Self::WindowsArm64 | Self::WindowsX86_64 => &[],
        }
    }

    pub fn is_zip(self) -> bool {
        matches!(self, Self::WindowsArm64 | Self::WindowsX86_64)
    }

    pub fn is_linux(self) -> bool {
        matches!(self, Self::LinuxArm64 | Self::LinuxX86_64)
    }
}

/// Where the verified `cua-driver` executable was resolved from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisionSource {
    /// Bundled beside `goat2-host(.exe)` (desktop `resources/bin/` or server core archive).
    Bundled,
    /// Bundled inside an ephemeral Linux AppImage mount and materialized into the stable cache.
    BundledMaterialized,
    /// Previously installed and SHA-256-verified in `<data_dir>/cua-driver/<version>/<platform>/`.
    VerifiedCache,
    /// Freshly downloaded, SHA-256-verified, extracted, and atomically installed into cache.
    AutoInstalled,
}

/// Verified driver resolution result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisionedDriver {
    pub executable: PathBuf,
    pub root_dir: PathBuf,
    pub source: ProvisionSource,
    pub platform: TargetPlatform,
}

/// Input to [provision_driver].
#[derive(Debug, Clone)]
pub struct ProvisionRequest<'a> {
    pub data_dir: &'a Path,
    pub host_exe: Option<&'a Path>,
    pub platform: TargetPlatform,
    pub packaged: bool,
    pub auto_install: bool,
}

/// Failure modes for cross-OS driver provisioning.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProvisionError {
    #[error("packaged build lacks a valid bundled cua-driver: {0}")]
    PackagedDriverUnavailable(String),
    #[error("pinned cua-driver is not provisioned ({0})")]
    NotProvisioned(String),
    #[error("refusing non-HTTPS or malformed download URL: {0}")]
    InvalidUrl(String),
    #[error("failed to download pinned cua-driver archive: {0}")]
    DownloadFailed(String),
    #[error("pinned cua-driver archive exceeded maximum size of {max_bytes} bytes")]
    DownloadTooLarge { max_bytes: u64 },
    #[error("SHA-256 mismatch for pinned archive (expected {expected}, got {actual})")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("refusing unsafe archive entry: {0}")]
    UnsafeArchiveEntry(String),
    #[error("failed to extract pinned archive: {0}")]
    ExtractFailed(String),
    #[error("missing required companion file: {rel_path}")]
    MissingCompanion { rel_path: String },
    #[error("cua-driver version mismatch (expected '{expected}', got '{actual}')")]
    VersionMismatch { expected: String, actual: String },
    #[error("failed to acquire driver install lock: {0}")]
    LockFailed(String),
    #[error("I/O error during driver provisioning: {0}")]
    Io(String),
}

/// Returns whether opt-in auto-install is enabled via [AUTO_INSTALL_ENV].
pub fn auto_install_enabled_from_env() -> bool {
    std::env::var(AUTO_INSTALL_ENV).ok().is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Canonical HTTPS download URL for a pinned `goat-cu` archive.
pub fn archive_download_url(archive: pin::Archive) -> String {
    format!(
        "{RELEASE_DOWNLOAD_BASE_URL}/{}/{}",
        pin::RELEASE_TAG,
        archive.name
    )
}

/// Canonical verified cache directory `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`.
pub fn cache_dir_for(data_dir: &Path, platform: TargetPlatform) -> PathBuf {
    data_dir
        .join("cua-driver")
        .join(pin::DRIVER_VERSION)
        .join(platform.key())
}

/// Rollback backup directory `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>.previous`.
pub fn previous_cache_dir_for(data_dir: &Path, platform: TargetPlatform) -> PathBuf {
    data_dir
        .join("cua-driver")
        .join(pin::DRIVER_VERSION)
        .join(format!("{}.previous", platform.key()))
}

/// True when `path` resides inside an ephemeral Linux AppImage FUSE mount (`/tmp/.mount_*` or
/// `/var/tmp/.mount_*`) whose randomized mount path changes across restarts.
pub fn is_ephemeral_appimage_mount(path: &Path) -> bool {
    let mut comps = path.components();
    if !matches!(comps.next(), Some(Component::RootDir)) {
        return false;
    }
    match comps.next() {
        Some(Component::Normal(first)) if first == "tmp" => matches!(
            comps.next(),
            Some(Component::Normal(mount)) if mount.to_string_lossy().starts_with(".mount_")
        ),
        Some(Component::Normal(first)) if first == "var" => {
            matches!(comps.next(), Some(Component::Normal(second)) if second == "tmp")
                && matches!(
                    comps.next(),
                    Some(Component::Normal(mount)) if mount.to_string_lossy().starts_with(".mount_")
                )
        }
        _ => false,
    }
}

/// True when `host_exe` lives inside a packaged GOAT 2 desktop app or server core archive.
pub fn is_packaged_host(host_exe: &Path) -> bool {
    if super::driver::enclosing_bundle(host_exe).is_some() {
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

/// Operations abstracted for deterministic unit testing of [provision_driver].
#[async_trait]
pub trait ProvisionOps: Send + Sync {
    /// Downloads `url` into `dest_file` (creating it exclusively), enforcing HTTPS, `timeout`,
    /// and `max_bytes`, returning the lowercase SHA-256 hex digest of the written file.
    async fn download_to_file(
        &self,
        url: &str,
        dest_file: &Path,
        max_bytes: u64,
        timeout: Duration,
    ) -> Result<String, ProvisionError>;

    /// Executes `driver_exe --version` with cleared env and bounded timeout, returning stdout.
    async fn read_driver_version(&self, driver_exe: &Path) -> Result<String, ProvisionError>;
}

/// Resolves the user's home directory with `HOME` -> `USERPROFILE` -> `HOMEDRIVE+HOMEPATH`
/// fallback so Windows hosts and drivers never fail when `HOME` is unset (`WL-103`).
pub fn resolve_home_dir_from(
    home: Option<&std::ffi::OsStr>,
    userprofile: Option<&std::ffi::OsStr>,
    homedrive: Option<&std::ffi::OsStr>,
    homepath: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    fn non_empty(v: Option<&std::ffi::OsStr>) -> Option<&std::ffi::OsStr> {
        v.filter(|s| !s.is_empty() && !s.to_string_lossy().trim().is_empty())
    }
    if let Some(h) = non_empty(home) {
        return Some(PathBuf::from(h));
    }
    if let Some(up) = non_empty(userprofile) {
        return Some(PathBuf::from(up));
    }
    if let (Some(drive), Some(path)) = (non_empty(homedrive), non_empty(homepath)) {
        let mut combined = std::ffi::OsString::from(drive);
        combined.push(path);
        return Some(PathBuf::from(combined));
    }
    None
}

/// Resolves the current process's home directory using [resolve_home_dir_from].
pub fn default_home_dir() -> Option<PathBuf> {
    resolve_home_dir_from(
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("HOMEDRIVE").as_deref(),
        std::env::var_os("HOMEPATH").as_deref(),
    )
}

/// Minimal safe environment preserved when invoking `cua-driver --version` (`WL-110`):
/// preserves `SYSTEMROOT` and `WINDIR` (case-insensitive) so Windows DLL loading, Side-by-Side
/// manifests, and crypto APIs initialize reliably after `env_clear()`.
pub fn driver_version_env(
    host_env: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    host_env
        .into_iter()
        .filter(|(k, v)| {
            !v.is_empty()
                && (k.eq_ignore_ascii_case("SYSTEMROOT") || k.eq_ignore_ascii_case("WINDIR"))
        })
        .collect()
}

/// Real cross-OS provisioning operations (system `curl` over HTTPS + `cua-driver --version`).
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
        let mut cmd = tokio::process::Command::new(curl_program());
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
        cmd.env_clear()
            .envs(std::env::vars().filter(|(k, _)| {
                [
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
                .any(|allowed| allowed.eq_ignore_ascii_case(k))
            }))
            .args([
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

        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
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

    async fn read_driver_version(&self, driver_exe: &Path) -> Result<String, ProvisionError> {
        #[cfg(all(test, target_os = "macos"))]
        let mut cmd = crate::cua::test_script::tokio_command_for_test_executable(driver_exe);
        #[cfg(not(all(test, target_os = "macos")))]
        let mut cmd = tokio::process::Command::new(driver_exe);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
        cmd.env_clear()
            .envs(driver_version_env(std::env::vars()))
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child =
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|e| {
                ProvisionError::Io(format!(
                    "failed to start {} --version: {e}",
                    driver_exe.display()
                ))
            })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProvisionError::Io("driver stdout unavailable".into()))?;
        let out = tokio::time::timeout(TOOL_TIMEOUT, async {
            let mut buf = Vec::new();
            let mut limited = (&mut stdout).take(4096);
            limited
                .read_to_end(&mut buf)
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            let status = child
                .wait()
                .await
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            if !status.success() {
                return Err(ProvisionError::VersionMismatch {
                    expected: expected_version_line(),
                    actual: format!("exited with {status}"),
                });
            }
            Ok(String::from_utf8_lossy(&buf).trim().to_owned())
        })
        .await;

        match out {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(ProvisionError::VersionMismatch {
                    expected: expected_version_line(),
                    actual: "timed out".into(),
                })
            }
        }
    }
}

mod verification;
use verification::*;
pub use verification::{
    safe_extract_archive, validate_archive_entry_path, validate_https_url, validate_tar_gz_archive,
    validate_zip_archive,
};

mod installation;
use installation::*;
#[cfg(any(not(any(unix, windows)), test))]
#[allow(unused_imports, reason = "preserve crate-visible provisioning paths")]
pub(crate) use installation::{is_install_lock_stale, recover_stale_install_lock_with};

/// Returns whether packaged release archives for `platform` bundle direct `cua-driver` beside `host_exe`.
///
/// Matches `CUA_DRIVER_BUNDLE_PLATFORMS = ["windows"]` in `scripts/release/server-archive-layout.ts`
/// and `.github/workflows/goat2-release.yml`:
/// - Only Windows packaged releases bundle direct `cua-driver.exe` beside `host_exe`.
/// - Linux packaged releases omit `cua-driver` to preserve the glibc 2.28 ABI floor.
/// - macOS desktop `.app` builds use the signed `GOAT 2 Computer Use.app` helper bundle path in
///   `helper.rs`, while macOS server archives (`goat2-host-darwin-*.tar.gz`) ship `runtime-manifest.json`
///   without a bundled `cua-driver`.
///
/// Packaged hosts on non-bundled platforms still verify fail-closed if a bundled `cua-driver` entry
/// exists beside `host_exe`, and otherwise resolve through the SHA-256 verified cache and opt-in
/// `GOAT2_CUA_AUTO_INSTALL=1` flow instead of dead-ending in `PackagedDriverUnavailable`.
pub const fn platform_bundles_driver_in_package(platform: TargetPlatform) -> bool {
    matches!(
        platform,
        TargetPlatform::WindowsX86_64 | TargetPlatform::WindowsArm64
    )
}

/// Resolves or provisions a verified `cua-driver` executable following the deterministic order:
/// (a) bundled beside `host_exe` (packaged builds whose platform bundles direct `cua-driver` fail
///     closed if missing/corrupt; packaged Linux and macOS server builds still verify fail-closed
///     when a bundled driver entry exists, and fall through to step (b)/(c) when omitted from the
///     package; Linux binaries inside ephemeral `/tmp/.mount_*` AppImage mounts materialize into
///     the stable cache);
/// (b) verified cache `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`;
/// (c) opt-in atomic HTTPS auto-install from [pin::Archive] (self-healing corrupt caches).
pub async fn provision_driver(
    request: &ProvisionRequest<'_>,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    // (a) Bundled driver beside host_exe.
    if let Some(host_exe) = request.host_exe
        && let Some(bin_dir) = host_exe.parent()
    {
        let bundled_exe = bin_dir.join(request.platform.driver_file_name());
        if request.packaged {
            let bundled_entry_present = std::fs::symlink_metadata(&bundled_exe).is_ok();
            if !bundled_entry_present && !platform_bundles_driver_in_package(request.platform) {
                // Packaged Linux and macOS server archives intentionally omit direct `cua-driver`
                // beside `host_exe`; continue to the pinned SHA-256 verified cache and opt-in
                // atomic HTTPS installer below (never falling back to PATH / env).
            } else {
                if !is_regular_non_symlink_file(&bundled_exe) {
                    return Err(ProvisionError::PackagedDriverUnavailable(format!(
                        "expected regular bundled {} beside {}; reinstall a complete GOAT 2 build",
                        request.platform.driver_file_name(),
                        host_exe.display()
                    )));
                }
                let verified = verify_driver_directory(bin_dir, request.platform, ops)
                    .await
                    .map_err(|e| ProvisionError::PackagedDriverUnavailable(e.to_string()))?;
                if request.platform.is_linux() && is_ephemeral_appimage_mount(bin_dir) {
                    return materialize_bundled_to_cache(
                        bin_dir,
                        request.data_dir,
                        request.platform,
                        ops,
                    )
                    .await
                    .map_err(|e| ProvisionError::PackagedDriverUnavailable(e.to_string()));
                }
                return Ok(ProvisionedDriver {
                    executable: verified,
                    root_dir: bin_dir.to_path_buf(),
                    source: ProvisionSource::Bundled,
                    platform: request.platform,
                });
            }
        } else if is_regular_non_symlink_file(&bundled_exe)
            && let Ok(verified) = verify_driver_directory(bin_dir, request.platform, ops).await
        {
            if request.platform.is_linux() && is_ephemeral_appimage_mount(bin_dir) {
                return materialize_bundled_to_cache(
                    bin_dir,
                    request.data_dir,
                    request.platform,
                    ops,
                )
                .await;
            }
            return Ok(ProvisionedDriver {
                executable: verified,
                root_dir: bin_dir.to_path_buf(),
                source: ProvisionSource::Bundled,
                platform: request.platform,
            });
        }
    } else if request.packaged && platform_bundles_driver_in_package(request.platform) {
        return Err(ProvisionError::PackagedDriverUnavailable(
            "could not determine host executable directory".into(),
        ));
    }

    // (b) Verified cache `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`.
    let cache_dir = cache_dir_for(request.data_dir, request.platform);
    match verify_cached_driver(&cache_dir, request.platform, ops).await {
        Ok(exe) => {
            return Ok(ProvisionedDriver {
                executable: exe,
                root_dir: cache_dir,
                source: ProvisionSource::VerifiedCache,
                platform: request.platform,
            });
        }
        Err(cache_err) => {
            if !request.auto_install {
                return Err(ProvisionError::NotProvisioned(format!(
                    "{cache_err}; run `{}` on this host (or set {AUTO_INSTALL_ENV}=1) to install pinned cua-driver {}",
                    super::driver_setup::INSTALL_DRIVER_COMMAND,
                    pin::DRIVER_VERSION
                )));
            }
        }
    }

    // (c) Opt-in atomic HTTPS auto-install (also self-heals corrupt cache).
    atomic_install_to_cache(request.data_dir, request.platform, ops).await
}

#[cfg(test)]
#[cfg(test)]
mod tests;
