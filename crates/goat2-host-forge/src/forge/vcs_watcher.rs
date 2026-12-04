//! OS filesystem watcher helpers and event path classification for [`super::vcs_broadcaster`].
//!
//! Separated from broadcaster coordination so every module stays focused and well under the
//! workspace file-size budget.

#[cfg(target_os = "linux")]
use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::worktree::git::{Git, GitOptions};

use super::git_actions::GitActionError;
use super::vcs_broadcaster::VcsBranchUpdate;

#[cfg(target_os = "linux")]
const MAX_LINUX_DIR_WATCHES: usize = 512;
const QUICK_GIT_TIMEOUT: Duration = Duration::from_secs(5);

const IGNORED_WORKTREE_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".next",
    "dist",
    ".turbo",
    ".cache",
    ".venv",
    "__pycache__",
    ".gradle",
    "DerivedData",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RepoPaths {
    pub(super) worktree_root: PathBuf,
    pub(super) git_dir: PathBuf,
    pub(super) git_common_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WatchEventClass {
    Ignore = 0,
    RemoteRef = 1,
    Local = 2,
}

pub(super) struct WatcherBundle {
    pub(super) watcher: RecommendedWatcher,
    #[cfg(target_os = "linux")]
    pub(super) watched_dirs: HashSet<PathBuf>,
    pub(super) watching_repo: bool,
    pub(super) watching_refs_heads: bool,
    pub(super) watching_refs_remotes: bool,
    pub(super) watching_reftable: bool,
}

pub(super) fn drop_watcher_async(slot: Arc<Mutex<Option<WatcherBundle>>>) {
    let bundle = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(bundle) = bundle {
        // Drop off the async runtime thread so macOS FSEvents teardown never stalls Tokio workers.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || drop(bundle));
        } else {
            drop(bundle);
        }
    }
}

pub(super) async fn resolve_repo_paths(git: &Git, canonical_cwd: &Path) -> Option<RepoPaths> {
    let out = git
        .run(
            "vcs_broadcaster.rev_parse",
            canonical_cwd,
            &[
                "rev-parse",
                "--git-dir",
                "--git-common-dir",
                "--show-toplevel",
            ],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_GIT_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    let mut lines = out.stdout.lines();
    let git_dir_raw = lines.next()?.trim_end_matches(['\r', '\n']);
    let common_raw = lines.next()?.trim_end_matches(['\r', '\n']);
    let toplevel_raw = lines.next()?.trim_end_matches(['\r', '\n']);
    if git_dir_raw.is_empty() || common_raw.is_empty() || toplevel_raw.is_empty() {
        return None;
    }
    let resolve = |raw: &str| {
        let path = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            canonical_cwd.join(raw)
        };
        std::fs::canonicalize(&path).unwrap_or(path)
    };
    Some(RepoPaths {
        git_dir: resolve(git_dir_raw),
        git_common_dir: resolve(common_raw),
        worktree_root: resolve(toplevel_raw),
    })
}

/// Read the checked-out branch name and repo flag cleanly across normal branches, unborn branches,
/// detached HEAD, and non-repo directories.
pub async fn read_current_branch(git: &Git, cwd: &Path) -> Result<VcsBranchUpdate, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Err(GitActionError::Unavailable(
            "Workspace folder is unavailable.".to_owned(),
        ));
    }
    let sym = git
        .run(
            "vcs_broadcaster.head_symbolic",
            cwd,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_GIT_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| GitActionError::GitFailed(e.detail))?;
    if sym.success() {
        let name = sym.stdout.trim();
        if !name.is_empty() {
            return Ok(VcsBranchUpdate {
                ref_name: Some(name.to_owned()),
                is_repo: true,
            });
        }
    }
    let inside = git
        .run(
            "vcs_broadcaster.is_worktree",
            cwd,
            &["rev-parse", "--is-inside-work-tree"],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_GIT_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| GitActionError::GitFailed(e.detail))?;
    if inside.success() && inside.stdout.trim() == "true" {
        return Ok(VcsBranchUpdate {
            ref_name: None,
            is_repo: true,
        });
    }
    Ok(VcsBranchUpdate {
        ref_name: None,
        is_repo: false,
    })
}

pub(super) fn is_ignored_worktree_component(name: &str) -> bool {
    IGNORED_WORKTREE_DIRS.contains(&name)
}

