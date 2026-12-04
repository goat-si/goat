//! Git-aware noisy-directory filtering and bounded rotating dirty-file fingerprinting for
//! [`super::vcs_broadcaster`].
//!
//! Common build/cache directory names (`target`, `node_modules`, `dist`, `build`, `.next`, etc.)
//! are only excluded after Git confirms the directory is ignored, so tracked files inside those
//! directories remain live-watched on macOS, Linux, and Windows while ignored build outputs emit
//! zero churn.
//!
//! In degraded fallback-resync mode (Linux >512 dirs or OS watcher failure), dirty working-tree
//! files — including >64 dirty files and files inside collapsed untracked directories — are
//! covered with bounded per-tick rotating content-hash batches plus per-file state so edits
//! (even same-line-count edits) never go stale indefinitely while idle polls emit zero churn.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use goat2_contracts::GitStatusResult;
use notify::EventKind;

use crate::worktree::git::{Git, GitOptions};

use super::vcs_broadcaster::StatusEntry;
#[cfg(target_os = "linux")]
use super::vcs_watcher::{watch_linux_tracked_ancestors, watch_linux_worktree_dirs};

const QUICK_GIT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_FINGERPRINT_BATCH: usize = 64;
const MAX_STAT_BASELINES: usize = 4096;
const MAX_FINGERPRINT_BYTES_PER_FILE: u64 = 64 * 1024;
const MAX_COLLAPSED_DIRS_TO_EXPAND: usize = 32;
const MAX_UNTRACKED_FILES_PER_DIR: usize = 128;
const MAX_TOTAL_EXPANDED_UNTRACKED: usize = 512;
const MAX_INITIAL_NOISY_SCAN_DIRS: usize = 512;

/// Common build/cache directory names that may hold tens of thousands of untracked generated files.
const CANDIDATE_NOISY_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".next",
    "dist",
    "build",
    ".turbo",
    ".cache",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
    "DerivedData",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoisyDirPolicy {
    /// Directory is git-ignored and has zero tracked files inside.
    IgnoreAll,
    /// Directory is git-ignored, but contains specific force-tracked files.
    TrackedOnly {
        tracked_files: HashSet<PathBuf>,
        tracked_ancestors: HashSet<PathBuf>,
    },
    /// Directory is not git-ignored; treat it as an ordinary worktree directory.
    WatchAll,
}

pub(super) type NoisyDirMap = HashMap<PathBuf, NoisyDirPolicy>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DirtyFileFingerprint {
    pub(super) present: bool,
    pub(super) len: u64,
    pub(super) mtime_nanos: u128,
    pub(super) head_hash: Option<u64>,
}

/// Per-file fingerprint cache with a rotating cursor so every dirty file (even beyond 64 files
/// or inside collapsed untracked directories) is swept with bounded per-tick I/O.
#[derive(Debug, Default)]
pub(super) struct DirtyFingerprintCache {
    initialized: bool,
    known_paths: HashSet<String>,
    entries: HashMap<String, DirtyFileFingerprint>,
    cursor: usize,
}

#[derive(Debug, Default)]
pub(super) struct DirtyFingerprintBatch {
    all_paths: Vec<String>,
    hashed_batch: Vec<(String, DirtyFileFingerprint)>,
    stat_baselines: Vec<(String, DirtyFileFingerprint)>,
    next_cursor: usize,
}

impl DirtyFingerprintCache {
    pub(super) fn snapshot_for_batch(&self) -> (usize, HashSet<String>) {
        (self.cursor, self.entries.keys().cloned().collect())
    }

    /// Merge a bounded rotating fingerprint batch into per-file state.
    /// Returns `true` if any dirty file was added, removed, or modified since the prior state.
    pub(super) fn apply_batch(&mut self, batch: DirtyFingerprintBatch) -> bool {
        if !self.initialized {
            self.known_paths = batch.all_paths.into_iter().collect();
            self.entries.clear();
            for (path, fp) in batch.stat_baselines {
                self.entries.insert(path, fp);
            }
            for (path, fp) in batch.hashed_batch {
                self.entries.insert(path, fp);
            }
            self.cursor = batch.next_cursor;
            self.initialized = true;
            return false;
        }

        let new_set: HashSet<String> = batch.all_paths.into_iter().collect();
        let mut changed = self.known_paths.len() != new_set.len()
            || new_set.iter().any(|p| !self.known_paths.contains(p));
        self.entries.retain(|k, _| new_set.contains(k));
        self.known_paths = new_set;

        for (path, fp) in batch.stat_baselines {
            self.entries.entry(path).or_insert(fp);
        }

        for (path, next_fp) in batch.hashed_batch {
            if let Some(prev) = self.entries.get(&path) {
                let meta_changed = prev.present != next_fp.present
                    || prev.len != next_fp.len
                    || prev.mtime_nanos != next_fp.mtime_nanos;
                let content_changed =
                    prev.head_hash.is_some() && prev.head_hash != next_fp.head_hash;
                if meta_changed || content_changed {
                    changed = true;
                }
            }
            self.entries.insert(path, next_fp);
        }

        self.cursor = batch.next_cursor;
        changed
    }
}

