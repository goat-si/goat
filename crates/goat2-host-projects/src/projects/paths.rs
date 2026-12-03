//! Workspace roots: v1 `WorkspacePaths.normalizeWorkspaceRoot` (`apps/server/src/workspace/WorkspacePaths.ts:142-186`
//! @ 916b5ccc1b2) with `expandHomePath` (`packages/provider-core/src/server/pathExpansion.ts:5-12`), then the
//! GOAT 2 rule from PRD part5/projects.md section 2: the stored root is the real path (symlinks resolved),
//! and two roots name the same folder when the file system says so, so `~/Dev/x` and `~/dev/x` on a
//! case-insensitive Mac volume are one folder.

use std::io;
use std::path::{Path, PathBuf};

/// v1 WorkspaceRootNotExistsError / CreateFailed / StatFailed / NotDirectory (WorkspacePaths.ts:12-61), plus a
/// root that is not UTF-8 (project roots are JSON strings).
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceRootError {
    #[error("Workspace root does not exist: {normalized}")]
    NotExists { normalized: String },
    #[error("Failed to create workspace root: {normalized}")]
    CreateFailed {
        normalized: String,
        source: io::Error,
    },
    #[error("Failed to stat workspace root '{normalized}' during '{phase}'.")]
    StatFailed {
        normalized: String,
        phase: &'static str,
        source: io::Error,
    },
    #[error("Workspace root is not a directory: {normalized}")]
    NotDirectory { normalized: String },
    #[error("Workspace root is not valid UTF-8: {normalized}")]
    NotUtf8 { normalized: String },
}

/// v1 expandHomePath: only a leading "~" or "~/".
fn expand_home(value: &str, home: Option<&Path>) -> PathBuf {
    match home {
        Some(home) if value == "~" => home.to_path_buf(),
        Some(home) if value.starts_with("~/") || value.starts_with("~\\") => home.join(&value[2..]),
        _ => PathBuf::from(value),
    }
}

/// Lexical `path.resolve`: absolute against the host's working directory, "." and ".." folded.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    use std::path::Component;
    let absolute = std::path::absolute(path)?;
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

fn stat(
    normalized: &Path,
    phase: &'static str,
) -> Result<Option<std::fs::Metadata>, WorkspaceRootError> {
    match std::fs::metadata(normalized) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(WorkspaceRootError::StatFailed {
            normalized: normalized.display().to_string(),
            phase,
            source,
        }),
    }
}

/// The stored form of a workspace root. `raw` is already trimmed (the caller parses it as a
/// ProjectText first, as v1's payload schema trims). Creates the folder when asked (v1
/// `createWorkspaceRootIfMissing`), refuses a missing folder or a file, and returns the real path.
pub fn normalize_workspace_root(
    raw: &str,
    home: Option<&Path>,
    create_if_missing: bool,
) -> Result<String, WorkspaceRootError> {
    let expanded = expand_home(raw, home);
    let normalized = resolve(&expanded).map_err(|source| WorkspaceRootError::StatFailed {
        normalized: expanded.display().to_string(),
        phase: "validate-existing",
        source,
    })?;
    let shown = || normalized.display().to_string();
    let mut meta = stat(&normalized, "validate-existing")?;
    if meta.is_none() && create_if_missing {
        std::fs::create_dir_all(&normalized).map_err(|source| {
            WorkspaceRootError::CreateFailed {
                normalized: shown(),
                source,
            }
        })?;
        meta = stat(&normalized, "verify-created")?;
    }
    let Some(meta) = meta else {
        return Err(WorkspaceRootError::NotExists {
            normalized: shown(),
        });
    };
    if !meta.is_dir() {
        return Err(WorkspaceRootError::NotDirectory {
            normalized: shown(),
        });
    }
    // GOAT 2: the real path, so a symlinked spelling of a registered folder is the same project.
    let real =
        std::fs::canonicalize(&normalized).map_err(|source| WorkspaceRootError::StatFailed {
            normalized: shown(),
            phase: "validate-existing",
            source,
        })?;
    real.into_os_string()
        .into_string()
        .map_err(|os| WorkspaceRootError::NotUtf8 {
            normalized: os.to_string_lossy().into_owned(),
        })
}

/// Whether two stored (real) roots name the same folder. Equal strings always do. Otherwise two real
/// paths of one folder can differ only in letter case (a case-insensitive volume), so only then is
/// the file system asked, by device and inode; a root that no longer exists matches by string only.
pub fn same_folder(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.to_lowercase() != b.to_lowercase() {
        return false;
    }
    same_file(Path::new(a), Path::new(b))
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(a: &Path, b: &Path) -> bool {
    // No stable file identity in std here. The real path is resolved again (on Windows it carries the
    // on-disk letter case), so a case-sensitive folder keeps its own spelling and stays distinct.
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}
