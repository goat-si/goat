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
    held: Option<&HeldRoot>,
    visited: &mut Option<Vec<PathBuf>>,
) -> Option<WorkspaceEntryKind> {
    let resolved = std::fs::canonicalize(link).ok()?;
    if !is_same_or_inside(&folder.real_root, &resolved)
        || relative_slash(&folder.real_root, &resolved).is_some_and(|r| has_git_segment(&r))
    {
        return None;
    }
    if target_kind(&folder.real_root, &resolved, held)? == Kind::File {
        return Some(WorkspaceEntryKind::File);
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

/// The kind of a link's checked target (canonical, inside the root). On Unix it is looked up from the
/// held root one name at a time without following links, so a folder on the way swapped for an
/// outside link since the check cannot lend the listing an outside entry's kind (review on
/// 05762a37d); only folders and files count.
fn target_kind(real_root: &Path, resolved: &Path, held: Option<&HeldRoot>) -> Option<Kind> {
    #[cfg(unix)]
    if let Some((_, root_fd)) = held {
        use super::anchored::{EntryKind, kind_at, open_dir_in};
        let relative = resolved.strip_prefix(real_root).ok()?;
        let Some(name) = relative.file_name() else {
            return Some(Kind::Directory);
        };
        let parent = open_dir_in(root_fd, relative.parent().unwrap_or(Path::new(""))).ok()?;
        return match kind_at(&parent, name).ok()? {
            EntryKind::Directory => Some(Kind::Directory),
            EntryKind::File => Some(Kind::File),
            _ => None,
        };
    }
    let _ = (real_root, held);
    let meta = std::fs::metadata(resolved).ok()?;
    if meta.is_file() {
        Some(Kind::File)
    } else if meta.is_dir() {
        Some(Kind::Directory)
    } else {
        None
    }
}

/// A workspace root held open (Unix): its canonical path and descriptor (see
/// [super::anchored::hold_root]). Search holds one for a whole walk.
#[cfg(unix)]
pub(crate) type HeldRoot = (PathBuf, std::os::fd::OwnedFd);
#[cfg(not(unix))]
pub(crate) type HeldRoot = ();

/// What a child of a folder is, without following a link.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    File,
    Symlink,
    Other,
}

/// The folder's children by name (unsorted). On Unix they are read through a descriptor: the root
/// is held (the caller's, or held here), the checked canonical folder is opened from it one name at
/// a time without following links, and the entries come from that descriptor, so the names belong
/// to the folder that was checked whatever has taken a path since (P5-M workspace.list; search P2).
fn children(
    folder: &Folder,
    directory_path: &str,
    held: Option<&HeldRoot>,
) -> Result<Vec<(std::ffi::OsString, Kind)>, FilesError> {
    let changed = || {
        read_error(
            &folder.root,
            directory_path,
            "The folder changed while it was read.",
            false,
        )
    };
    #[cfg(unix)]
    {
        use super::anchored::{EntryKind, hold_root, identity_of, open_dir_in, read_dir_in};
        let own;
        let (real_root, root_fd) = match held {
            Some((real_root, fd)) => (real_root, fd),
            None => {
                own = hold_root(&folder.root)
                    .map_err(|e| io_error(&folder.root, directory_path, e))?;
                (&own.0, &own.1)
            }
        };
        if *real_root != folder.real_root {
            return Err(changed());
        }
        let relative = folder
            .directory
            .strip_prefix(&folder.real_root)
            .map_err(|_| changed())?;
        #[cfg(test)]
        list_hook::run(&folder.directory, list_hook::Stage::Open);
        let dir = open_dir_in(root_fd, relative).map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => changed(),
            _ => io_error(&folder.root, directory_path, e),
        })?;
        let entries = read_dir_in(&dir).map_err(|e| io_error(&folder.root, directory_path, e))?;
        #[cfg(test)]
        list_hook::run(&folder.directory, list_hook::Stage::Recheck);
        // Links are classified by path ([symlink_kind]): the path must still name this folder.
        let again = std::fs::canonicalize(folder.root.join(&folder.relative))
            .map_err(|e| io_error(&folder.root, directory_path, e))?;
        if again != folder.directory || identity(&folder.directory) != identity_of(&dir).ok() {
            return Err(changed());
        }
        Ok(entries
            .into_iter()
            .map(|(name, kind)| {
                let kind = match kind {
                    EntryKind::Directory => Kind::Directory,
                    EntryKind::File => Kind::File,
                    EntryKind::Symlink => Kind::Symlink,
                    EntryKind::Other => Kind::Other,
                };
                (name, kind)
            })
            .collect())
    }
    #[cfg(not(unix))]
    {
        let _ = held;
        let before = identity(&folder.directory);
        let entries: Vec<_> = std::fs::read_dir(&folder.directory)
            .map_err(|e| io_error(&folder.root, directory_path, e))?
            .filter_map(Result::ok)
            .map(|child| {
                let kind = match child.file_type() {
                    Ok(t) if t.is_dir() => Kind::Directory,
                    Ok(t) if t.is_file() => Kind::File,
                    Ok(t) if t.is_symlink() => Kind::Symlink,
                    _ => Kind::Other,
                };
                (child.file_name(), kind)
            })
            .collect();
        // Checked by its canonical path, then opened by name: check the path and identity again
        // (v1 had the same window between realpath and readdir; Windows residual).
        let again = std::fs::canonicalize(folder.root.join(&folder.relative))
            .map_err(|e| io_error(&folder.root, directory_path, e))?;
        if again != folder.directory || before.is_none() || identity(&folder.directory) != before {
            return Err(changed());
        }
        Ok(entries)
    }
}

