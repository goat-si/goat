//! One folder of a workspace, ported from GOAT v1 `WorkspaceEntries.list` with `directoryPath`
//! (`apps/server/src/workspace/WorkspaceEntries.ts:437-627` @ 916b5ccc1b2).
//!
//! Kept from v1: the folder must resolve (through links) inside the root and outside `.git`
//! (:458-470); `.git` itself is never listed (:526); a symbolic link is listed with its target's kind
//! only when the target is inside the root, outside `.git` and not an ancestor of the folder, so
//! "Expand all folders" cannot loop (:478-509); nested repositories on the way down are found by
//! their `.git` (:533-541); nothing is labelled beyond a symbolic link (:546-547). Children come in
//! byte order of their names, as libuv's `scandir` returned them to v1 on Unix.
//!
//! Changed for GOAT 2: ignore labels come from [super::ignore_rules] instead of spawning
//! `git check-ignore` per 1,000 entries; v1's batching of symlink checks (64 at a time, :519-531) is
//! not needed in a blocking thread, which also bounds a hung network target to one thread.

use std::path::{Path, PathBuf};

use goat2_contracts::{WorkspaceEntry, WorkspaceEntryKind, WorkspaceListing};

use super::ignore_rules::{IgnoreCache, IndexState, Repo, git_check_ignore};
use super::paths::{
    FilesError, is_same_or_inside, normalize_root, relative_slash, resolve_within_root,
};

/// A folder of the workspace, checked as v1 checks it before listing.
pub(crate) struct Folder {
    /// The normalized root as given (not canonical).
    pub root: PathBuf,
    /// Canonical root.
    pub real_root: PathBuf,
    /// Canonical folder.
    pub directory: PathBuf,
    /// Relative to the root, `/`-joined, `""` for the root.
    pub relative: String,
}

fn read_error(
    root: &Path,
    partial: &str,
    cause: impl std::fmt::Display,
    missing: bool,
) -> FilesError {
    FilesError::ReadDirectory {
        partial: partial.to_owned(),
        parent: root.join(partial).display().to_string(),
        cause: cause.to_string(),
        missing,
    }
}

fn io_error(root: &Path, partial: &str, e: std::io::Error) -> FilesError {
    let missing = e.kind() == std::io::ErrorKind::NotFound;
    read_error(root, partial, e, missing)
}

fn has_git_segment(relative: &str) -> bool {
    relative.split('/').any(|s| s == ".git")
}

/// A canonical path that passes through a §.git§ folder (a root chosen inside one included).
fn inside_git_dir(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == ".git")
}

/// The folder's identity on disk (device and inode on Unix), to tell a folder from one swapped in.
#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}
#[cfg(not(unix))]
fn identity(path: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(path).ok().map(|_| (0, 0))
}

/// Resolves `directory_path` under `cwd` (v1 :441-470).
pub(crate) fn folder(cwd: &str, directory_path: &str) -> Result<Folder, FilesError> {
    let root = normalize_root(cwd)?;
    let (absolute, relative) = if directory_path.is_empty() {
        (root.clone(), String::new())
    } else {
        resolve_within_root(&root, directory_path).ok_or_else(|| {
            read_error(
                &root,
                directory_path,
                "Workspace file path must be relative to the project root",
                false,
            )
        })?
    };
    let real_root = std::fs::canonicalize(&root).map_err(|e| io_error(&root, directory_path, e))?;
    let directory =
        std::fs::canonicalize(&absolute).map_err(|e| io_error(&root, directory_path, e))?;
    let inside = relative_slash(&real_root, &directory);
    if inside.as_deref().is_none_or(has_git_segment)
        || has_git_segment(&relative)
        || inside_git_dir(&directory)
    {
        return Err(read_error(
            &root,
            directory_path,
            "Directory must be inside the workspace and outside .git.",
            false,
        ));
    }
    if !std::fs::metadata(&directory).is_ok_and(|m| m.is_dir()) {
        return Err(read_error(&root, directory_path, "Not a directory.", false));
    }
    Ok(Folder {
        root,
        real_root,
        directory,
        relative,
    })
}

/// v1 `resolveSymlinkKind` (:480-503).
fn symlink_kind(
    folder: &Folder,
    link: &Path,
    visited: &mut Option<Vec<PathBuf>>,
) -> Option<WorkspaceEntryKind> {
    let resolved = std::fs::canonicalize(link).ok()?;
    if !is_same_or_inside(&folder.real_root, &resolved)
        || relative_slash(&folder.real_root, &resolved).is_some_and(|r| has_git_segment(&r))
    {
        return None;
    }
    let meta = std::fs::metadata(&resolved).ok()?;
    if meta.is_file() {
        return Some(WorkspaceEntryKind::File);
    }
    if !meta.is_dir() {
        return None;
    }
    // Reject canonical ancestors so "Expand all folders" cannot follow a cycle (:471-479).
    let folders = visited.get_or_insert_with(|| {
        let mut folders = vec![folder.real_root.clone()];
        let mut current = folder.root.clone();
        for segment in folder.relative.split('/').filter(|s| !s.is_empty()) {
            current.push(segment);
            if let Ok(real) = std::fs::canonicalize(&current) {
                folders.push(real);
            }
        }
        folders
    });
    (!folders.iter().any(|f| is_same_or_inside(&resolved, f)))
        .then_some(WorkspaceEntryKind::Directory)
}