fn classify_git_rel_path(rel: &Path, kind: &EventKind) -> WatchEventClass {
    let mut comps = rel.components();
    let Some(Component::Normal(first)) = comps.next() else {
        return WatchEventClass::Ignore;
    };
    let Some(first_str) = first.to_str() else {
        return WatchEventClass::Ignore;
    };
    match first_str {
        // Never wake on objects (including `tmp_objdir-goat-*`), reflogs, hooks, or info.
        "objects" | "logs" | "hooks" | "info" | "modules" | "FETCH_HEAD" | "COMMIT_EDITMSG" => {
            WatchEventClass::Ignore
        }
        "refs" => {
            let Some(Component::Normal(second)) = comps.next() else {
                return WatchEventClass::Ignore;
            };
            let is_lock_write = rel
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".lock"))
                && !matches!(
                    kind,
                    EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
                );
            if is_lock_write {
                return WatchEventClass::Ignore;
            }
            match second.to_str() {
                Some("remotes") => WatchEventClass::RemoteRef,
                Some("heads" | "tags" | "stash") => WatchEventClass::Local,
                _ => WatchEventClass::Ignore,
            }
        }
        "reftable" | "rebase-merge" | "rebase-apply" => {
            let is_lock_write = rel
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".lock"))
                && !matches!(
                    kind,
                    EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
                );
            if is_lock_write {
                WatchEventClass::Ignore
            } else {
                WatchEventClass::Local
            }
        }
        "HEAD" | "index" | "MERGE_HEAD" | "REBASE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD"
        | "ORIG_HEAD" | "shallow" | "config" => WatchEventClass::Local,
        "HEAD.lock" | "index.lock" => {
            if matches!(
                kind,
                EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
            ) {
                WatchEventClass::Local
            } else {
                WatchEventClass::Ignore
            }
        }
        "packed-refs" => WatchEventClass::RemoteRef,
        "packed-refs.lock" => {
            if matches!(
                kind,
                EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
            ) {
                WatchEventClass::RemoteRef
            } else {
                WatchEventClass::Ignore
            }
        }
        _ => WatchEventClass::Ignore,
    }
}

pub(super) fn classify_status_event(
    event: &Event,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
) -> WatchEventClass {
    use notify::event::{Flag, ModifyKind};
    if event.flag() == Some(Flag::Rescan) {
        return WatchEventClass::Local;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return WatchEventClass::Ignore;
    }
    let metadata_only = matches!(event.kind, EventKind::Modify(ModifyKind::Metadata(_)));

    let mut best = WatchEventClass::Ignore;
    for path in &event.paths {
        let class = match repo {
            Some(repo) => {
                if let Ok(rel) = path.strip_prefix(&repo.git_dir) {
                    if metadata_only {
                        WatchEventClass::Ignore
                    } else {
                        classify_git_rel_path(rel, &event.kind)
                    }
                } else if let Ok(rel) = path.strip_prefix(&repo.git_common_dir) {
                    if metadata_only {
                        WatchEventClass::Ignore
                    } else {
                        classify_git_rel_path(rel, &event.kind)
                    }
                } else if let Ok(rel) = path.strip_prefix(&repo.worktree_root) {
                    let ignored = rel.as_os_str().is_empty()
                        || rel.components().any(|c| {
                            matches!(c, Component::Normal(s) if s.to_str().is_some_and(is_ignored_worktree_component))
                        })
                        || (metadata_only && path.file_name().is_none_or(|n| n != ".gitignore"));
                    if ignored {
                        WatchEventClass::Ignore
                    } else {
                        WatchEventClass::Local
                    }
                } else {
                    WatchEventClass::Ignore
                }
            }
            None => {
                if path.starts_with(canonical_cwd) && !metadata_only {
                    WatchEventClass::Local
                } else {
                    WatchEventClass::Ignore
                }
            }
        };
        if class > best {
            best = class;
        }
    }
    best
}

