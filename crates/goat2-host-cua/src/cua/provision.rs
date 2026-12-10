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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct VerifiedCacheManifest {
    driver_version: String,
    platform: String,
    archive_name: String,
    archive_sha256: String,
    files: BTreeMap<String, String>,
}

fn expected_version_line() -> String {
    format!("cua-driver {}", pin::DRIVER_VERSION)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn sha256_file_sync(path: &Path) -> Result<String, ProvisionError> {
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

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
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
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(ProvisionError::Io(format!(
                "{} is not a directory owned by this user",
                dir.display()
            )));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", dir.display())))?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))?;
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", dir.display())))?;
        if !meta.file_type().is_dir()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(ProvisionError::Io(format!(
                "{} is a symlink or reparse point, refusing private dir",
                dir.display()
            )));
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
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

/// Validates a download URL is strictly HTTPS without control characters or whitespace.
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
    let path = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(seg) => {
                if seg.is_empty() {
                    return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
            }
        }
    }
    Ok(clean)
}

/// Pure-Rust ZIP Central Directory validator: rejects path traversal, absolute paths, drive
/// prefixes, Unix symlinks/special files, encrypted entries, and zip bombs exceeding
/// [MAX_EXTRACTED_BYTES] BEFORE any extractor runs.
pub fn validate_zip_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let data = std::fs::read(archive_path)
        .map_err(|e| ProvisionError::ExtractFailed(format!("read zip: {e}")))?;
    if data.len() < 22 {
        return Err(ProvisionError::ExtractFailed(
            "zip archive truncated".into(),
        ));
    }
    // Locate End of Central Directory record (signature 0x06054b50) within the trailing 64 KiB + 22.
    let search_start = data.len().saturating_sub(65_557);
    let mut eocd_pos = None;
    for pos in (search_start..=data.len() - 22).rev() {
        if &data[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize;
            if pos + 22 + comment_len == data.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| {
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
        .ok_or_else(|| {
            ProvisionError::ExtractFailed("invalid zip central directory bounds".into())
        })?;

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
                "zip entry '{name}' has unsupported file type mode 0o{unix_mode:o}"
            )));
        }

        total_uncompressed = total_uncompressed
            .checked_add(uncompressed)
            .ok_or_else(|| {
                ProvisionError::UnsafeArchiveEntry("zip uncompressed size overflow".into())
            })?;
        if total_uncompressed > MAX_EXTRACTED_BYTES {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip archive exceeds maximum extracted size ({MAX_EXTRACTED_BYTES} bytes)"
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

async fn run_tool_bounded(
    program: &Path,
    args: &[&Path],
) -> Result<std::process::Output, ProvisionError> {
    let mut cmd = tokio::process::Command::new(program);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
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

/// Pre-extraction validator for `.tar.gz` archives: checks every entry path and rejects symlinks,
/// hardlinks, FIFOs, and device nodes BEFORE extraction.
pub async fn validate_tar_gz_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let tar = tar_program();
    let list = run_tool_bounded(&tar, &[Path::new("-tzf"), archive_path]).await?;
    if !list.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tzf failed: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        )));
    }
    let names_out = String::from_utf8_lossy(&list.stdout);
    let mut count = 0usize;
    for line in names_out.lines() {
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

/// Safely validates and extracts a verified archive into `dest_dir` (which must already exist and
/// be empty). Refuses traversal, absolute paths, symlinks, hardlinks, and zip bombs.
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

/// Post-extraction audit: rejects any symlink, hardlink (`nlink > 1`), special file, or
/// oversized extracted tree.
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
                        "extracted tree exceeds maximum size ({MAX_EXTRACTED_BYTES} bytes)"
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

/// Verifies every required companion exists under `root` as a regular non-symlink file and
/// confirms `cua-driver --version` matches [pin::DRIVER_VERSION].
async fn verify_driver_directory(
    root: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    for rel in platform.required_entries() {
        let full = root.join(rel);
        if !is_regular_non_symlink_file(&full) {
            return Err(ProvisionError::MissingCompanion {
                rel_path: (*rel).to_owned(),
            });
        }
    }
    let driver = root.join(platform.driver_file_name());
    let got = ops.read_driver_version(&driver).await?;
    let want = expected_version_line();
    if got != want {
        return Err(ProvisionError::VersionMismatch {
            expected: want,
            actual: got,
        });
    }
    Ok(driver)
}

/// Verifies an existing cached installation against `.verified-manifest.json`, current file
/// SHA-256 hashes, regular non-symlink invariants, companions, and `--version`.
async fn verify_cached_driver(
    cache_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    verify_cached_driver_with_archive(cache_dir, platform, platform.archive(), ops).await
}

async fn verify_cached_driver_with_archive(
    cache_dir: &Path,
    platform: TargetPlatform,
    archive: pin::Archive,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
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
    if manifest.driver_version != pin::DRIVER_VERSION
        || manifest.platform != platform.key()
        || manifest.archive_name != archive.name
        || manifest.archive_sha256 != archive.sha256
    {
        return Err(ProvisionError::Sha256Mismatch {
            expected: archive.sha256.to_owned(),
            actual: manifest.archive_sha256,
        });
    }
    let dir_owned = cache_dir.to_path_buf();
    let manifest_files = manifest.files.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        for rel in platform.required_entries() {
            let expected_hash =
                manifest_files
                    .get(*rel)
                    .ok_or_else(|| ProvisionError::MissingCompanion {
                        rel_path: (*rel).to_owned(),
                    })?;
            let file_path = dir_owned.join(rel);
            if !is_regular_non_symlink_file(&file_path) {
                return Err(ProvisionError::MissingCompanion {
                    rel_path: (*rel).to_owned(),
                });
            }
            let actual_hash = sha256_file_sync(&file_path)?;
            if actual_hash != *expected_hash {
                return Err(ProvisionError::Sha256Mismatch {
                    expected: expected_hash.clone(),
                    actual: actual_hash,
                });
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    verify_driver_directory(cache_dir, platform, ops).await
}

/// RAII cleanup for `<dest>.part-<pid>-<nonce>` staging directories.
struct PartDirGuard(PathBuf);

impl Drop for PartDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exclusive cross-process lock guard for atomic driver installation (`WL-107`).
///
/// - Unix: kernel `flock(LOCK_EX)` on an `O_NOFOLLOW` `0600` file descriptor (auto-released by
///   kernel on crash).
/// - Windows: kernel `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` on an open
///   file handle (auto-released by kernel on `TerminateProcess` / crash, preventing permanent
///   deadlock).
struct InstallLockGuard {
    #[cfg(any(unix, windows))]
    _file: std::fs::File,
    #[cfg(not(any(unix, windows)))]
    path: PathBuf,
}

#[cfg(not(any(unix, windows)))]
impl Drop for InstallLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Evaluates whether an on-disk `.install.lock` file is stale (written before `boot_time_ms` or
/// owned by a PID that is no longer alive) so crashed installs recover cleanly (`WL-107`).
#[cfg(any(not(any(unix, windows)), test))]
pub(crate) fn is_install_lock_stale<F, B>(
    lock_path: &Path,
    is_process_alive: F,
    boot_time_ms: B,
) -> bool
where
    F: Fn(u32) -> bool,
    B: Fn() -> u64,
{
    let Ok(meta) = std::fs::symlink_metadata(lock_path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let boot_cutoff = boot_time_ms().saturating_sub(5_000);
    if boot_cutoff > 0
        && let Ok(modified) = meta.modified()
        && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
    {
        let mtime_ms = dur.as_millis().min(u128::from(u64::MAX)) as u64;
        if mtime_ms < boot_cutoff {
            return true;
        }
    }
    let Ok(content) = std::fs::read_to_string(lock_path) else {
        return false;
    };
    let trimmed = content.trim();
    let pid = trimmed.parse::<u32>().ok().or_else(|| {
        serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| v.get("pid").and_then(serde_json::Value::as_u64))
            .and_then(|p| u32::try_from(p).ok())
    });
    match pid {
        Some(p) if p > 0 => !is_process_alive(p),
        _ => false,
    }
}

/// Attempts to prune a stale `.install.lock` file (only when [is_install_lock_stale] returns true).
#[cfg(any(not(any(unix, windows)), test))]
pub(crate) fn recover_stale_install_lock_with<F, B>(
    lock_path: &Path,
    is_process_alive: F,
    boot_time_ms: B,
) -> bool
where
    F: Fn(u32) -> bool,
    B: Fn() -> u64,
{
    if is_install_lock_stale(lock_path, is_process_alive, boot_time_ms) {
        std::fs::remove_file(lock_path).is_ok()
    } else {
        false
    }
}

async fn acquire_install_lock(lock_path: &Path) -> Result<InstallLockGuard, ProvisionError> {
    let lock_path = lock_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&lock_path)
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            let meta = file
                .metadata()
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            if !meta.file_type().is_file() {
                return Err(ProvisionError::LockFailed(format!(
                    "{} is not a regular file",
                    lock_path.display()
                )));
            }
            if meta.mode() & 0o077 != 0 {
                let _ =
                    std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600));
            }
            // SAFETY: file descriptor is open and valid for the duration of flock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(ProvisionError::LockFailed(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
            let _ = file.set_len(0);
            let _ = writeln!(file, "{}", std::process::id());
            let _ = file.sync_all();
            Ok(InstallLockGuard { _file: file })
        }
        #[cfg(windows)]
        {
            use std::io::Write;
            use std::os::windows::io::AsRawHandle;
            const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
            const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
            #[repr(C)]
            struct Overlapped {
                internal: usize,
                internal_high: usize,
                offset: u32,
                offset_high: u32,
                h_event: *mut std::ffi::c_void,
            }
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn LockFileEx(
                    h_file: *mut std::ffi::c_void,
                    dw_flags: u32,
                    dw_reserved: u32,
                    n_number_of_bytes_to_lock_low: u32,
                    n_number_of_bytes_to_lock_high: u32,
                    lp_overlapped: *mut Overlapped,
                ) -> i32;
            }
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                let mut overlapped = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: std::ptr::null_mut(),
                };
                // SAFETY: `file` is open and valid; `LockFileEx` locks byte 0 exclusively and
                // Windows automatically releases the kernel lock if this process terminates.
                let locked = unsafe {
                    LockFileEx(
                        file.as_raw_handle(),
                        LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                        0,
                        1,
                        0,
                        &mut overlapped,
                    )
                };
                if locked != 0 {
                    let _ = file.set_len(0);
                    let _ = writeln!(file, "{}", std::process::id());
                    let _ = file.sync_all();
                    return Ok(InstallLockGuard { _file: file });
                }
                if std::time::Instant::now() >= deadline {
                    return Err(ProvisionError::LockFailed(format!(
                        "timed out waiting for {}",
                        lock_path.display()
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            use std::io::Write;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&lock_path)
                {
                    Ok(mut f) => {
                        let _ = writeln!(f, "{}", std::process::id());
                        return Ok(InstallLockGuard { path: lock_path });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        if recover_stale_install_lock_with(
                            &lock_path,
                            super::helper::default_process_alive,
                            super::helper::default_boot_time_ms,
                        ) {
                            continue;
                        }
                        if std::time::Instant::now() >= deadline {
                            return Err(ProvisionError::LockFailed(format!(
                                "timed out waiting for {}",
                                lock_path.display()
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => return Err(ProvisionError::LockFailed(e.to_string())),
                }
            }
        }
    })
    .await
    .map_err(|e| ProvisionError::LockFailed(e.to_string()))?
}

/// Locates the payload directory inside an extracted archive (either `extract_dir` directly or a
/// single top-level wrapper folder inside it).
fn find_extracted_payload_root(extract_dir: &Path, platform: TargetPlatform) -> PathBuf {
    let driver = platform.driver_file_name();
    if is_regular_non_symlink_file(&extract_dir.join(driver)) {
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
            && is_regular_non_symlink_file(&children[0].join(driver))
        {
            return children.remove(0);
        }
    }
    extract_dir.to_path_buf()
}

static IN_PROCESS_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn remove_path_any(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let _ = if meta.file_type().is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
    }
}

/// Atomically swaps a pre-verified staged directory (`payload_root`) into `dest_dir`, keeping a
/// `.previous` rollback backup (`previous_dir`) and running a live post-swap `--version` probe on
/// the active binary. Rolls back to `previous_dir` automatically if the rename or live probe fails.
async fn swap_staged_into_cache(
    payload_root: &Path,
    dest_dir: &Path,
    previous_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let version_dir = dest_dir
        .parent()
        .ok_or_else(|| ProvisionError::Io("cache directory has no parent".into()))?;
    let nonce = uuid::Uuid::new_v4().simple();
    let old_prev = if std::fs::symlink_metadata(previous_dir).is_ok() {
        let displaced = version_dir.join(format!(
            "{}.prev-old-{}-{}",
            platform.key(),
            std::process::id(),
            nonce
        ));
        std::fs::rename(previous_dir, &displaced).map_err(|e| {
            ProvisionError::Io(format!(
                "rotate prior backup {} -> {}: {e}",
                previous_dir.display(),
                displaced.display()
            ))
        })?;
        Some(displaced)
    } else {
        None
    };

    let moved_current_to_previous = if std::fs::symlink_metadata(dest_dir).is_ok() {
        if let Err(err) = std::fs::rename(dest_dir, previous_dir) {
            if let Some(ref displaced) = old_prev {
                let _ = std::fs::rename(displaced, previous_dir);
            }
            return Err(ProvisionError::Io(format!(
                "backup active cache {} -> {}: {err}",
                dest_dir.display(),
                previous_dir.display()
            )));
        }
        true
    } else {
        false
    };

    if let Err(err) = std::fs::rename(payload_root, dest_dir) {
        if moved_current_to_previous {
            let _ = std::fs::rename(previous_dir, dest_dir);
        }
        if let Some(ref displaced) = old_prev {
            let _ = std::fs::rename(displaced, previous_dir);
        }
        return Err(ProvisionError::Io(format!(
            "atomic rename {} -> {}: {err}",
            payload_root.display(),
            dest_dir.display()
        )));
    }

    // Live post-swap `--version` and companion verification on the newly active cache directory.
    match verify_driver_directory(dest_dir, platform, ops).await {
        Ok(exe) => {
            if let Some(displaced) = old_prev {
                remove_path_any(&displaced);
            }
            Ok(exe)
        }
        Err(probe_err) => {
            let failed = version_dir.join(format!(
                "{}.failed-{}-{}",
                platform.key(),
                std::process::id(),
                nonce
            ));
            if std::fs::rename(dest_dir, &failed).is_ok() {
                remove_path_any(&failed);
            } else {
                remove_path_any(dest_dir);
            }
            if moved_current_to_previous {
                let _ = std::fs::rename(previous_dir, dest_dir);
            }
            if let Some(displaced) = old_prev {
                let _ = std::fs::rename(&displaced, previous_dir);
            }
            Err(probe_err)
        }
    }
}

/// Copies a verified bundled driver from an ephemeral Linux AppImage mount into the stable managed
/// cache directory so desktop portal and screenshot grants tied to executable path survive restarts.
async fn materialize_bundled_to_cache(
    bundled_dir: &Path,
    data_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    let bundled_owned = bundled_dir.to_path_buf();
    let bundled_hashes = tokio::task::spawn_blocking(
        move || -> Result<BTreeMap<String, String>, ProvisionError> {
            let mut files = BTreeMap::new();
            for rel in platform.required_entries() {
                let full = bundled_owned.join(rel);
                if !is_regular_non_symlink_file(&full) {
                    return Err(ProvisionError::MissingCompanion {
                        rel_path: (*rel).to_owned(),
                    });
                }
                files.insert((*rel).to_owned(), sha256_file_sync(&full)?);
            }
            Ok(files)
        },
    )
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    let dest_dir = cache_dir_for(data_dir, platform);
    if cached_matches_file_hashes(&dest_dir, &bundled_hashes).await
        && let Ok(exe) = verify_driver_directory(&dest_dir, platform, ops).await
    {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::BundledMaterialized,
            platform,
        });
    }

    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;
    let base_dir = data_dir.join("cua-driver");
    let version_dir = base_dir.join(pin::DRIVER_VERSION);
    ensure_private_dir(&base_dir)?;
    ensure_private_dir(&version_dir)?;

    let lock_path = base_dir.join(format!(
        ".install-{}-{}.lock",
        pin::DRIVER_VERSION,
        platform.key()
    ));
    let _file_lock = acquire_install_lock(&lock_path).await?;

    // Double-check under the exclusive lock in case another process already materialized it.
    if cached_matches_file_hashes(&dest_dir, &bundled_hashes).await
        && let Ok(exe) = verify_driver_directory(&dest_dir, platform, ops).await
    {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::BundledMaterialized,
            platform,
        });
    }

    let nonce = uuid::Uuid::new_v4().simple();
    let part_root = version_dir.join(format!(
        "{}.part-{}-{}",
        platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_root)?;
    let _part_guard = PartDirGuard(part_root.clone());

    let src_root = bundled_dir.to_path_buf();
    let stage_root = part_root.join("payload");
    let hashes_for_manifest = bundled_hashes.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        ensure_private_dir(&stage_root)?;
        for rel in platform.required_entries() {
            let src = src_root.join(rel);
            let dst = stage_root.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| ProvisionError::Io(format!("mkdir {}: {e}", parent.display())))?;
            }
            std::fs::copy(&src, &dst).map_err(|e| {
                ProvisionError::Io(format!("copy {} -> {}: {e}", src.display(), dst.display()))
            })?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for rel in platform.executable_entries() {
                let p = stage_root.join(rel);
                if is_regular_non_symlink_file(&p) {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                        .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", p.display())))?;
                }
            }
        }
        let mut bundle_digest = Sha256::new();
        for (rel, digest) in &hashes_for_manifest {
            bundle_digest.update(rel.as_bytes());
            bundle_digest.update(b"=");
            bundle_digest.update(digest.as_bytes());
            bundle_digest.update(b"\n");
        }
        let manifest = VerifiedCacheManifest {
            driver_version: pin::DRIVER_VERSION.to_owned(),
            platform: platform.key().to_owned(),
            archive_name: "bundled-appimage".to_owned(),
            archive_sha256: hex_lower(&bundle_digest.finalize()),
            files: hashes_for_manifest,
        };
        let mut f = create_private_file(&stage_root.join(VERIFIED_MANIFEST_FILE))?;
        use std::io::Write;
        let json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    let stage_payload = part_root.join("payload");
    verify_driver_directory(&stage_payload, platform, ops).await?;

    let previous_dir = previous_cache_dir_for(data_dir, platform);
    let exe =
        swap_staged_into_cache(&stage_payload, &dest_dir, &previous_dir, platform, ops).await?;
    Ok(ProvisionedDriver {
        executable: exe,
        root_dir: dest_dir,
        source: ProvisionSource::BundledMaterialized,
        platform,
    })
}