/// Lists one folder level with v1's rules and git's ignore answers.
pub fn list(
    cache: &IgnoreCache,
    cwd: &str,
    directory_path: &str,
) -> Result<WorkspaceListing, FilesError> {
    list_held(cache, cwd, directory_path, None)
}

/// [list] reading through an already held root (search's walk), else holding one per call.
pub(crate) fn list_held(
    cache: &IgnoreCache,
    cwd: &str,
    directory_path: &str,
    held: Option<&HeldRoot>,
) -> Result<WorkspaceListing, FilesError> {
    let folder = folder(cwd, directory_path)?;
    // One held root for the folder read and the link kinds (Unix).
    #[cfg(unix)]
    let own;
    #[cfg(unix)]
    let held = Some(match held {
        Some(held) => held,
        None => {
            own = super::anchored::hold_root(&folder.root)
                .map_err(|e| io_error(&folder.root, directory_path, e))?;
            &own
        }
    });
    let mut children = children(&folder, directory_path, held)?;
    children.sort_by(|a, b| a.0.cmp(&b.0));
    let mut visited = None;
    // (entry, lstat says folder): git classifies a link as a file whatever it points at.
    let mut entries: Vec<(WorkspaceEntry, String, bool)> = Vec::with_capacity(children.len());
    for (raw, child_kind) in &children {
        let name = raw.to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let kind = match child_kind {
            Kind::Directory => Some(WorkspaceEntryKind::Directory),
            Kind::File => Some(WorkspaceEntryKind::File),
            Kind::Symlink => symlink_kind(&folder, &folder.directory.join(raw), held, &mut visited),
            Kind::Other => None,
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
            *child_kind == Kind::Directory,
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

/// Test seam: steps run just before a folder is opened and just before it is checked again, keyed
/// by the folder's canonical path so parallel tests do not see each other's.
#[cfg(test)]
pub(crate) mod list_hook {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Stage {
        Open,
        Recheck,
    }

    type Hook = (PathBuf, Stage, Box<dyn FnOnce() + Send>);
    static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());

    pub fn set(folder: PathBuf, stage: Stage, step: impl FnOnce() + Send + 'static) {
        HOOKS.lock().unwrap().push((folder, stage, Box::new(step)));
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) fn run(folder: &Path, stage: Stage) {
        let step = {
            let mut hooks = HOOKS.lock().unwrap();
            let at = hooks
                .iter()
                .position(|(f, s, _)| f == folder && *s == stage);
            at.map(|at| hooks.remove(at).2)
        };
        if let Some(step) = step {
            step();
        }
    }
}
