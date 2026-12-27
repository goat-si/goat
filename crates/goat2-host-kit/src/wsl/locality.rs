//! Which side of the Windows and WSL file bridge a workspace path is on.
//!
//! Git reading files across the bridge (Git for Windows on `\\wsl.localhost\...`, or Linux git on
//! `/mnt/c/...`) pays a round trip per file, so callers give it longer limits.

use std::path::Path;
use std::time::Duration;

use super::{
    DEFAULT_WSL_MOUNT_ROOT, WindowsToWslResult, WslError, WslUncPath, normalize_windows_to_wsl,
    wsl_mount_to_windows_path,
};

/// Turns the longer limits off when set to `0` (every path is then treated as native).
pub const ADAPTIVE_GIT_TIMEOUT_ENV: &str = "GOAT2_WSL_ADAPTIVE_GIT_TIMEOUT";

/// How long one git read may take across the bridge.
pub const CROSS_MOUNT_GIT_TIMEOUT: Duration = Duration::from_secs(25);

/// The kind of machine a path is read on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathHost {
    Windows,
    /// Linux inside a WSL distribution.
    Wsl,
    Other,
}

impl PathHost {
    /// This process's machine, read once.
    #[must_use]
    pub fn current() -> Self {
        static HOST: std::sync::OnceLock<PathHost> = std::sync::OnceLock::new();
        *HOST.get_or_init(|| {
            if cfg!(windows) {
                return Self::Windows;
            }
            let wsl = cfg!(target_os = "linux")
                && std::fs::read_to_string("/proc/sys/kernel/osrelease")
                    .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
            if wsl { Self::Wsl } else { Self::Other }
        })
    }
}

/// Where a workspace path lives, seen from the machine that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WslPathLocality {
    /// On this machine's own filesystem (or a share that is not WSL's).
    Native,
    /// Windows reading a distribution's files through its UNC share.
    WindowsWslUnc { distro: String, linux_path: String },
    /// WSL reading a Windows drive through its mount.
    WslWindowsDriveMount { drive: char, windows_path: String },
}

impl WslPathLocality {
    /// True when every file read crosses the bridge.
    #[must_use]
    pub fn crosses_bridge(&self) -> bool {
        !matches!(self, Self::Native)
    }
}

/// `\\?\UNC\host\share` written as `\\host\share` (canonical paths on Windows are verbatim), with
/// forward slashes as backslashes.
pub(super) fn plain_unc(path: &str) -> String {
    let path = path.replace('/', r"\");
    match path.get(..8) {
        Some(prefix) if prefix.eq_ignore_ascii_case(r"\\?\UNC\") => format!(r"\\{}", &path[8..]),
        _ => path,
    }
}

fn names_wsl_share(unc: &str) -> bool {
    unc.strip_prefix(r"\\")
        .and_then(|rest| rest.split('\\').next())
        .is_some_and(|host| {
            host.eq_ignore_ascii_case("wsl$") || host.eq_ignore_ascii_case("wsl.localhost")
        })
}

/// Classifies `path` as `host` reads it. A path that names the WSL share or a drive mount but is
/// malformed (`..`, NUL, a colon in a segment, a bad distribution name) is an error, never `Native`.
pub fn classify_path_locality_on(
    host: PathHost,
    path: &str,
    mount_root: &str,
) -> Result<WslPathLocality, WslError> {
    if path.contains('\0') {
        return Err(WslError::ContainsNulByte);
    }
    match host {
        PathHost::Windows => {
            let unc = plain_unc(path);
            if !names_wsl_share(&unc) {
                return Ok(WslPathLocality::Native);
            }
            match normalize_windows_to_wsl(&unc, mount_root)? {
                WindowsToWslResult::DistroPath(WslUncPath { distro, linux_path }) => {
                    Ok(WslPathLocality::WindowsWslUnc { distro, linux_path })
                }
                WindowsToWslResult::MountPath(_) => Ok(WslPathLocality::Native),
            }
        }
        PathHost::Wsl => {
            let rest = path
                .strip_prefix(mount_root.trim_end_matches('/'))
                .and_then(|rest| rest.strip_prefix('/'));
            let drive = rest
                .and_then(|rest| rest.split('/').next())
                .filter(|segment| segment.len() == 1)
                .and_then(|segment| segment.chars().next())
                .filter(char::is_ascii_alphabetic);
            match drive {
                Some(drive) => Ok(WslPathLocality::WslWindowsDriveMount {
                    drive: drive.to_ascii_uppercase(),
                    windows_path: wsl_mount_to_windows_path(path, mount_root)?,
                }),
                None => Ok(WslPathLocality::Native),
            }
        }
        PathHost::Other => Ok(WslPathLocality::Native),
    }
}

/// [`classify_path_locality_on`] for this machine and WSL's default mount root.
pub fn classify_path_locality(path: &Path) -> Result<WslPathLocality, WslError> {
    classify_path_locality_on(
        PathHost::current(),
        &path.to_string_lossy(),
        DEFAULT_WSL_MOUNT_ROOT,
    )
}

/// Whether git reads under `path` get the cross-bridge limits: false for a native path, for one that
/// cannot be classified, and when [`ADAPTIVE_GIT_TIMEOUT_ENV`] is `0`.
#[must_use]
pub fn slow_git_path(path: &Path) -> bool {
    std::env::var_os(ADAPTIVE_GIT_TIMEOUT_ENV).is_none_or(|value| value != "0")
        && classify_path_locality(path).is_ok_and(|locality| locality.crosses_bridge())
}
