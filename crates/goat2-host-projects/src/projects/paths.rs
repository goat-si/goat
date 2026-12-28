//! Workspace roots: v1 `WorkspacePaths.normalizeWorkspaceRoot` (`apps/server/src/workspace/WorkspacePaths.ts:142-186`
//! @ 916b5ccc1b2) with `expandHomePath` (`packages/provider-core/src/server/pathExpansion.ts:5-12`), then the
//! GOAT 2 rule from PRD part5/projects.md section 2: the stored root is the real path (symlinks resolved),
//! and two roots name the same folder when the file system says so, so `~/Dev/x` and `~/dev/x` on a
//! case-insensitive Mac volume are one folder.

use std::io;
use std::path::{Path, PathBuf};

use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};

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
    /// For an agent behind the Vault fence.
    #[error(transparent)]
    Fence(#[from] FenceRule),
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
    normalize_workspace_root_for(raw, home, create_if_missing, None)
}

/// The same for an agent behind the Vault fence. The fence's guard then checks the folder, and makes it.
pub fn normalize_workspace_root_for(
    raw: &str,
    home: Option<&Path>,
    create_if_missing: bool,
    fenced: Option<&FencedCaller>,
) -> Result<String, WorkspaceRootError> {
    let expanded = expand_home(raw, home);
    let normalized = resolve(&expanded).map_err(|source| WorkspaceRootError::StatFailed {
        normalized: expanded.display().to_string(),
        phase: "validate-existing",
        source,
    })?;
    let shown = || normalized.display().to_string();
    if let Some(caller) = fenced {
        let files = caller.files()?;
        let folder = match create_if_missing {
            true => files.make_folder(&normalized),
            false => files.folder(&normalized),
        };
        let folder = folder.map_err(|refusal| match refusal {
            FolderRefusal::Missing => WorkspaceRootError::NotExists {
                normalized: shown(),
            },
            FolderRefusal::NotAFolder => WorkspaceRootError::NotDirectory {
                normalized: shown(),
            },
            refusal => FenceRule::of(&refusal).map_or_else(
                || WorkspaceRootError::StatFailed {
                    normalized: shown(),
                    phase: "validate-existing",
                    source: io::Error::other(refusal),
                },
                WorkspaceRootError::Fence,
            ),
        })?;
        // The path that was checked, and no look at the one that was given: a link in it can have changed.
        let real = folder.path().to_str().map(str::to_owned);
        return real.ok_or_else(|| WorkspaceRootError::NotUtf8 {
            normalized: shown(),
        });
    }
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
    // Windows: canonicalize answers `\\?\C:\...`, which git for Windows cannot open as an argument and which
    // GOAT 1 never stored (lexical path.resolve). Keep the plain form whenever it names the same folder
    // (fuck-powershell canonicalize-verbatim-path); `same_folder` still matches roots stored verbatim before.
    goat2_engine_api::verbatim::plain_path(&real)
        .into_owned()
        .into_os_string()
        .into_string()
        .map_err(|os| WorkspaceRootError::NotUtf8 {
            normalized: os.to_string_lossy().into_owned(),
        })
}

/// Whether two stored (real) roots name the same folder. Equal strings always do. Otherwise two real
/// paths of one folder can differ only in letter case (a case-insensitive volume), so only then is
/// the file system asked, by device and inode; a root that no longer exists matches by string only.
pub fn same_folder(a: &str, b: &str) -> bool {
    // Roots stored before R-FP-8a may be verbatim (`\\?\C:\x`) where newer ones are plain (`C:\x`): compare the
    // plain forms, which also match when the folder no longer exists.
    let (a, b) = (plain_text(a), plain_text(b));
    let (a, b) = (a.as_ref(), b.as_ref());
    if a == b {
        return true;
    }
    if a.to_lowercase() != b.to_lowercase() {
        return false;
    }
    same_file(Path::new(a), Path::new(b))
}

