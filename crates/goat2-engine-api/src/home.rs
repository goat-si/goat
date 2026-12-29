//! GOAT-owned paths. Provider environments and redaction may need both home variables.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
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

/// Expand `~`, `~/...`, and `~\...` against `home` without consulting the process environment.
/// Non-tilde paths are returned as-is; returns `None` only when tilde expansion is requested and
/// `home` is `None`.
pub fn expand_home_with(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    if value == "~" {
        return home.map(Path::to_path_buf);
    }
    if value.starts_with("~/") || value.starts_with("~\\") {
        let mut path = home?.to_path_buf();
        let rest = value[2..].trim_start_matches(['/', '\\']);
        if !rest.is_empty() {
            path.push(rest);
        }
        return Some(path);
    }
    Some(PathBuf::from(value))
}

/// Expand `~`, `~/...`, and `~\...` against [home_dir] (`USERPROFILE` / `HOMEDRIVE`+`HOMEPATH`
/// on Windows, `HOME` elsewhere). Non-tilde paths are returned as-is; returns `None` only when
/// tilde expansion is requested and no home directory is configured.
pub fn expand_home(value: &str) -> Option<PathBuf> {
    expand_home_with(value, home_dir().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_home_prefers_windows_profile_and_drive_path() {
        assert_eq!(
            select_home(
                true,
                Some(OsStr::new("/unix/home")),
                Some(OsStr::new(r"C:\Users\alice")),
                Some(OsStr::new("D:")),
                Some(OsStr::new(r"\Users\fallback")),
            ),
            Some(PathBuf::from(r"C:\Users\alice"))
        );
        assert_eq!(
            select_home(
                true,
                Some(OsStr::new("/unix/home")),
                None,
                Some(OsStr::new("C:")),
                Some(OsStr::new(r"\Users\alice")),
            ),
            Some(PathBuf::from(r"C:\Users\alice"))
        );
        assert_eq!(
            select_home(
                false,
                Some(OsStr::new("/home/alice")),
                Some(OsStr::new(r"C:\Users\alice")),
                None,
                None,
            ),
            Some(PathBuf::from("/home/alice"))
        );
    }

    #[test]
    fn expand_home_with_handles_tilde_slashes_and_missing_home() {
        let home = Path::new("/home/alice");
        assert_eq!(expand_home_with("~", Some(home)), Some(home.to_path_buf()));
        assert_eq!(expand_home_with("~/", Some(home)), Some(home.to_path_buf()));
        assert_eq!(
            expand_home_with("~\\", Some(home)),
            Some(home.to_path_buf())
        );
        assert_eq!(
            expand_home_with("~/bin/tool", Some(home)),
            Some(PathBuf::from("/home/alice/bin/tool"))
        );
        assert_eq!(
            expand_home_with("~\\bin\\tool", Some(home)),
            Some(home.join(r"bin\tool"))
        );
        // Leading extra slashes must not escape home via absolute PathBuf::push.
        assert_eq!(
            expand_home_with("~///etc/passwd", Some(home)),
            Some(PathBuf::from("/home/alice/etc/passwd"))
        );
        // Other users' ~name and non-tilde paths are returned untouched.
        assert_eq!(
            expand_home_with("~bob/bin", Some(home)),
            Some(PathBuf::from("~bob/bin"))
        );
        assert_eq!(
            expand_home_with("/usr/local/bin/fx", None),
            Some(PathBuf::from("/usr/local/bin/fx"))
        );
        // Missing home fails closed for tilde paths.
        assert_eq!(expand_home_with("~", None), None);
        assert_eq!(expand_home_with("~/bin/tool", None), None);
        assert_eq!(expand_home_with("~\\bin\\tool", None), None);
    }
}