async fn cached_matches_file_hashes(
    cache_dir: &Path,
    expected_hashes: &BTreeMap<String, String>,
) -> bool {
    if !is_real_directory(cache_dir) {
        return false;
    }
    let dir = cache_dir.to_path_buf();
    let expected = expected_hashes.clone();
    tokio::task::spawn_blocking(move || {
        for (rel, want_hash) in &expected {
            let full = dir.join(rel);
            if !is_regular_non_symlink_file(&full) {
                return false;
            }
            let Ok(got_hash) = sha256_file_sync(&full) else {
                return false;
            };
            if got_hash != *want_hash {
                return false;
            }
        }
        true
    })
    .await
    .unwrap_or(false)
}

/// Atomically downloads, verifies, extracts, and installs the pinned `cua-driver` archive into
/// `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`.
async fn atomic_install_to_cache(
    data_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    atomic_install_with_archive(data_dir, platform, platform.archive(), ops).await
}

async fn atomic_install_with_archive(
    data_dir: &Path,
    platform: TargetPlatform,
    archive: pin::Archive,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;

    let base_dir = data_dir.join("cua-driver");
    let version_dir = base_dir.join(pin::DRIVER_VERSION);
    ensure_private_dir(&base_dir)?;
    ensure_private_dir(&version_dir)?;

    let lock_path = base_dir.join(format!(
        ".install-{}-{}.lock",
        pin::DRIVER_VERSION,
        platform.key()
    ));
    let _file_lock = acquire_install_lock(&lock_path).await?;

    let dest_dir = cache_dir_for(data_dir, platform);
    // Double-check after acquiring the exclusive lock in case another installer just completed.
    if let Ok(exe) = verify_cached_driver_with_archive(&dest_dir, platform, archive, ops).await {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::VerifiedCache,
            platform,
        });
    }

    let url = archive_download_url(archive);
    validate_https_url(&url)?;

    let nonce = uuid::Uuid::new_v4().simple();
    let part_root = version_dir.join(format!(
        "{}.part-{}-{}",
        platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_root)?;
    let _part_guard = PartDirGuard(part_root.clone());

    let downloaded_archive = part_root.join(archive.name);
    let actual_sha = ops
        .download_to_file(
            &url,
            &downloaded_archive,
            MAX_ARCHIVE_BYTES,
            DOWNLOAD_TIMEOUT,
        )
        .await?;
    // Re-hash on disk independently of the transport return value BEFORE any extraction!
    let archive_path_for_hash = downloaded_archive.clone();
    let disk_sha = tokio::task::spawn_blocking(move || sha256_file_sync(&archive_path_for_hash))
        .await
        .map_err(|e| ProvisionError::Io(e.to_string()))??;
    if actual_sha != archive.sha256 || disk_sha != archive.sha256 {
        return Err(ProvisionError::Sha256Mismatch {
            expected: archive.sha256.to_owned(),
            actual: disk_sha,
        });
    }

    let extract_dir = part_root.join("extracted");
    ensure_private_dir(&extract_dir)?;
    safe_extract_archive(&downloaded_archive, platform.is_zip(), &extract_dir).await?;
    let _ = std::fs::remove_file(&downloaded_archive);

    let payload_root = find_extracted_payload_root(&extract_dir, platform);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for rel in platform.executable_entries() {
            let p = payload_root.join(rel);
            if is_regular_non_symlink_file(&p) {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", p.display())))?;
            }
        }
    }

    verify_driver_directory(&payload_root, platform, ops).await?;

    // Compute per-file SHA-256 digests and write `.verified-manifest.json` before atomic swap.
    let payload_for_manifest = payload_root.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        let mut files = BTreeMap::new();
        for rel in platform.required_entries() {
            let digest = sha256_file_sync(&payload_for_manifest.join(rel))?;
            files.insert((*rel).to_owned(), digest);
        }
        let manifest = VerifiedCacheManifest {
            driver_version: pin::DRIVER_VERSION.to_owned(),
            platform: platform.key().to_owned(),
            archive_name: archive.name.to_owned(),
            archive_sha256: archive.sha256.to_owned(),
            files,
        };
        let mut f = create_private_file(&payload_for_manifest.join(VERIFIED_MANIFEST_FILE))?;
        use std::io::Write;
        let json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    // Atomic swap keeping `.previous` rollback backup + live post-swap `--version` probe.
    let previous_dir = previous_cache_dir_for(data_dir, platform);
    let exe =
        swap_staged_into_cache(&payload_root, &dest_dir, &previous_dir, platform, ops).await?;

    Ok(ProvisionedDriver {
        executable: exe,
        root_dir: dest_dir,
        source: ProvisionSource::AutoInstalled,
        platform,
    })
}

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
mod tests {
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct MockProvisionOps {
        archive_bytes: Vec<u8>,
        reported_sha_override: Option<String>,
        version_reply: String,
        download_calls: AtomicUsize,
        version_calls: AtomicUsize,
        download_delay: Duration,
    }