pub(super) fn is_candidate_noisy_dir_name(name: &str) -> bool {
    CANDIDATE_NOISY_DIRS.contains(&name)
}

pub(super) fn first_noisy_dir_prefix(rel: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            prefix.push(seg);
            if seg.to_str().is_some_and(is_candidate_noisy_dir_name) {
                return Some(prefix);
            }
        }
    }
    None
}

fn path_to_git_arg(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn git_rel_to_pathbuf(raw: &str) -> PathBuf {
    raw.split('/').filter(|s| !s.is_empty()).collect()
}

/// Evaluate whether a candidate noisy directory (`dist`, `target`, `build`, `node_modules`, etc.)
/// is git-ignored, unignored, or git-ignored with specific force-tracked files.
pub(super) async fn resolve_noisy_dir_policy(
    git: &Git,
    worktree_root: &Path,
    prefix: &Path,
) -> NoisyDirPolicy {
    let git_arg = path_to_git_arg(prefix);
    if git_arg.is_empty() {
        return NoisyDirPolicy::WatchAll;
    }

    // Use `--no-index` so a `.gitignore`d directory that happens to contain a force-tracked file
    // (`git add -f build/keep.txt`) still tests as ignored; `git ls-files` below then narrows it
    // to `TrackedOnly` instead of falling back to `WatchAll` and waking on ignored build outputs.
    let check = git
        .run(
            "vcs_broadcaster.check_ignore",
            worktree_root,
            &["check-ignore", "-q", "--no-index", "--", &git_arg],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_GIT_TIMEOUT),
                ..Default::default()
            },
        )
        .await;

    let Ok(check_out) = check else {
        return NoisyDirPolicy::WatchAll;
    };
    if !check_out.success() {
        // Exit 1 means not ignored; any other error fails open so tracked/new files stay visible.
        return NoisyDirPolicy::WatchAll;
    }

    let ls = git
        .run(
            "vcs_broadcaster.ls_files_noisy",
            worktree_root,
            &["ls-files", "-z", "--", &git_arg],
            GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(QUICK_GIT_TIMEOUT),
                ..Default::default()
            },
        )
        .await;

    let Ok(ls_out) = ls else {
        return NoisyDirPolicy::WatchAll;
    };
    if !ls_out.success() {
        return NoisyDirPolicy::WatchAll;
    }

    let mut tracked_files = HashSet::new();
    let mut tracked_ancestors = HashSet::new();
    for entry in ls_out.stdout.split('\0').filter(|s| !s.is_empty()) {
        let rel_path = git_rel_to_pathbuf(entry);
        let mut cur = rel_path.parent();
        while let Some(parent) = cur {
            if parent.as_os_str().is_empty() {
                break;
            }
            tracked_ancestors.insert(parent.to_path_buf());
            cur = parent.parent();
        }
        tracked_files.insert(rel_path);
    }

    if tracked_files.is_empty() {
        NoisyDirPolicy::IgnoreAll
    } else {
        NoisyDirPolicy::TrackedOnly {
            tracked_files,
            tracked_ancestors,
        }
    }
}

fn collect_existing_noisy_prefixes_sync(
    worktree_root: &Path,
    max_scan_dirs: usize,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen_dirs = 0usize;
    let mut queue = VecDeque::new();
    queue.push_back(worktree_root.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        if seen_dirs >= max_scan_dirs {
            break;
        }
        seen_dirs += 1;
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
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if is_candidate_noisy_dir_name(name_str) {
                if let Ok(rel) = path.strip_prefix(worktree_root) {
                    found.push(rel.to_path_buf());
                }
            } else {
                queue.push_back(path);
            }
        }
    }
    found
}

/// Pre-populate [`NoisyDirPolicy`] entries for existing candidate build directories before watches
/// are armed, avoiding both false ignores on tracked `dist/`/`build/` dirs and build-noise storms.
pub(super) async fn resolve_initial_noisy_policies(
    git: &Git,
    worktree_root: &Path,
    max_scan_dirs: usize,
) -> NoisyDirMap {
    let root = worktree_root.to_path_buf();
    let scan_limit = max_scan_dirs.clamp(64, MAX_INITIAL_NOISY_SCAN_DIRS);
    let prefixes = tokio::task::spawn_blocking(move || {
        collect_existing_noisy_prefixes_sync(&root, scan_limit)
    })
    .await
    .unwrap_or_default();

    let mut policies = NoisyDirMap::new();
    for prefix in prefixes {
        let policy = resolve_noisy_dir_policy(git, worktree_root, &prefix).await;
        policies.insert(prefix, policy);
    }
    policies
}

