//! Workspace paths, ported from GOAT v1 `apps/server/src/workspace/WorkspacePaths.ts` @ 916b5ccc1b2
//! (`normalizeWorkspaceRoot` :154-195, `resolveRelativePathWithinRoot` :197-226).

use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::{AgentSurfaceErrorCode, CommandError};

/// Failures with v1's `ProjectEntriesFailure` literals (`packages/contracts/src/project.ts:381-390`).
#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("Workspace root must be an absolute path: {0}")]
    RootNotAbsolute(String),
    #[error("Workspace root does not exist: {0}")]
    RootNotFound(String),
    #[error("Workspace root is not a directory: {0}")]
    RootNotDirectory(String),
    #[error("Failed to stat workspace root '{0}': {1}")]
    RootStat(String, io::Error),
    #[error("The directory does not exist.")]
    DirectoryNotFound,
    #[error("The path is not a directory.")]
    NotADirectory,
    #[error("The directory cannot be read.")]
    DirectoryReadFailed,
    #[error("Permission denied reading the directory.")]
    PermissionDenied,
    #[error("Access to this directory is restricted.")]
    DirectoryRestricted,
    /// `workspace_git_status`: git could not start, failed, or ran past its bounds (10 s, longer across the WSL bridge; 16 MiB).
    #[error("git could not report the workspace's status")]
    GitStatus,
}

impl FilesError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::RootNotAbsolute(_) => "invalid_request",
            Self::RootNotFound(_) => "workspace_root_not_found",
            Self::RootNotDirectory(_) => "workspace_root_not_directory",
            Self::RootStat(..) => "workspace_root_stat_failed",
            Self::DirectoryNotFound | Self::NotADirectory | Self::DirectoryReadFailed => {
                "directory_list_failed"
            }
            Self::PermissionDenied => "permission_denied",
            Self::DirectoryRestricted => "workspace_path_outside_root",
            Self::GitStatus => "git_status_failed",
        }
    }

    pub fn to_command_error(&self) -> CommandError {
        let code = match self {
            Self::RootNotAbsolute(_) => AgentSurfaceErrorCode::InvalidRequest,
            Self::RootNotFound(_) | Self::DirectoryNotFound => AgentSurfaceErrorCode::NotFound,
            Self::PermissionDenied | Self::DirectoryRestricted => {
                AgentSurfaceErrorCode::PermissionDenied
            }
            Self::RootNotDirectory(_) | Self::NotADirectory | Self::DirectoryReadFailed => {
                AgentSurfaceErrorCode::FailedPrecondition
            }
            Self::RootStat(..) => AgentSurfaceErrorCode::Internal,
            Self::GitStatus => AgentSurfaceErrorCode::Unavailable,
        };
        CommandError {
            code,
            reason: self.reason().to_owned(),
            message: self.to_string(),
            retryable: false,
            details: None,
        }
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    goat2_engine_api::home::home_dir()
}

/// v1 `expandHomePath` (provider-core pathExpansion.ts:5-12): `~`, `~/x` and `~\x` start at the home
/// folder; like Node's `path.join` extra leading separators of the rest are dropped.
pub(crate) fn expand_home(value: &str) -> PathBuf {
    let rest = if value == "~" {
        Some("")
    } else {
        value
            .strip_prefix("~/")
            .or_else(|| value.strip_prefix("~\\"))
    };
    match (rest, home_dir()) {
        (Some(rest), Some(home)) => {
            let rest = rest.trim_start_matches(|c| c == '/' || (cfg!(windows) && c == '\\'));
            home.join(rest)
        }
        _ => PathBuf::from(value),
    }
}