/// The plain spelling of a stored root (Windows verbatim prefix dropped when the plain form names the same file).
fn plain_text(root: &str) -> std::borrow::Cow<'_, str> {
    match goat2_engine_api::verbatim::plain_path(Path::new(root)) {
        std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(root),
        std::borrow::Cow::Owned(plain) => plain
            .into_os_string()
            .into_string()
            .map_or(std::borrow::Cow::Borrowed(root), std::borrow::Cow::Owned),
    }
}

// R-FP-8a canonicalize-verbatim-path: Windows canonicalize answers `\\?\C:\...`.
#[cfg(all(test, windows))]
mod windows_verbatim_tests {
    use super::*;

    #[test]
    fn workspace_roots_are_stored_in_plain_form() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("repo");
        let stored = normalize_workspace_root(raw.to_str().unwrap(), None, true).unwrap();
        assert!(!stored.starts_with(r"\\?\"), "{stored}");
        assert!(Path::new(&stored).is_dir(), "{stored}");
    }

    #[test]
    fn a_root_stored_verbatim_is_the_same_folder_as_its_plain_form() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("repo");
        let plain = normalize_workspace_root(raw.to_str().unwrap(), None, true).unwrap();
        let legacy = std::fs::canonicalize(&raw)
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        assert!(legacy.starts_with(r"\\?\"), "{legacy}");
        assert!(same_folder(&legacy, &plain));
        assert!(same_folder(&plain, &legacy));
        // A legacy root whose folder is gone still matches its plain spelling.
        std::fs::remove_dir(&raw).unwrap();
        assert!(same_folder(&legacy, &plain));
    }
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

#[cfg(all(test, unix))]
#[path = "paths_fenced_tests.rs"]
mod fenced_tests;

/// A registration grants access to a whole tree. Compare components, never a
/// string prefix such as "/usr" against "/usr-local".
pub(super) fn sensitive(root: &Path, home: Option<&Path>) -> bool {
    let plain = goat2_engine_api::verbatim::plain_path(root);
    let path = plain.as_ref();
    if path.parent().is_none() || !path.is_absolute() {
        return true;
    }
    if let Some(home) = home
        && (home == path || same_file(home, path))
    {
        return true;
    }
    let lower = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let lower = lower.strip_prefix("//?/").unwrap_or(&lower);
    if lower.as_bytes().get(1) == Some(&b':') {
        let first = lower.split('/').nth(1).unwrap_or_default();
        return first == "windows" || first.starts_with("program files");
    }
    [
        "/system",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/var",
        "/library",
        "/private/etc",
        "/private/var",
    ]
    .iter()
    .any(|tree| Path::new(lower).starts_with(tree))
}

/// Resolve the existing part before any create-if-missing side effect.
pub(super) fn prospective_root(
    raw: &str,
    home: Option<&Path>,
) -> Result<PathBuf, WorkspaceRootError> {
    let expanded = expand_home(raw, home);
    let failed = |source| WorkspaceRootError::StatFailed {
        normalized: raw.to_owned(),
        phase: "check-parent",
        source,
    };
    let path = resolve(&expanded).map_err(failed)?;
    for parent in path.ancestors() {
        match std::fs::canonicalize(parent) {
            Ok(real) => {
                return Ok(real.join(
                    path.strip_prefix(parent)
                        .map_err(io::Error::other)
                        .map_err(failed)?,
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(failed(e)),
        }
    }
    Err(WorkspaceRootError::NotExists {
        normalized: raw.to_owned(),
    })
}

#[test]
fn system_tree_policy_observes_component_boundaries() {
    #[cfg(unix)]
    for tree in [
        "/", "/System", "/usr/lib", "/bin", "/sbin", "/etc", "/var/log", "/Library",
    ] {
        assert!(sensitive(Path::new(tree), None), "{tree}");
    }
    #[cfg(unix)]
    for allowed in [
        "/usr-project",
        "/various",
        "/home/user/repo",
        "/work/Library",
    ] {
        assert!(!sensitive(Path::new(allowed), None), "{allowed}");
    }
    #[cfg(windows)]
    for tree in [
        r"C:\",
        r"C:\Windows\system32",
        r"D:\PROGRAM FILES (x86)\app",
        r"\\?\C:\Program Files\app",
    ] {
        assert!(sensitive(Path::new(tree), None), "{tree}");
    }
}