pub(super) fn policy_allows_worktree_path(
    policy: &NoisyDirPolicy,
    rel: &Path,
    kind: &EventKind,
) -> bool {
    match policy {
        NoisyDirPolicy::IgnoreAll => false,
        NoisyDirPolicy::WatchAll => true,
        NoisyDirPolicy::TrackedOnly {
            tracked_files,
            tracked_ancestors,
        } => {
            if tracked_files.contains(rel) {
                return true;
            }
            matches!(
                kind,
                EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Remove(_)
            ) && tracked_ancestors.contains(rel)
        }
    }
}

async fn expand_dirty_paths(
    git: &Git,
    worktree_root: &Path,
    status: &GitStatusResult,
) -> Vec<String> {
    let mut paths = Vec::with_capacity(status.working_tree.files.len());
    let mut expanded_dirs = 0usize;
    let mut total_expanded = 0usize;

    for file in &status.working_tree.files {
        if file.path.ends_with('/')
            && expanded_dirs < MAX_COLLAPSED_DIRS_TO_EXPAND
            && total_expanded < MAX_TOTAL_EXPANDED_UNTRACKED
        {
            expanded_dirs += 1;
            let trimmed = file.path.trim_end_matches('/');
            if !trimmed.is_empty()
                && let Ok(out) = git
                    .run(
                        "vcs_broadcaster.expand_untracked",
                        worktree_root,
                        &[
                            "ls-files",
                            "--others",
                            "--exclude-standard",
                            "-z",
                            "--",
                            trimmed,
                        ],
                        GitOptions {
                            allow_non_zero_exit: true,
                            timeout: Some(QUICK_GIT_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                && out.success()
            {
                let remaining = MAX_TOTAL_EXPANDED_UNTRACKED - total_expanded;
                let limit = MAX_UNTRACKED_FILES_PER_DIR.min(remaining);
                let mut added = 0usize;
                for rel in out.stdout.split('\0').filter(|s| !s.is_empty()).take(limit) {
                    paths.push(rel.to_owned());
                    added += 1;
                    total_expanded += 1;
                }
                if added > 0 {
                    continue;
                }
            }
        }
        paths.push(file.path.clone());
    }

    paths.sort();
    paths.dedup();
    paths
}

/// Compute a bounded rotating batch of dirty-file fingerprints (plus fast stat baselines for
/// newly discovered paths beyond the 64-file content-hash batch).
pub(super) async fn compute_dirty_fingerprint_batch(
    git: &Git,
    worktree_root: Option<PathBuf>,
    status: &GitStatusResult,
    cursor: usize,
    existing_keys: HashSet<String>,
) -> DirtyFingerprintBatch {
    if status.working_tree.files.is_empty() {
        return DirtyFingerprintBatch::default();
    }
    let Some(root) = worktree_root else {
        return DirtyFingerprintBatch::default();
    };

    let all_paths = expand_dirty_paths(git, &root, status).await;
    if all_paths.is_empty() {
        return DirtyFingerprintBatch::default();
    }

    tokio::task::spawn_blocking(move || {
        let len = all_paths.len();
        let start = cursor % len;
        let batch_len = len.min(MAX_FINGERPRINT_BATCH);
        let mut batched_indices = HashSet::with_capacity(batch_len);
        let mut hashed_batch = Vec::with_capacity(batch_len);

        for offset in 0..batch_len {
            let idx = (start + offset) % len;
            batched_indices.insert(idx);
            let rel = &all_paths[idx];
            hashed_batch.push((rel.clone(), fingerprint_one_file(&root, rel, true)));
        }

        let mut stat_baselines = Vec::new();
        for (idx, rel) in all_paths.iter().enumerate() {
            if stat_baselines.len() >= MAX_STAT_BASELINES {
                break;
            }
            if batched_indices.contains(&idx) || existing_keys.contains(rel) {
                continue;
            }
            stat_baselines.push((rel.clone(), fingerprint_one_file(&root, rel, false)));
        }

        let next_cursor = (start + batch_len) % len;
        DirtyFingerprintBatch {
            all_paths,
            hashed_batch,
            stat_baselines,
            next_cursor,
        }
    })
    .await
    .unwrap_or_default()
}

fn fingerprint_one_file(root: &Path, rel: &str, with_hash: bool) -> DirtyFileFingerprint {
    let full = root.join(git_rel_to_pathbuf(rel));
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return DirtyFileFingerprint {
            present: false,
            len: 0,
            mtime_nanos: 0,
            head_hash: if with_hash { Some(0) } else { None },
        };
    };
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let head_hash = if with_hash {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        if meta.is_file()
            && let Ok(file) = std::fs::File::open(&full)
        {
            let mut buf = [0u8; 4096];
            let mut reader = file.take(MAX_FINGERPRINT_BYTES_PER_FILE);
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    hash ^= u64::from(b);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        Some(hash)
    } else {
        None
    };
    DirtyFileFingerprint {
        present: true,
        len: meta.len(),
        mtime_nanos,
        head_hash,
    }
}

pub(super) async fn refresh_cached_noisy_policies(entry: &StatusEntry, git: &Git) {
    let Some(repo) = entry
        .repo_paths
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    else {
        return;
    };
    let existing_prefixes: Vec<PathBuf> = entry
        .noisy_dir_policies
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .keys()
        .cloned()
        .collect();

    let mut refreshed = HashMap::with_capacity(existing_prefixes.len());
    for prefix in existing_prefixes {
        let policy = resolve_noisy_dir_policy(git, &repo.worktree_root, &prefix).await;
        refreshed.insert(prefix, policy);
    }
    #[cfg(target_os = "linux")]
    let refreshed_for_linux = refreshed.clone();
    *entry
        .noisy_dir_policies
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = refreshed;

    #[cfg(target_os = "linux")]
    install_linux_noisy_watches(
        entry,
        repo.worktree_root,
        refreshed_for_linux
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        refreshed_for_linux,
    )
    .await;
}

pub(super) async fn resolve_pending_noisy_checks(entry: &StatusEntry, git: &Git) {
    let pending = {
        let mut map = entry
            .pending_noisy_checks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if map.is_empty() {
            return;
        }
        std::mem::take(&mut *map)
    };
    let Some(repo) = entry
        .repo_paths
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    else {
        return;
    };

    let mut matched_any = false;
    #[cfg(target_os = "linux")]
    let mut linux_watch_updates: Vec<(PathBuf, NoisyDirPolicy)> = Vec::new();

    for (prefix, rels) in pending {
        let policy = resolve_noisy_dir_policy(git, &repo.worktree_root, &prefix).await;
        if rels.iter().any(|rel| {
            policy_allows_worktree_path(
                &policy,
                rel,
                &EventKind::Modify(notify::event::ModifyKind::Any),
            )
        }) {
            matched_any = true;
        }
        #[cfg(target_os = "linux")]
        if policy != NoisyDirPolicy::IgnoreAll {
            linux_watch_updates.push((prefix.clone(), policy.clone()));
        }
        entry
            .noisy_dir_policies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(prefix, policy);
    }

    #[cfg(target_os = "linux")]
    if !linux_watch_updates.is_empty() {
        let policies_snapshot = entry
            .noisy_dir_policies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        install_linux_noisy_watches(
            entry,
            repo.worktree_root,
            linux_watch_updates,
            policies_snapshot,
        )
        .await;
    }

    if matched_any {
        entry.pending_local.store(true, Ordering::Release);
    }
}

#[cfg(target_os = "linux")]
async fn install_linux_noisy_watches(
    entry: &StatusEntry,
    worktree_root: PathBuf,
    updates: Vec<(PathBuf, NoisyDirPolicy)>,
    policies_snapshot: NoisyDirMap,
) {
    let watcher_slot = Arc::clone(&entry.watcher);
    let max_dirs = entry.config.max_linux_dir_watches;
    let degraded = tokio::task::spawn_blocking(move || {
        let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
        let Some(bundle) = guard.as_mut() else {
            return false;
        };
        let mut degraded = false;
        for (prefix, policy) in updates {
            match policy {
                NoisyDirPolicy::IgnoreAll => {}
                NoisyDirPolicy::WatchAll => {
                    let start = worktree_root.join(&prefix);
                    let health = watch_linux_worktree_dirs(
                        bundle,
                        &worktree_root,
                        &start,
                        &policies_snapshot,
                        max_dirs,
                    );
                    degraded |= health.degraded;
                }
                NoisyDirPolicy::TrackedOnly { tracked_files, .. } => {
                    let health = watch_linux_tracked_ancestors(
                        bundle,
                        &worktree_root,
                        &tracked_files,
                        max_dirs,
                    );
                    degraded |= health.degraded;
                }
            }
        }
        degraded
    })
    .await
    .unwrap_or(false);
    if degraded {
        entry.fallback_resync_needed.store(true, Ordering::Release);
    }
}