/// Lists one folder level with v1's rules and git's ignore answers.
pub fn list(
    cache: &IgnoreCache,
    cwd: &str,
    directory_path: &str,
) -> Result<WorkspaceListing, FilesError> {
    let folder = folder(cwd, directory_path)?;
    let before = identity(&folder.directory);
    let mut children: Vec<_> = std::fs::read_dir(&folder.directory)
        .map_err(|e| io_error(&folder.root, directory_path, e))?
        .filter_map(Result::ok)
        .collect();
    // The folder was checked by its canonical path, then opened by name: if a folder on the way was
    // swapped for a link or another folder in between, the listing may come from elsewhere, so check
    // the path and the folder's identity again (v1 had the same window between realpath and readdir).
    let again = std::fs::canonicalize(folder.root.join(&folder.relative))
        .map_err(|e| io_error(&folder.root, directory_path, e))?;
    if again != folder.directory || before.is_none() || identity(&folder.directory) != before {
        return Err(read_error(
            &folder.root,
            directory_path,
            "The folder changed while it was read.",
            false,
        ));
    }
    children.sort_by_key(std::fs::DirEntry::file_name);
    let mut visited = None;
    // (entry, lstat says folder): git classifies a link as a file whatever it points at.
    let mut entries: Vec<(WorkspaceEntry, String, bool)> = Vec::with_capacity(children.len());
    for child in &children {
        let name = child.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let Ok(file_type) = child.file_type() else {
            continue;
        };
        let kind = if file_type.is_dir() {
            Some(WorkspaceEntryKind::Directory)
        } else if file_type.is_file() {
            Some(WorkspaceEntryKind::File)
        } else if file_type.is_symlink() {
            symlink_kind(&folder, &child.path(), &mut visited)
        } else {
            None
        };
        let Some(kind) = kind else { continue };
        let path = if folder.relative.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", folder.relative)
        };
        entries.push((
            WorkspaceEntry {
                path,
                kind,
                ignored: None,
            },
            name,
            file_type.is_dir(),
        ));
    }
    let labels = ignore_labels(cache, &folder, &entries);
    Ok(WorkspaceListing {
        entries: entries
            .into_iter()
            .zip(labels)
            .map(|((mut entry, _, _), ignored)| {
                if ignored {
                    entry.ignored = Some(true);
                }
                entry
            })
            .collect(),
        truncated: false,
    })
}

fn ignore_labels(
    cache: &IgnoreCache,
    folder: &Folder,
    entries: &[(WorkspaceEntry, String, bool)],
) -> Vec<bool> {
    let none = || vec![false; entries.len()];
    // Git refuses to classify paths beyond a symbolic link (v1 :546-547, :579-583).
    let through_symlink = relative_slash(&folder.real_root, &folder.directory).as_deref()
        != Some(folder.relative.as_str());
    if through_symlink || entries.is_empty() {
        return none();
    }
    let Some(mut repo) = Repo::discover(&folder.real_root) else {
        // Git metadata kept elsewhere (GIT_DIR / GIT_WORK_TREE, no .git here): only git knows; ask it
        // the way v1 did, from the workspace root with paths relative to it.
        if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_WORK_TREE").is_some() {
            let paths: Vec<String> = entries
                .iter()
                .map(|(entry, _, _)| entry.path.clone())
                .collect();
            return git_check_ignore(&folder.real_root, &paths).unwrap_or_else(none);
        }
        return none();
    };
    let Some(root_in_repo) = relative_slash(&repo.workdir, &folder.real_root) else {
        return none();
    };
    let mut segments: Vec<String> = root_in_repo
        .split('/')
        .chain(folder.relative.split('/'))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    // A submodule answers for itself (v1 switched gitRoot when check-ignore exited 128, :585-590);
    // a nested clone the outer index does not link stays under the outer repository's rules.
    let relative: Vec<&str> = folder
        .relative
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    for depth in 1..=relative.len() {
        let candidate = folder.real_root.join(relative[..depth].join("/"));
        if std::fs::symlink_metadata(candidate.join(".git")).is_err() {
            continue;
        }
        let Some(in_repo) = relative_slash(&repo.workdir, &candidate) else {
            continue;
        };
        let linked = match cache.index(&repo) {
            IndexState::Exact(ix) => ix.is_gitlink(&in_repo),
            IndexState::Missing => false,
            // v1's test: git refuses (128) a path inside a submodule (:585-590).
            IndexState::Unknown => {
                git_check_ignore(&repo.workdir, &[format!("{in_repo}/.git")]).is_none()
            }
        };
        if linked && let Some(sub) = Repo::open(&candidate) {
            segments = relative[depth..].iter().map(|s| (*s).to_owned()).collect();
            repo = sub;
        }
    }
    let segment_refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    let children: Vec<(&str, bool)> = entries
        .iter()
        .map(|(_, name, is_dir)| (name.as_str(), *is_dir))
        .collect();
    if let Some(labels) = cache.classify(&repo, &segment_refs, &children) {
        return labels;
    }
    let prefix = segments.join("/");
    let paths: Vec<String> = children
        .iter()
        .map(|(name, _)| {
            if prefix.is_empty() {
                (*name).to_owned()
            } else {
                format!("{prefix}/{name}")
            }
        })
        .collect();
    git_check_ignore(&repo.workdir, &paths).unwrap_or_else(none)
}
