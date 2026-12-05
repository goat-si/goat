//! OS filesystem watcher helpers and event path classification for [`super::vcs_broadcaster`].
//!
//! Separated from broadcaster coordination and noisy-directory policy so every module stays
//! focused and well under the workspace file-size budget.

#[cfg(target_os = "linux")]
use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::worktree::git::{Git, GitOptions};

use super::git_actions::GitActionError;
use super::vcs_broadcaster::VcsBranchUpdate;
use super::vcs_noisy_policy::{NoisyDirMap, first_noisy_dir_prefix, policy_allows_worktree_path};
#[cfg(target_os = "linux")]
use super::vcs_noisy_policy::{NoisyDirPolicy, is_candidate_noisy_dir_name};

pub(super) const DEFAULT_MAX_LINUX_DIR_WATCHES: usize = 512;
const QUICK_GIT_TIMEOUT: Duration = Duration::from_secs(5);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WatchEventDecision {
    pub(super) class: WatchEventClass,
    pub(super) unknown_noisy: Vec<(PathBuf, PathBuf)>,
    pub(super) invalidate_noisy_cache: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct WatchInstallHealth {
    pub(super) degraded: bool,
    pub(super) linux_cap_hit: bool,
}

pub(super) struct WatcherBundle {
    pub(super) watcher: RecommendedWatcher,
    #[cfg(target_os = "linux")]
    pub(super) watched_dirs: HashSet<PathBuf>,
    #[cfg(target_os = "linux")]
    pub(super) linux_cap_hit: bool,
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

fn classify_git_rel_path(rel: &Path, kind: &EventKind) -> (WatchEventClass, bool) {
    let mut comps = rel.components();
    let Some(Component::Normal(first)) = comps.next() else {
        return (WatchEventClass::Ignore, false);
    };
    let Some(first_str) = first.to_str() else {
        return (WatchEventClass::Ignore, false);
    };
    match first_str {
        "info" => {
            let is_exclude = matches!(
                comps.next(),
                Some(Component::Normal(s)) if s == "exclude"
            );
            if is_exclude {
                (WatchEventClass::Local, true)
            } else {
                (WatchEventClass::Ignore, false)
            }
        }
        // Never wake on objects (including `tmp_objdir-goat-*`), reflogs, hooks, or modules.
        "objects" | "logs" | "hooks" | "modules" | "FETCH_HEAD" | "COMMIT_EDITMSG" => {
            (WatchEventClass::Ignore, false)
        }
        "refs" => {
            let Some(Component::Normal(second)) = comps.next() else {
                return (WatchEventClass::Ignore, false);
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
                return (WatchEventClass::Ignore, false);
            }
            match second.to_str() {
                Some("remotes") => (WatchEventClass::RemoteRef, false),
                Some("heads" | "tags" | "stash") => (WatchEventClass::Local, false),
                _ => (WatchEventClass::Ignore, false),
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
                (WatchEventClass::Ignore, false)
            } else {
                (WatchEventClass::Local, false)
            }
        }
        "HEAD" | "index" => (WatchEventClass::Local, true),
        "MERGE_HEAD" | "REBASE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "ORIG_HEAD"
        | "shallow" | "config" => (WatchEventClass::Local, false),
        "HEAD.lock" | "index.lock" => {
            if matches!(
                kind,
                EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
            ) {
                (WatchEventClass::Local, true)
            } else {
                (WatchEventClass::Ignore, false)
            }
        }
        "packed-refs" => (WatchEventClass::RemoteRef, false),
        "packed-refs.lock" => {
            if matches!(
                kind,
                EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
            ) {
                (WatchEventClass::RemoteRef, false)
            } else {
                (WatchEventClass::Ignore, false)
            }
        }
        _ => (WatchEventClass::Ignore, false),
    }
}

pub(super) fn classify_status_event(
    event: &Event,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
    noisy_policies: &NoisyDirMap,
) -> WatchEventDecision {
    use notify::event::{Flag, ModifyKind};
    if event.flag() == Some(Flag::Rescan) {
        return WatchEventDecision {
            class: WatchEventClass::Local,
            unknown_noisy: Vec::new(),
            invalidate_noisy_cache: true,
        };
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return WatchEventDecision {
            class: WatchEventClass::Ignore,
            unknown_noisy: Vec::new(),
            invalidate_noisy_cache: false,
        };
    }
    let metadata_only = matches!(event.kind, EventKind::Modify(ModifyKind::Metadata(_)));

    let mut best = WatchEventClass::Ignore;
    let mut unknown_noisy = Vec::new();
    let mut invalidate_noisy_cache = false;

    for path in &event.paths {
        let class = match repo {
            Some(repo) => {
                if let Ok(rel) = path.strip_prefix(&repo.git_dir) {
                    if metadata_only {
                        WatchEventClass::Ignore
                    } else {
                        let (c, inv) = classify_git_rel_path(rel, &event.kind);
                        invalidate_noisy_cache |= inv;
                        c
                    }
                } else if let Ok(rel) = path.strip_prefix(&repo.git_common_dir) {
                    if metadata_only {
                        WatchEventClass::Ignore
                    } else {
                        let (c, inv) = classify_git_rel_path(rel, &event.kind);
                        invalidate_noisy_cache |= inv;
                        c
                    }
                } else if let Ok(rel) = path.strip_prefix(&repo.worktree_root) {
                    let has_git_component = rel
                        .components()
                        .any(|c| matches!(c, Component::Normal(s) if s == ".git"));
                    let is_gitignore = path.file_name().is_some_and(|n| n == ".gitignore");
                    if is_gitignore && !metadata_only {
                        invalidate_noisy_cache = true;
                    }
                    if rel.as_os_str().is_empty()
                        || has_git_component
                        || (metadata_only && !is_gitignore)
                    {
                        WatchEventClass::Ignore
                    } else if let Some(prefix) = first_noisy_dir_prefix(rel) {
                        match noisy_policies.get(&prefix) {
                            Some(policy) => {
                                if policy_allows_worktree_path(policy, rel, &event.kind) {
                                    WatchEventClass::Local
                                } else {
                                    WatchEventClass::Ignore
                                }
                            }
                            None => {
                                unknown_noisy.push((prefix, rel.to_path_buf()));
                                WatchEventClass::Ignore
                            }
                        }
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

    WatchEventDecision {
        class: best,
        unknown_noisy,
        invalidate_noisy_cache,
    }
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

/// Install watches on `.git` metadata directories in one batched watcher commit so macOS FSEvents
/// does not stop and restart its stream per directory. Returns `true` if any watch failed.
pub(super) fn watch_git_metadata(bundle: &mut WatcherBundle, repo: &RepoPaths) -> bool {
    let mut degraded = false;
    let mut paths = bundle.watcher.paths_mut();
    if paths
        .add(&repo.git_dir, RecursiveMode::NonRecursive)
        .is_err()
    {
        degraded = true;
    }
    if repo.git_common_dir != repo.git_dir
        && paths
            .add(&repo.git_common_dir, RecursiveMode::NonRecursive)
            .is_err()
    {
        degraded = true;
    }
    let refs_dir = repo.git_common_dir.join("refs");
    if refs_dir.is_dir() && paths.add(&refs_dir, RecursiveMode::NonRecursive).is_err() {
        degraded = true;
    }
    let refs_heads = refs_dir.join("heads");
    let mut watched_heads = false;
    if refs_heads.is_dir() && !bundle.watching_refs_heads {
        if paths.add(&refs_heads, RecursiveMode::Recursive).is_ok() {
            watched_heads = true;
        } else {
            degraded = true;
        }
    }
    let refs_remotes = refs_dir.join("remotes");
    let mut watched_remotes = false;
    if refs_remotes.is_dir() && !bundle.watching_refs_remotes {
        if paths.add(&refs_remotes, RecursiveMode::Recursive).is_ok() {
            watched_remotes = true;
        } else {
            degraded = true;
        }
    }
    let reftable = repo.git_common_dir.join("reftable");
    let mut watched_reftable = false;
    if reftable.is_dir() && !bundle.watching_reftable {
        if paths.add(&reftable, RecursiveMode::NonRecursive).is_ok() {
            watched_reftable = true;
        } else {
            degraded = true;
        }
    }
    if paths.commit().is_ok() {
        bundle.watching_refs_heads |= watched_heads;
        bundle.watching_refs_remotes |= watched_remotes;
        bundle.watching_reftable |= watched_reftable;
    } else {
        degraded = true;
    }
    degraded
}

/// Returns `true` only when a repository's metadata watches can actually be upgraded (avoiding
/// repeated watcher restarts when e.g. `.git/refs/remotes` does not yet exist on disk).
pub(super) fn status_watches_need_upgrade(
    bundle: &WatcherBundle,
    repo: Option<&RepoPaths>,
    has_primary_remote: bool,
) -> bool {
    if !bundle.watching_repo {
        return true;
    }
    let Some(repo) = repo else {
        return true;
    };
    let refs_dir = repo.git_common_dir.join("refs");
    let heads_upgrade = !bundle.watching_refs_heads && refs_dir.join("heads").is_dir();
    let remotes_upgrade =
        has_primary_remote && !bundle.watching_refs_remotes && refs_dir.join("remotes").is_dir();
    let reftable_upgrade =
        !bundle.watching_reftable && repo.git_common_dir.join("reftable").is_dir();
    heads_upgrade || remotes_upgrade || reftable_upgrade
}

#[cfg(target_os = "linux")]
pub(super) fn prune_missing_linux_watches(bundle: &mut WatcherBundle) -> usize {
    let stale: Vec<PathBuf> = bundle
        .watched_dirs
        .iter()
        .filter(|dir| !dir.is_dir())
        .cloned()
        .collect();
    for dir in &stale {
        let _ = bundle.watcher.unwatch(dir);
        bundle.watched_dirs.remove(dir);
    }
    stale.len()
}

#[cfg(target_os = "linux")]
pub(super) fn remove_linux_watches_under(bundle: &mut WatcherBundle, removed: &Path) -> usize {
    let matching: Vec<PathBuf> = bundle
        .watched_dirs
        .iter()
        .filter(|dir| *dir == removed || dir.starts_with(removed) || !dir.is_dir())
        .cloned()
        .collect();
    for dir in &matching {
        let _ = bundle.watcher.unwatch(dir);
        bundle.watched_dirs.remove(dir);
    }
    matching.len()
}

#[cfg(target_os = "linux")]
pub(super) fn watch_linux_tracked_ancestors(
    bundle: &mut WatcherBundle,
    worktree_root: &Path,
    tracked_files: &HashSet<PathBuf>,
    max_dir_watches: usize,
) -> WatchInstallHealth {
    let mut health = WatchInstallHealth::default();
    let mut dirs_to_watch = HashSet::new();
    for rel_file in tracked_files {
        let mut cur = rel_file.parent();
        while let Some(parent) = cur {
            if parent.as_os_str().is_empty() {
                break;
            }
            dirs_to_watch.insert(worktree_root.join(parent));
            cur = parent.parent();
        }
    }
    for dir in dirs_to_watch {
        if bundle.watched_dirs.contains(&dir) {
            continue;
        }
        if bundle.watched_dirs.len() >= max_dir_watches {
            prune_missing_linux_watches(bundle);
        }
        if bundle.watched_dirs.len() >= max_dir_watches {
            bundle.linux_cap_hit = true;
            health.degraded = true;
            health.linux_cap_hit = true;
            break;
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
            bundle.watched_dirs.insert(dir);
        } else {
            health.degraded = true;
        }
    }
    health
}

#[cfg(target_os = "linux")]
pub(super) fn watch_linux_worktree_dirs(
    bundle: &mut WatcherBundle,
    worktree_root: &Path,
    start_dir: &Path,
    noisy_policies: &NoisyDirMap,
    max_dir_watches: usize,
) -> WatchInstallHealth {
    let mut health = WatchInstallHealth::default();
    let mut queue = VecDeque::new();
    queue.push_back(start_dir.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        let already_watched = bundle.watched_dirs.contains(&dir);
        if !already_watched {
            if bundle.watched_dirs.len() >= max_dir_watches {
                prune_missing_linux_watches(bundle);
            }
            if bundle.watched_dirs.len() >= max_dir_watches {
                bundle.linux_cap_hit = true;
                health.degraded = true;
                health.linux_cap_hit = true;
                break;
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
                health.degraded = true;
                continue;
            }
        }

        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str == ".git" {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Never follow symlinks when walking worktree directories.
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let child_path = entry.path();
            if is_candidate_noisy_dir_name(name_str)
                && let Ok(rel) = child_path.strip_prefix(worktree_root)
            {
                match noisy_policies.get(rel) {
                    Some(NoisyDirPolicy::IgnoreAll) => continue,
                    Some(NoisyDirPolicy::TrackedOnly { tracked_files, .. }) => {
                        let sub = watch_linux_tracked_ancestors(
                            bundle,
                            worktree_root,
                            tracked_files,
                            max_dir_watches,
                        );
                        health.degraded |= sub.degraded;
                        health.linux_cap_hit |= sub.linux_cap_hit;
                        continue;
                    }
                    Some(NoisyDirPolicy::WatchAll) | None => {}
                }
            }
            queue.push_back(child_path);
        }
    }
    health
}

pub(super) fn install_status_watches(
    bundle: &mut WatcherBundle,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
    #[allow(unused_variables)] noisy_policies: &NoisyDirMap,
    #[allow(unused_variables)] max_linux_dir_watches: usize,
) -> WatchInstallHealth {
    let mut health = WatchInstallHealth::default();
    match repo {
        Some(repo) => {
            #[cfg(not(target_os = "linux"))]
            {
                // Batch all recursive worktree + external `.git` paths into one commit so macOS
                // FSEvents starts a single stream (and never restarts redundantly when `.git`
                // already lives inside `worktree_root`).
                let mut paths = bundle.watcher.paths_mut();
                let worktree_ok = paths
                    .add(&repo.worktree_root, RecursiveMode::Recursive)
                    .is_ok();
                if !worktree_ok {
                    health.degraded = true;
                }
                let git_dir_covered = worktree_ok && repo.git_dir.starts_with(&repo.worktree_root);
                let common_dir_covered =
                    worktree_ok && repo.git_common_dir.starts_with(&repo.worktree_root);
                if !git_dir_covered
                    && paths
                        .add(&repo.git_dir, RecursiveMode::NonRecursive)
                        .is_err()
                {
                    health.degraded = true;
                }
                let mut watched_heads = common_dir_covered;
                let mut watched_remotes = common_dir_covered;
                let mut watched_reftable = common_dir_covered;
                if !common_dir_covered {
                    if repo.git_common_dir != repo.git_dir
                        && paths
                            .add(&repo.git_common_dir, RecursiveMode::NonRecursive)
                            .is_err()
                    {
                        health.degraded = true;
                    }
                    let refs_dir = repo.git_common_dir.join("refs");
                    if refs_dir.is_dir()
                        && paths.add(&refs_dir, RecursiveMode::NonRecursive).is_err()
                    {
                        health.degraded = true;
                    }
                    let refs_heads = refs_dir.join("heads");
                    if refs_heads.is_dir() && !bundle.watching_refs_heads {
                        if paths.add(&refs_heads, RecursiveMode::Recursive).is_ok() {
                            watched_heads = true;
                        } else {
                            health.degraded = true;
                        }
                    }
                    let refs_remotes = refs_dir.join("remotes");
                    if refs_remotes.is_dir() && !bundle.watching_refs_remotes {
                        if paths.add(&refs_remotes, RecursiveMode::Recursive).is_ok() {
                            watched_remotes = true;
                        } else {
                            health.degraded = true;
                        }
                    }
                    let reftable = repo.git_common_dir.join("reftable");
                    if reftable.is_dir() && !bundle.watching_reftable {
                        if paths.add(&reftable, RecursiveMode::NonRecursive).is_ok() {
                            watched_reftable = true;
                        } else {
                            health.degraded = true;
                        }
                    }
                }
                if paths.commit().is_ok() {
                    bundle.watching_refs_heads |= watched_heads;
                    bundle.watching_refs_remotes |= watched_remotes;
                    bundle.watching_reftable |= watched_reftable;
                } else {
                    health.degraded = true;
                }
            }
            #[cfg(target_os = "linux")]
            {
                health.degraded |= watch_git_metadata(bundle, repo);
                let sub = watch_linux_worktree_dirs(
                    bundle,
                    &repo.worktree_root,
                    &repo.worktree_root,
                    noisy_policies,
                    max_linux_dir_watches,
                );
                health.degraded |= sub.degraded;
                health.linux_cap_hit |= sub.linux_cap_hit;
            }
            bundle.watching_repo = true;
        }
        None => {
            if bundle
                .watcher
                .watch(canonical_cwd, RecursiveMode::NonRecursive)
                .is_err()
            {
                health.degraded = true;
            }
            bundle.watching_repo = false;
        }
    }
    health
}

/// Install `.git/HEAD` watches for branch subscriptions. Returns `true` if degraded.
pub(super) fn install_branch_watches(
    bundle: &mut WatcherBundle,
    canonical_cwd: &Path,
    repo: Option<&RepoPaths>,
) -> bool {
    let mut degraded = false;
    match repo {
        Some(repo) => {
            if bundle
                .watcher
                .watch(&repo.git_dir, RecursiveMode::NonRecursive)
                .is_err()
            {
                degraded = true;
            }
            let reftable = repo.git_common_dir.join("reftable");
            if reftable.is_dir() && !bundle.watching_reftable {
                if bundle
                    .watcher
                    .watch(&reftable, RecursiveMode::NonRecursive)
                    .is_ok()
                {
                    bundle.watching_reftable = true;
                } else {
                    degraded = true;
                }
            }
            bundle.watching_repo = true;
        }
        None => {
            if bundle
                .watcher
                .watch(canonical_cwd, RecursiveMode::NonRecursive)
                .is_err()
            {
                degraded = true;
            }
            bundle.watching_repo = false;
        }
    }
    degraded
}
