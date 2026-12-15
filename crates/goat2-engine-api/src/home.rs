//! GOAT-owned paths. Provider environments and redaction may need both home variables.

use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

/// Select a profile without consulting or mutating the process environment.
pub fn select_home(
    windows: bool,
    home: Option<&OsStr>,
    profile: Option<&OsStr>,
    drive: Option<&OsStr>,
    path: Option<&OsStr>,
) -> Option<PathBuf> {
    let home = home.filter(|s| !s.is_empty());
    if windows {
        if let Some(profile) = profile.filter(|s| !s.is_empty()) {
            return Some(profile.into());
        }
        if let (Some(d), Some(p)) = (
            drive.filter(|s| !s.is_empty()),
            path.filter(|s| !s.is_empty()),
        ) {
            let mut combined = d.to_owned();
            combined.push(p);
            return Some(combined.into());
        }
    }
    home.map(PathBuf::from)
}

/// Native profile on Windows, HOME elsewhere.
pub fn home_dir() -> Option<PathBuf> {
    use std::env::var_os;
    select_home(
        cfg!(windows),
        var_os("HOME").as_deref(),
        var_os("USERPROFILE").as_deref(),
        var_os("HOMEDRIVE").as_deref(),
        var_os("HOMEPATH").as_deref(),
    )
}

/// For callers that historically accepted USERPROFILE on Unix when HOME was absent.
pub fn host_home() -> Option<PathBuf> {
    home_dir().or_else(|| {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
}

/// Explicit data root from the environment. CLI flags take precedence over both names.
pub fn data_dir_env() -> Option<OsString> {
    ["GOAT2_DATA_DIR", "GOAT2_HOME"]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|s| !s.is_empty()))
}

/// Guards must still cover the tool-specific HOME when a separate profile wins.
pub fn protected_homes() -> impl Iterator<Item = PathBuf> {
    [std::env::var_os("HOME"), std::env::var_os("USERPROFILE")]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .chain(home_dir())
}