/// Node `path.resolve` for an absolute path: drops `.` and folds `..` without touching the disk.
/// v1 `msysDrivePathToWindows` (`packages/shared/src/path.ts:73-85`): `/c/x/y` or `/cygdrive/c/x/y` to
/// `C:\x\y`; `None` for any other path.
pub(crate) fn msys_drive_path_to_windows(value: &str) -> Option<String> {
    let value = value.trim();
    let rest = value.strip_prefix('/')?;
    let rest = rest.strip_prefix("cygdrive/").unwrap_or(rest);
    let mut chars = rest.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if !(tail.is_empty() || tail.starts_with('/')) {
        return None;
    }
    let mut joined = String::new();
    let mut last_sep = false;
    for c in tail.chars() {
        let sep = c == '/' || c == '\\';
        if sep && last_sep {
            continue;
        }
        joined.push(if sep { '\\' } else { c });
        last_sep = sep;
    }
    let joined = joined.trim_end_matches('\\');
    Some(format!(
        "{}:{}",
        drive.to_ascii_uppercase(),
        if joined.is_empty() { "\\" } else { joined }
    ))
}

pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

/// v1 `normalizeWorkspaceRoot` without `createIfMissing` (the Files tab never creates a root).
/// GOAT 2 refuses a relative root: the host's own working folder means nothing to the person.
pub fn normalize_root(cwd: &str) -> Result<PathBuf, FilesError> {
    let root =
        lexical_root(cwd).ok_or_else(|| FilesError::RootNotAbsolute(cwd.trim().to_owned()))?;
    let shown = root.display().to_string();
    // A WSL share or drive-mount path that is malformed is refused before the disk sees it.
    if goat2_host_kit::wsl::classify_path_locality(&root).is_err() {
        return Err(FilesError::RootNotFound(shown));
    }
    match std::fs::metadata(&root) {
        Ok(meta) if meta.is_dir() => Ok(root),
        Ok(_) => Err(FilesError::RootNotDirectory(shown)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(FilesError::RootNotFound(shown)),
        Err(e) => Err(FilesError::RootStat(shown, e)),
    }
}

/// [normalize_root] without touching the disk: the absolute, lexically normalized root, or `None`
/// for a relative one.
pub(crate) fn lexical_root(cwd: &str) -> Option<PathBuf> {
    let trimmed = cwd.trim();
    // v1 `nativeWorkspacePath` (WorkspacePaths.ts:112-114): a Windows host driven from Git Bash or
    // Cygwin may be sent `/c/...` or `/cygdrive/c/...`.
    let native = if cfg!(windows) {
        msys_drive_path_to_windows(trimmed)
    } else {
        None
    };
    let expanded = expand_home(native.as_deref().unwrap_or(trimmed));
    if !expanded.is_absolute() {
        return None;
    }
    Some(lexical(&expanded))
}

/// v1 `resolveRelativePathWithinRoot`: the absolute path and the `/`-joined relative path, or
/// `None` when the path is absolute, empty, the root itself or leaves the root.
pub fn resolve_within_root(root: &Path, relative: &str) -> Option<(PathBuf, String)> {
    // Only the host separator is a separator: on POSIX a backslash is a file name character.
    let candidate = Path::new(relative);
    if candidate.is_absolute() || candidate.has_root() {
        return None;
    }
    let absolute = lexical(&root.join(candidate));
    let rest = absolute.strip_prefix(root).ok()?;
    let parts: Vec<String> = rest
        .components()
        .map(|c| match c {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if parts.is_empty() {
        return None;
    }
    Some((absolute, parts.join("/")))
}

/// True when `raw` contains a raw `..` parent traversal segment (or, on Windows, a dot/space-only
/// segment with two or more dots, or an NTFS `:stream` suffix on such a segment like `..:$DATA`).
pub(crate) fn has_raw_parent_dir_segment(raw: &str) -> bool {
    has_raw_parent_dir_segment_on(raw, cfg!(windows))
}

pub(crate) fn has_raw_parent_dir_segment_on(raw: &str, windows: bool) -> bool {
    raw.split(['/', '\\']).any(|seg| {
        if seg == ".." {
            return true;
        }
        if !windows {
            return false;
        }
        let base = seg.split(':').next().unwrap_or(seg);
        !base.is_empty()
            && base.bytes().all(|b| b == b'.' || b == b' ')
            && base.bytes().filter(|&b| b == b'.').count() >= 2
    })
}

/// `child` is `parent` or inside it (both canonical).
pub(crate) fn is_same_or_inside(parent: &Path, child: &Path) -> bool {
    child.starts_with(parent)
}

/// The `/`-joined relative path of `child` under `parent`, or `None` when outside.
pub(crate) fn relative_slash(parent: &Path, child: &Path) -> Option<String> {
    let rest = child.strip_prefix(parent).ok()?;
    Some(
        rest.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_inside_and_refuses_escapes_like_v1() {
        assert_eq!(
            msys_drive_path_to_windows("/c/Users/jun//x/").as_deref(),
            Some("C:\\Users\\jun\\x")
        );
        assert_eq!(
            msys_drive_path_to_windows("/cygdrive/d").as_deref(),
            Some("D:\\")
        );
        assert_eq!(msys_drive_path_to_windows("/cd/x"), None);
        assert_eq!(msys_drive_path_to_windows("/tmp"), None);
        let root = Path::new("/w/repo");
        assert_eq!(
            resolve_within_root(root, "src/./lib/../main.rs").map(|r| r.1),
            Some("src/main.rs".into())
        );
        assert!(resolve_within_root(root, "../other").is_none());
        assert!(resolve_within_root(root, "src/../..").is_none());
        assert!(resolve_within_root(root, ".").is_none());
        assert!(resolve_within_root(root, "").is_none());
        assert!(resolve_within_root(root, "/etc").is_none());
    }

    #[test]
    fn a_relative_or_missing_root_is_refused_with_v1_reasons() {
        assert_eq!(
            normalize_root("rel/dir").unwrap_err().reason(),
            "invalid_request"
        );
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert_eq!(
            normalize_root(missing.to_str().unwrap())
                .unwrap_err()
                .reason(),
            "workspace_root_not_found"
        );
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            normalize_root(file.to_str().unwrap()).unwrap_err().reason(),
            "workspace_root_not_directory"
        );
        let padded = format!("  {}/./  ", dir.path().display());
        assert_eq!(normalize_root(&padded).unwrap(), dir.path());
        // v1 expandHomePath: "~//x" and "~\x" both start at the home folder.
        if let Some(home) = home_dir() {
            assert_eq!(expand_home("~//Documents"), home.join("Documents"));
            assert_eq!(expand_home("~\\Documents"), home.join("Documents"));
            assert_eq!(expand_home("~"), home);
        }
    }

    #[test]
    fn raw_parent_dir_segment_catches_posix_and_windows_variants() {
        for bad in [
            "/a/../b",
            "/a/b/..",
            "../x",
            "~/../secret",
            "\\\\server\\share\\sub\\..\\other",
        ] {
            assert!(has_raw_parent_dir_segment_on(bad, false), "posix: {bad}");
            assert!(has_raw_parent_dir_segment_on(bad, true), "windows: {bad}");
        }
        for win_bad in [
            "C:\\a\\.. \\b",
            "C:\\a\\...\\b",
            "C:\\a\\..:$DATA\\b",
            "C:\\a\\. .\\b",
        ] {
            assert!(
                has_raw_parent_dir_segment_on(win_bad, true),
                "windows: {win_bad}"
            );
        }
        for ok in [
            "/a/b/c.txt",
            "/a/..hidden/file.rs",
            "/a/foo..bar/baz.md",
            "~/projects/goat2",
            "C:\\Users\\jun\\v1..v2\\file.txt",
        ] {
            assert!(!has_raw_parent_dir_segment_on(ok, false), "posix ok: {ok}");
            assert!(!has_raw_parent_dir_segment_on(ok, true), "windows ok: {ok}");
        }
    }
}