    impl MockProvisionOps {
        fn new(archive_bytes: Vec<u8>) -> Self {
            Self {
                archive_bytes,
                reported_sha_override: None,
                version_reply: expected_version_line(),
                download_calls: AtomicUsize::new(0),
                version_calls: AtomicUsize::new(0),
                download_delay: Duration::ZERO,
            }
        }
    }

    #[async_trait]
    impl ProvisionOps for MockProvisionOps {
        async fn download_to_file(
            &self,
            url: &str,
            dest_file: &Path,
            max_bytes: u64,
            _timeout: Duration,
        ) -> Result<String, ProvisionError> {
            validate_https_url(url)?;
            self.download_calls.fetch_add(1, Ordering::SeqCst);
            if !self.download_delay.is_zero() {
                tokio::time::sleep(self.download_delay).await;
            }
            if self.archive_bytes.len() as u64 > max_bytes {
                return Err(ProvisionError::DownloadTooLarge { max_bytes });
            }
            let mut file = create_private_file(dest_file)?;
            file.write_all(&self.archive_bytes)
                .map_err(|e| ProvisionError::Io(e.to_string()))?;
            let actual = hex_lower(&Sha256::digest(&self.archive_bytes));
            Ok(self.reported_sha_override.clone().unwrap_or(actual))
        }