pub(super) fn classify_branch_event(
    event: &Event,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
) -> bool {
    use notify::event::{Flag, ModifyKind};
    if event.flag() == Some(Flag::Rescan) {
        return true;
    }
    if matches!(
        event.kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))
    ) {
        return false;
    }
    for path in &event.paths {
        match repo {
            Some(repo) => {
                if let Ok(rel) = path.strip_prefix(&repo.git_dir) {
                    let first = rel.components().next().and_then(|c| match c {
                        Component::Normal(s) => s.to_str(),
                        _ => None,
                    });
                    match first {
                        Some("HEAD" | "reftable") => return true,
                        Some("HEAD.lock")
                            if matches!(
                                event.kind,
                                EventKind::Modify(ModifyKind::Name(_)) | EventKind::Remove(_)
                            ) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                } else if let Ok(rel) = path.strip_prefix(&repo.git_common_dir)
                    && matches!(
                        rel.components().next(),
                        Some(Component::Normal(s)) if s == "reftable"
                    )
                {
                    return true;
                }
            }
            None => {
                if path.starts_with(canonical_cwd) && path.file_name().is_some_and(|n| n == ".git")
                {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn watch_git_metadata(bundle: &mut WatcherBundle, repo: &RepoPaths) {
    let _ = bundle
        .watcher
        .watch(&repo.git_dir, RecursiveMode::NonRecursive);
    if repo.git_common_dir != repo.git_dir {
        let _ = bundle
            .watcher
            .watch(&repo.git_common_dir, RecursiveMode::NonRecursive);
    }
    let refs_dir = repo.git_common_dir.join("refs");
    if refs_dir.is_dir() {
        let _ = bundle.watcher.watch(&refs_dir, RecursiveMode::NonRecursive);
    }
    let refs_heads = refs_dir.join("heads");
    if refs_heads.is_dir()
        && !bundle.watching_refs_heads
        && bundle
            .watcher
            .watch(&refs_heads, RecursiveMode::Recursive)
            .is_ok()
    {
        bundle.watching_refs_heads = true;
    }
    let refs_remotes = refs_dir.join("remotes");
    if refs_remotes.is_dir()
        && !bundle.watching_refs_remotes
        && bundle
            .watcher
            .watch(&refs_remotes, RecursiveMode::Recursive)
            .is_ok()
    {
        bundle.watching_refs_remotes = true;
    }
    let reftable = repo.git_common_dir.join("reftable");
    if reftable.is_dir()
        && !bundle.watching_reftable
        && bundle
            .watcher
            .watch(&reftable, RecursiveMode::NonRecursive)
            .is_ok()
    {
        bundle.watching_reftable = true;
    }
}

#[cfg(target_os = "linux")]
pub(super) fn watch_linux_worktree_dirs(bundle: &mut WatcherBundle, start_dir: &Path) {
    let mut queue = VecDeque::new();
    queue.push_back(start_dir.to_path_buf());
    while let Some(dir) = queue.pop_front() {
        if bundle.watched_dirs.len() >= MAX_LINUX_DIR_WATCHES {
            break;
        }
        if bundle.watched_dirs.contains(&dir) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&dir) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        if bundle
            .watcher
            .watch(&dir, RecursiveMode::NonRecursive)
            .is_ok()
        {
            bundle.watched_dirs.insert(dir.clone());
        } else {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_str().is_some_and(is_ignored_worktree_component) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Never follow symlinks when walking worktree directories.
            if ft.is_dir() && !ft.is_symlink() {
                queue.push_back(entry.path());
            }
        }
    }
}

pub(super) fn install_status_watches(
    bundle: &mut WatcherBundle,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
) {
    match repo {
        Some(repo) => {
            watch_git_metadata(bundle, repo);
            #[cfg(any(target_os = "macos", windows))]
            {
                let _ = bundle
                    .watcher
                    .watch(&repo.worktree_root, RecursiveMode::Recursive);
            }
            #[cfg(target_os = "linux")]
            {
                watch_linux_worktree_dirs(bundle, &repo.worktree_root);
            }
            #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
            {
                let _ = bundle
                    .watcher
                    .watch(&repo.worktree_root, RecursiveMode::Recursive);
            }
            bundle.watching_repo = true;
        }
        None => {
            let _ = bundle
                .watcher
                .watch(canonical_cwd, RecursiveMode::NonRecursive);
            bundle.watching_repo = false;
        }
    }
}

pub(super) fn install_branch_watches(
    bundle: &mut WatcherBundle,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
) {
    match repo {
        Some(repo) => {
            let _ = bundle
                .watcher
                .watch(&repo.git_dir, RecursiveMode::NonRecursive);
            let reftable = repo.git_common_dir.join("reftable");
            if reftable.is_dir()
                && !bundle.watching_reftable
                && bundle
                    .watcher
                    .watch(&reftable, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                bundle.watching_reftable = true;
            }
            bundle.watching_repo = true;
        }
        None => {
            let _ = bundle
                .watcher
                .watch(canonical_cwd, RecursiveMode::NonRecursive);
            bundle.watching_repo = false;
        }
    }
}