        async fn read_driver_version(&self, _driver_exe: &Path) -> Result<String, ProvisionError> {
            self.version_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.version_reply.clone())
        }
    }

    /// Builds a minimal uncompressed (STORE) ZIP archive in pure Rust for cross-OS unit tests.
    fn build_store_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, content, unix_mode) in entries {
            let local_offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            let size = content.len() as u32;
            let crc = crc32_ieee(content);

            // Local file header
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = STORE
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(content);

            // Central directory header
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by Unix
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&(unix_mode << 16).to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        // EOCD
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn seed_required_files(root: &Path, platform: TargetPlatform) {
        for rel in platform.required_entries() {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("payload-{rel}")).unwrap();
        }
    }

    fn write_valid_manifest(root: &Path, platform: TargetPlatform) {
        let mut files = BTreeMap::new();
        for rel in platform.required_entries() {
            files.insert(
                (*rel).to_owned(),
                sha256_file_sync(&root.join(rel)).unwrap(),
            );
        }
        let archive = platform.archive();
        let manifest = VerifiedCacheManifest {
            driver_version: pin::DRIVER_VERSION.to_owned(),
            platform: platform.key().to_owned(),
            archive_name: archive.name.to_owned(),
            archive_sha256: archive.sha256.to_owned(),
            files,
        };
        std::fs::write(
            root.join(VERIFIED_MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn url_and_archive_path_validators_reject_traversal_and_non_https() {
        assert_eq!(
            archive_download_url(pin::LINUX_X86_64),
            "https://github.com/goat-si/goat-cu-releases/releases/download/\
             cua-driver-rs-v0.73.1-goat.12/cua-driver-rs-0.73.1-goat.12-linux-x86_64-binary.tar.gz"
        );
        assert_eq!(
            RELEASE_DOWNLOAD_BASE_URL,
            format!(
                "https://github.com/{}/releases/download",
                pin::RELEASES_REPO
            )
        );
        assert!(
            validate_https_url("https://github.com/goat-si/goat-cu/releases/download/tag/a.tar.gz")
                .is_ok()
        );
        for bad_url in [
            "http://github.com/a.tar.gz",
            "file:///etc/passwd",
            "https://",
            "https://example.com/a b",
            "https://example.com/a\nb",
        ] {
            assert!(
                matches!(
                    validate_https_url(bad_url),
                    Err(ProvisionError::InvalidUrl(_))
                ),
                "{bad_url}"
            );
        }

        assert!(validate_archive_entry_path("cua-driver").is_ok());
        assert!(validate_archive_entry_path("wayland-helper/winrects@cua/metadata.json").is_ok());
        for bad_path in [
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "C:\\Windows\\system32\\cmd.exe",
            "a\\b",
            "good\0bad",
        ] {
            assert!(
                matches!(
                    validate_archive_entry_path(bad_path),
                    Err(ProvisionError::UnsafeArchiveEntry(_))
                ),
                "{bad_path}"
            );
        }
    }

    #[test]
    fn zip_validator_rejects_zip_slip_and_symlinks_before_extraction() {
        let dir = tempfile::tempdir().unwrap();

        let slip = dir.path().join("slip.zip");
        std::fs::write(
            &slip,
            build_store_zip(&[("../escape.txt", b"boom", 0o100644)]),
        )
        .unwrap();
        assert!(matches!(
            validate_zip_archive(&slip),
            Err(ProvisionError::UnsafeArchiveEntry(_))
        ));

        let sym = dir.path().join("symlink.zip");
        std::fs::write(
            &sym,
            build_store_zip(&[("cua-driver.exe", b"/etc/passwd", 0o120777)]),
        )
        .unwrap();
        assert!(matches!(
            validate_zip_archive(&sym),
            Err(ProvisionError::UnsafeArchiveEntry(_))
        ));

        let ok = dir.path().join("ok.zip");
        std::fs::write(
            &ok,
            build_store_zip(&[
                ("cua-driver.exe", b"mz-driver", 0o100755),
                ("cua-cursor-theme.exe", b"mz-theme", 0o100755),
                ("cua-driver-uia.exe", b"mz-uia", 0o100755),
            ]),
        )
        .unwrap();
        assert!(validate_zip_archive(&ok).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tar_gz_validator_rejects_symlinks_and_hardlinks_before_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("real"), b"hello").unwrap();

        // Symlink inside tar.gz
        std::os::unix::fs::symlink("real", src.join("link")).unwrap();
        let sym_tar = dir.path().join("sym.tar.gz");
        let status = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&sym_tar)
            .args(["-C"])
            .arg(&src)
            .args(["real", "link"])
            .status()
            .unwrap();
        assert!(status.success());
        assert!(matches!(
            validate_tar_gz_archive(&sym_tar).await,
            Err(ProvisionError::UnsafeArchiveEntry(_))
        ));

        // Hardlink inside tar.gz
        std::fs::remove_file(src.join("link")).unwrap();
        std::fs::hard_link(src.join("real"), src.join("hard")).unwrap();
        let hard_tar = dir.path().join("hard.tar.gz");
        let status = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&hard_tar)
            .args(["-C"])
            .arg(&src)
            .args(["real", "hard"])
            .status()
            .unwrap();
        assert!(status.success());
        assert!(matches!(
            validate_tar_gz_archive(&hard_tar).await,
            Err(ProvisionError::UnsafeArchiveEntry(_))
        ));
    }

    #[tokio::test]
    async fn packaged_windows_build_fails_closed_when_cua_driver_uia_companion_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("app/resources/bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let host_exe = bin_dir.join("goat2-host.exe");
        std::fs::write(&host_exe, b"host").unwrap();
        assert!(is_packaged_host(&host_exe));

        // Present driver + cursor theme, but missing required cua-driver-uia.exe.
        std::fs::write(bin_dir.join("cua-driver.exe"), b"driver").unwrap();
        std::fs::write(bin_dir.join("cua-cursor-theme.exe"), b"theme").unwrap();

        let ops = MockProvisionOps::new(Vec::new());
        let req = ProvisionRequest {
            data_dir: &dir.path().join("data"),
            host_exe: Some(&host_exe),
            platform: TargetPlatform::WindowsX86_64,
            packaged: true,
            auto_install: true,
        };
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(
            matches!(&err, ProvisionError::PackagedDriverUnavailable(msg) if msg.contains("cua-driver-uia.exe")),
            "{err:?}"
        );
        // Packaged failure must never trigger network download.
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

        // Once cua-driver-uia.exe is present, bundled resolution succeeds immediately.
        std::fs::write(bin_dir.join("cua-driver-uia.exe"), b"uia").unwrap();
        let ok = provision_driver(&req, &ops).await.unwrap();
        assert_eq!(ok.source, ProvisionSource::Bundled);
        assert_eq!(ok.executable, bin_dir.join("cua-driver.exe"));
    }

    #[tokio::test]
    async fn verified_cache_detects_tampering_and_sha256_mismatch_aborts_before_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        std::fs::create_dir_all(&cache).unwrap();
        seed_required_files(&cache, TargetPlatform::LinuxX86_64);
        write_valid_manifest(&cache, TargetPlatform::LinuxX86_64);

        let ops = MockProvisionOps::new(b"tampered-archive-bytes".to_vec());
        let req = ProvisionRequest {
            data_dir: &data_dir,
            host_exe: None,
            platform: TargetPlatform::LinuxX86_64,
            packaged: false,
            auto_install: false,
        };
        // Clean verified cache resolves without downloading.
        let resolved = provision_driver(&req, &ops).await.unwrap();
        assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

        // Tamper with cached cua-driver -> rejected when auto_install is false.
        std::fs::write(cache.join("cua-driver"), b"tampered-binary").unwrap();
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(matches!(err, ProvisionError::NotProvisioned(_)), "{err:?}");

        // With auto_install=true, SHA-256 mismatch on downloaded archive aborts BEFORE extraction
        // and leaves zero leftover `.part-*` directories.
        let auto_req = ProvisionRequest {
            auto_install: true,
            ..req
        };
        let err = provision_driver(&auto_req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::Sha256Mismatch { .. }),
            "{err:?}"
        );
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

        let version_dir = data_dir.join("cua-driver").join(pin::DRIVER_VERSION);
        let leftovers: Vec<_> = std::fs::read_dir(&version_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".part-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover part dirs: {leftovers:?}");
    }

    #[tokio::test]
    async fn corrupt_cache_self_heals_and_concurrent_installers_serialize_on_lock() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        std::fs::create_dir_all(&cache).unwrap();
        // Plant corrupt cache missing companions and manifest.
        std::fs::write(cache.join("cua-driver"), b"corrupt").unwrap();

        // Build a valid verified cache manually inside lock test to verify lock serialization +
        // double-check fast path when two callers race on the same target.
        let lock_path = data_dir.join("cua-driver").join(format!(
            ".install-{}-linux-x86_64.lock",
            pin::DRIVER_VERSION
        ));
        ensure_private_dir(lock_path.parent().unwrap()).unwrap();
        let guard = acquire_install_lock(&lock_path).await.unwrap();

        let data_clone = data_dir.clone();
        let cache_clone = cache.clone();
        let waiter = tokio::spawn(async move {
            let ops = MockProvisionOps::new(Vec::new());
            let req = ProvisionRequest {
                data_dir: &data_clone,
                host_exe: None,
                platform: TargetPlatform::LinuxX86_64,
                packaged: false,
                auto_install: true,
            };
            provision_driver(&req, &ops).await
        });

        // While lock is held, populate the valid cache as if installer #1 finished, then release.
        tokio::time::sleep(Duration::from_millis(50)).await;
        std::fs::remove_dir_all(&cache_clone).unwrap();
        std::fs::create_dir_all(&cache_clone).unwrap();
        seed_required_files(&cache_clone, TargetPlatform::LinuxX86_64);
        write_valid_manifest(&cache_clone, TargetPlatform::LinuxX86_64);
        drop(guard);

        let res = waiter.await.unwrap().unwrap();
        assert_eq!(res.source, ProvisionSource::VerifiedCache);
        assert_eq!(res.executable, cache.join("cua-driver"));
    }

    #[tokio::test]
    async fn safe_extract_zip_and_corrupt_cache_atomic_swap_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("driver.zip");
        let zip_bytes = build_store_zip(&[
            ("cua-driver.exe", b"driver-pe", 0o100755),
            ("cua-cursor-theme.exe", b"theme-pe", 0o100755),
            ("cua-driver-uia.exe", b"uia-pe", 0o100755),
        ]);
        std::fs::write(&zip_path, &zip_bytes).unwrap();

        let dest = dir.path().join("out");
        std::fs::create_dir_all(&dest).unwrap();
        safe_extract_archive(&zip_path, true, &dest).await.unwrap();

        let ops = Arc::new(MockProvisionOps::new(zip_bytes));
        let verified = verify_driver_directory(&dest, TargetPlatform::WindowsX86_64, ops.as_ref())
            .await
            .unwrap();
        assert_eq!(verified, dest.join("cua-driver.exe"));
        assert_eq!(ops.version_calls.load(Ordering::SeqCst), 1);

        // Full atomic install + corrupt-cache self-heal end-to-end with matching pinned SHA-256.
        let data_dir = dir.path().join("self-heal-data");
        let cache = cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("cua-driver.exe"), b"corrupted-prior").unwrap();

        let expected_sha: &'static str =
            Box::leak(hex_lower(&Sha256::digest(&ops.archive_bytes)).into_boxed_str());
        let test_archive = pin::Archive {
            name: pin::WINDOWS_X86_64.name,
            sha256: expected_sha,
        };
        let installed = atomic_install_with_archive(
            &data_dir,
            TargetPlatform::WindowsX86_64,
            test_archive,
            ops.as_ref(),
        )
        .await
        .unwrap();
        assert_eq!(installed.source, ProvisionSource::AutoInstalled);
        assert_eq!(installed.executable, cache.join("cua-driver.exe"));
        assert_eq!(std::fs::read(&installed.executable).unwrap(), b"driver-pe");
        assert!(cache.join(VERIFIED_MANIFEST_FILE).is_file());
        // Verify `.previous` rollback backup is retained and zero `.part-*` temp dirs remain.
        let version_dir = data_dir.join("cua-driver").join(pin::DRIVER_VERSION);
        let mut entries: Vec<String> = std::fs::read_dir(&version_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            vec![
                "windows-x86_64".to_owned(),
                "windows-x86_64.previous".to_owned(),
            ]
        );
        let previous = previous_cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
        assert_eq!(
            std::fs::read(previous.join("cua-driver.exe")).unwrap(),
            b"corrupted-prior"
        );
        // Subsequent verify succeeds from cache without another download.
        let cached = verify_cached_driver_with_archive(
            &cache,
            TargetPlatform::WindowsX86_64,
            test_archive,
            ops.as_ref(),
        )
        .await
        .unwrap();
        assert_eq!(cached, cache.join("cua-driver.exe"));
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);
    }

    struct FailOnActivePathOps {
        fail_prefix: PathBuf,
    }

    #[async_trait]
    impl ProvisionOps for FailOnActivePathOps {
        async fn download_to_file(
            &self,
            _url: &str,
            _dest_file: &Path,
            _max_bytes: u64,
            _timeout: Duration,
        ) -> Result<String, ProvisionError> {
            unreachable!()
        }

        async fn read_driver_version(&self, driver_exe: &Path) -> Result<String, ProvisionError> {
            if driver_exe.starts_with(&self.fail_prefix) {
                return Err(ProvisionError::VersionMismatch {
                    expected: expected_version_line(),
                    actual: "post-swap probe failed".into(),
                });
            }
            Ok(expected_version_line())
        }
    }

    #[tokio::test]
    async fn managed_swap_rolls_back_to_previous_when_post_swap_live_probe_fails() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let dest = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        let prev = previous_cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        std::fs::create_dir_all(&dest).unwrap();
        seed_required_files(&dest, TargetPlatform::LinuxX86_64);
        std::fs::write(dest.join("cua-driver"), b"good-previous-binary").unwrap();

        let staged = dir.path().join("staged");
        std::fs::create_dir_all(&staged).unwrap();
        seed_required_files(&staged, TargetPlatform::LinuxX86_64);
        std::fs::write(staged.join("cua-driver"), b"broken-new-binary").unwrap();

        let ops = FailOnActivePathOps {
            fail_prefix: dest.clone(),
        };
        let err = swap_staged_into_cache(&staged, &dest, &prev, TargetPlatform::LinuxX86_64, &ops)
            .await
            .unwrap_err();
        assert!(matches!(err, ProvisionError::VersionMismatch { .. }));
        // Active cache must be rolled back to the prior good binary.
        assert_eq!(
            std::fs::read(dest.join("cua-driver")).unwrap(),
            b"good-previous-binary"
        );
        assert!(!prev.exists());
    }

    #[tokio::test]
    async fn linux_appimage_ephemeral_mount_materializes_into_stable_cache() {
        assert!(is_ephemeral_appimage_mount(Path::new(
            "/tmp/.mount_GOAT2AbCdEf/resources/bin"
        )));
        assert!(is_ephemeral_appimage_mount(Path::new(
            "/var/tmp/.mount_GOAT2XyZ/bin"
        )));
        assert!(!is_ephemeral_appimage_mount(Path::new(
            "/opt/goat2/resources/bin"
        )));
        assert!(!is_ephemeral_appimage_mount(Path::new(
            "/tmp/regular-dir/bin"
        )));

        let dir = tempfile::tempdir().unwrap();
        let bundled = dir.path().join("ephemeral-mount/resources/bin");
        let data_dir = dir.path().join("stable-data");
        std::fs::create_dir_all(&bundled).unwrap();
        seed_required_files(&bundled, TargetPlatform::LinuxX86_64);
        std::fs::write(bundled.join("cua-driver"), b"appimage-driver-v1").unwrap();

        let ops = MockProvisionOps::new(Vec::new());
        let first =
            materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
                .await
                .unwrap();
        let expected_cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        assert_eq!(first.source, ProvisionSource::BundledMaterialized);
        assert_eq!(first.root_dir, expected_cache);
        assert_eq!(first.executable, expected_cache.join("cua-driver"));
        assert_eq!(
            std::fs::read(&first.executable).unwrap(),
            b"appimage-driver-v1"
        );
        assert!(expected_cache.join(VERIFIED_MANIFEST_FILE).is_file());
        assert!(
            expected_cache
                .join("wayland-helper/winrects@cua/metadata.json")
                .is_file()
        );

        // Second call with unchanged bundle reuses the materialized cache cleanly.
        let second =
            materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
                .await
                .unwrap();
        assert_eq!(second.source, ProvisionSource::BundledMaterialized);
        assert_eq!(second.executable, expected_cache.join("cua-driver"));

        // Updating the bundled binary swaps atomically and retains `.previous` backup.
        std::fs::write(bundled.join("cua-driver"), b"appimage-driver-v2").unwrap();
        let updated =
            materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
                .await
                .unwrap();
        assert_eq!(
            std::fs::read(&updated.executable).unwrap(),
            b"appimage-driver-v2"
        );
        let prev = previous_cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        assert_eq!(
            std::fs::read(prev.join("cua-driver")).unwrap(),
            b"appimage-driver-v1"
        );
    }

    #[test]
    fn home_dir_falls_back_to_userprofile_and_homedrive_homepath() {
        use std::ffi::OsStr;
        assert_eq!(
            resolve_home_dir_from(
                Some(OsStr::new("/home/alice")),
                Some(OsStr::new(r"C:\Users\alice")),
                None,
                None,
            ),
            Some(PathBuf::from("/home/alice"))
        );
        assert_eq!(
            resolve_home_dir_from(None, Some(OsStr::new(r"C:\Users\alice")), None, None),
            Some(PathBuf::from(r"C:\Users\alice"))
        );
        assert_eq!(
            resolve_home_dir_from(
                Some(OsStr::new("")),
                None,
                Some(OsStr::new("C:")),
                Some(OsStr::new(r"\Users\bob")),
            ),
            Some(PathBuf::from(r"C:\Users\bob"))
        );
        assert_eq!(resolve_home_dir_from(None, None, None, None), None);
    }

    #[test]
    fn driver_version_env_preserves_systemroot_and_windir_only() {
        let filtered = driver_version_env([
            ("SystemRoot".to_owned(), r"C:\Windows".to_owned()),
            ("WINDIR".to_owned(), r"C:\Windows".to_owned()),
            ("AWS_SECRET_ACCESS_KEY".to_owned(), "secret".to_owned()),
            ("PATH".to_owned(), "/usr/bin".to_owned()),
        ]);
        assert_eq!(filtered.len(), 2);
        assert!(
            filtered
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("SYSTEMROOT") && v == r"C:\Windows")
        );
        assert!(
            filtered
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("WINDIR") && v == r"C:\Windows")
        );
    }

    #[test]
    fn install_lock_recovers_stale_dead_pid_and_pre_boot_locks_while_keeping_live_locks() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join(".install-live.lock");
        std::fs::write(&live, "1234\n").unwrap();
        assert!(!recover_stale_install_lock_with(&live, |p| p == 1234, || 0));
        assert!(live.is_file());

        let dead = dir.path().join(".install-dead.lock");
        std::fs::write(&dead, "999999\n").unwrap();
        assert!(recover_stale_install_lock_with(&dead, |_| false, || 0));
        assert!(!dead.exists());

        let preboot = dir.path().join(".install-preboot.lock");
        std::fs::write(&preboot, "1234\n").unwrap();
        assert!(recover_stale_install_lock_with(
            &preboot,
            |_| true,
            || u64::MAX - 10_000,
        ));
        assert!(!preboot.exists());
    }

    #[tokio::test]
    async fn packaged_linux_without_bundled_driver_uses_verified_cache_and_opt_in_auto_install() {
        assert!(!platform_bundles_driver_in_package(
            TargetPlatform::LinuxX86_64
        ));
        assert!(!platform_bundles_driver_in_package(
            TargetPlatform::LinuxArm64
        ));
        assert!(platform_bundles_driver_in_package(
            TargetPlatform::WindowsX86_64
        ));
        assert!(platform_bundles_driver_in_package(
            TargetPlatform::WindowsArm64
        ));
        assert!(!platform_bundles_driver_in_package(
            TargetPlatform::DarwinUniversal
        ));

        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("app/resources/bin");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let host_exe = bin_dir.join("goat2-host");
        std::fs::write(&host_exe, b"host").unwrap();
        assert!(is_packaged_host(&host_exe));

        // 1. Packaged Linux without bundled driver and without cache returns actionable
        //    NotProvisioned (instead of dead-end PackagedDriverUnavailable) when auto_install=false.
        let ops = MockProvisionOps::new(b"not-valid-archive".to_vec());
        let req = ProvisionRequest {
            data_dir: &data_dir,
            host_exe: Some(&host_exe),
            platform: TargetPlatform::LinuxX86_64,
            packaged: true,
            auto_install: false,
        };
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(
            matches!(&err, ProvisionError::NotProvisioned(msg) if msg.contains(AUTO_INSTALL_ENV)),
            "expected actionable NotProvisioned for packaged Linux without cache, got {err:?}"
        );
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

        // 2. With auto_install=true, packaged Linux reaches the pinned SHA-256 HTTPS installer
        //    (and rejects mismatched digests before extraction).
        let auto_req = ProvisionRequest {
            auto_install: true,
            ..req
        };
        let err = provision_driver(&auto_req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::Sha256Mismatch { .. }),
            "expected SHA-256 verification on packaged Linux auto-install, got {err:?}"
        );
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

        // 3. Once the pinned SHA-256 verified cache is populated, packaged Linux resolves it
        //    cleanly without network activity.
        let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
        std::fs::create_dir_all(&cache).unwrap();
        seed_required_files(&cache, TargetPlatform::LinuxX86_64);
        write_valid_manifest(&cache, TargetPlatform::LinuxX86_64);

        let resolved = provision_driver(&req, &ops).await.unwrap();
        assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
        assert_eq!(resolved.executable, cache.join("cua-driver"));
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

        // 4. If a corrupt bundled Linux driver IS present beside host_exe (missing companions),
        //    packaged Linux still fails closed with PackagedDriverUnavailable.
        std::fs::write(bin_dir.join("cua-driver"), b"incomplete-bundle").unwrap();
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
            "corrupt bundled Linux driver must still fail closed: {err:?}"
        );

        // 5. Packaged Windows without bundled driver STILL fails closed even if a verified cache
        //    exists and auto_install=true.
        let win_bin = dir.path().join("win/resources/bin");
        std::fs::create_dir_all(&win_bin).unwrap();
        let win_host = win_bin.join("goat2-host.exe");
        std::fs::write(&win_host, b"win-host").unwrap();
        let win_cache = cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
        std::fs::create_dir_all(&win_cache).unwrap();
        seed_required_files(&win_cache, TargetPlatform::WindowsX86_64);
        write_valid_manifest(&win_cache, TargetPlatform::WindowsX86_64);

        let win_req = ProvisionRequest {
            data_dir: &data_dir,
            host_exe: Some(&win_host),
            platform: TargetPlatform::WindowsX86_64,
            packaged: true,
            auto_install: true,
        };
        let err = provision_driver(&win_req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
            "packaged Windows must fail closed when bundled driver is missing: {err:?}"
        );
    }

    #[tokio::test]
    async fn packaged_macos_server_archive_without_bundled_driver_uses_verified_cache_and_opt_in_auto_install()
     {
        let dir = tempfile::tempdir().unwrap();
        let server_dir = dir.path().join("goat2-host-darwin-arm64");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&server_dir).unwrap();
        let host_exe = server_dir.join("goat2-host");
        std::fs::write(&host_exe, b"host").unwrap();
        // Server archive layout ships runtime-manifest.json beside goat2-host without cua-driver.
        std::fs::write(server_dir.join("runtime-manifest.json"), b"{}").unwrap();
        assert!(is_packaged_host(&host_exe));

        let ops = MockProvisionOps::new(b"not-valid-archive".to_vec());
        let req = ProvisionRequest {
            data_dir: &data_dir,
            host_exe: Some(&host_exe),
            platform: TargetPlatform::DarwinUniversal,
            packaged: true,
            auto_install: false,
        };

        // 1. Without bundled driver or cache and auto_install=false, returns actionable
        //    NotProvisioned (not dead-end PackagedDriverUnavailable).
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(
            matches!(&err, ProvisionError::NotProvisioned(msg) if msg.contains(AUTO_INSTALL_ENV)),
            "expected actionable NotProvisioned for packaged macOS server archive, got {err:?}"
        );
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

        // 2. With auto_install=true, reaches the pinned SHA-256 HTTPS installer.
        let auto_req = ProvisionRequest {
            auto_install: true,
            ..req
        };
        let err = provision_driver(&auto_req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::Sha256Mismatch { .. }),
            "expected SHA-256 verification on packaged macOS auto-install, got {err:?}"
        );
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

        // 3. Once the pinned SHA-256 verified cache is populated, resolves cleanly without network.
        let cache = cache_dir_for(&data_dir, TargetPlatform::DarwinUniversal);
        std::fs::create_dir_all(&cache).unwrap();
        seed_required_files(&cache, TargetPlatform::DarwinUniversal);
        write_valid_manifest(&cache, TargetPlatform::DarwinUniversal);

        let resolved = provision_driver(&req, &ops).await.unwrap();
        assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
        assert_eq!(resolved.executable, cache.join("cua-driver"));
        assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

        // 4. If a bundled macOS driver IS present beside host_exe, still verify it fail-closed
        //    (e.g. a symlink or failing version probe must return PackagedDriverUnavailable).
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(cache.join("cua-driver"), server_dir.join("cua-driver"))
                .unwrap();
            let err = provision_driver(&req, &ops).await.unwrap_err();
            assert!(
                matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
                "symlinked bundled macOS driver must fail closed: {err:?}"
            );
            std::fs::remove_file(server_dir.join("cua-driver")).unwrap();
        }
        seed_required_files(&server_dir, TargetPlatform::DarwinUniversal);
        let bundled = provision_driver(&req, &ops).await.unwrap();
        assert_eq!(bundled.source, ProvisionSource::Bundled);
        assert_eq!(bundled.executable, server_dir.join("cua-driver"));
    }
}
