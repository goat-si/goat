//! Git-aware noisy-directory filtering and bounded rotating dirty-file fingerprinting for
//! [`super::vcs_broadcaster`].
//!
//! Common build/cache directory names (`target`, `node_modules`, `dist`, `build`, `.next`, etc.)
//! are only excluded after Git confirms the directory is ignored, so tracked files inside those
//! directories remain live-watched on macOS, Linux, and Windows while ignored build outputs emit
//! zero churn.
//!
//! In degraded fallback-resync mode (Linux >512 dirs or OS watcher failure), every dirty tracked
//! file and every file inside collapsed untracked directories (with zero permanent truncation at
//! 64/128/32) is covered via a bounded 64-file-per-tick rotating bucket digest so edits — even
//! same-line-count edits — never go stale indefinitely while idle polls emit zero churn.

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
const MAX_CHECK_IGNORE_BATCH: usize = 256;
const MAX_LS_FILES_BATCH: usize = 64;
const MAX_FINGERPRINT_BATCH: usize = 64;
pub(super) const DEFAULT_MAX_STAT_BASELINE_BUCKETS: usize = 64; // 4,096 files fast stat-only baseline
const MAX_COLLAPSED_PATHSPEC_ARGS: usize = 64;
const MAX_FINGERPRINT_BYTES_PER_FILE: u64 = 64 * 1024;
const MAX_INITIAL_NOISY_SCAN_DIRS: usize = 512;
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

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

/// Bounded per-bucket fingerprint state with a rotating cursor so every dirty file — including
/// more than 64 dirty tracked files, more than 128 files inside a collapsed untracked directory,
/// and more than 32 collapsed untracked directories — is swept with strictly bounded `O(64)` file
/// reads per tick and `O(N/64)` memory.
#[derive(Debug, Default)]
pub(super) struct DirtyFingerprintCache {
    initialized: bool,
    all_paths_digest: u64,
    total_paths: usize,
    /// Bucket index (`0..num_buckets`) -> full content-hash + metadata digest over its <=64 files.
    content_buckets: HashMap<usize, u64>,
    /// Bucket index -> fast stat-only digest (len + mtime) captured before first content pass.
    stat_buckets: HashMap<usize, u64>,
    next_bucket: usize,
}

#[derive(Debug, Default)]
pub(super) struct DirtyFingerprintBatch {
    pub(super) all_paths_digest: u64,
    pub(super) total_paths: usize,
    pub(super) bucket_idx: usize,
    pub(super) num_buckets: usize,
    pub(super) content_digest: u64,
    pub(super) stat_digest: u64,
    pub(super) extra_stat_buckets: Vec<(usize, u64)>,
}

impl DirtyFingerprintCache {
    pub(super) fn snapshot_for_batch(&self) -> (usize, bool, u64) {
        (self.next_bucket, self.initialized, self.all_paths_digest)
    }

    /// Merge a bounded rotating 64-file bucket digest into cached state.
    /// Returns `true` if any path was added/removed or any file in the visited bucket changed.
    pub(super) fn apply_batch(&mut self, batch: DirtyFingerprintBatch) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.all_paths_digest = batch.all_paths_digest;
            self.total_paths = batch.total_paths;
            self.content_buckets.clear();
            self.stat_buckets.clear();
            if batch.num_buckets > 0 {
                self.content_buckets
                    .insert(batch.bucket_idx, batch.content_digest);
                self.stat_buckets
                    .insert(batch.bucket_idx, batch.stat_digest);
                for (idx, digest) in batch.extra_stat_buckets {
                    self.stat_buckets.insert(idx, digest);
                }
                self.next_bucket = (batch.bucket_idx + 1) % batch.num_buckets;
            } else {
                self.next_bucket = 0;
            }
            return false;
        }

        if batch.total_paths != self.total_paths || batch.all_paths_digest != self.all_paths_digest
        {
            self.total_paths = batch.total_paths;
            self.all_paths_digest = batch.all_paths_digest;
            self.content_buckets.clear();
            self.stat_buckets.clear();
            if batch.num_buckets > 0 {
                self.content_buckets
                    .insert(batch.bucket_idx, batch.content_digest);
                self.stat_buckets
                    .insert(batch.bucket_idx, batch.stat_digest);
                for (idx, digest) in batch.extra_stat_buckets {
                    self.stat_buckets.insert(idx, digest);
                }
                self.next_bucket = (batch.bucket_idx + 1) % batch.num_buckets;
            } else {
                self.next_bucket = 0;
            }
            return true;
        }

        if batch.num_buckets == 0 {
            self.next_bucket = 0;
            return false;
        }

        let changed = if let Some(&prev_content) = self.content_buckets.get(&batch.bucket_idx) {
            prev_content != batch.content_digest
        } else if let Some(&prev_stat) = self.stat_buckets.get(&batch.bucket_idx) {
            prev_stat != batch.stat_digest
        } else {
            // Bucket exceeded the initial/reset stat-baseline cap (> max_stat_baseline_buckets * 64
            // files): we had no pre-edit baseline for it, so emit one conservative invalidation
            // while recording `content_buckets[idx]` rather than silently absorbing an edit.
            true
        };

        self.content_buckets
            .insert(batch.bucket_idx, batch.content_digest);
        self.stat_buckets
            .insert(batch.bucket_idx, batch.stat_digest);
        for (idx, digest) in batch.extra_stat_buckets {
            self.stat_buckets.entry(idx).or_insert(digest);
        }
        self.next_bucket = (batch.bucket_idx + 1) % batch.num_buckets;
        changed
    }
}

fn fnv_write(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(FNV_PRIME);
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

/// Evaluate whether a single candidate noisy directory (`dist`, `target`, `build`,
/// `node_modules`, etc.) is git-ignored, unignored, or git-ignored with specific force-tracked
/// files.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) async fn resolve_noisy_dir_policy(
    git: &Git,
    worktree_root: &Path,
    prefix: &Path,
) -> NoisyDirPolicy {
    let mut policies =
        resolve_noisy_dir_policies_batch(git, worktree_root, &[prefix.to_path_buf()]).await;
    policies.remove(prefix).unwrap_or(NoisyDirPolicy::WatchAll)
}

/// Batch-evaluate candidate noisy directories in `worktree_root` with at most one
/// `git check-ignore -z --no-index --stdin` and one `git ls-files -z -- ...` per chunk instead of
/// spawning two git subprocesses per directory. Any git failure or truncated output fails open to
/// [`NoisyDirPolicy::WatchAll`] so tracked/new files stay visible.
pub(super) async fn resolve_noisy_dir_policies_batch(
    git: &Git,
    worktree_root: &Path,
    prefixes: &[PathBuf],
) -> NoisyDirMap {
    let mut policies = NoisyDirMap::with_capacity(prefixes.len());
    let mut unique: Vec<(PathBuf, String)> = Vec::with_capacity(prefixes.len());
    let mut seen_args: HashSet<String> = HashSet::with_capacity(prefixes.len());

    for prefix in prefixes {
        let git_arg = path_to_git_arg(prefix);
        if git_arg.is_empty() {
            policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            continue;
        }
        if seen_args.insert(git_arg.clone()) {
            unique.push((prefix.clone(), git_arg));
        }
    }

    if unique.is_empty() {
        return policies;
    }

    let mut ignored_entries: Vec<(PathBuf, String)> = Vec::new();
    for chunk in unique.chunks(MAX_CHECK_IGNORE_BATCH) {
        let mut stdin = String::new();
        for (_, arg) in chunk {
            stdin.push_str(arg);
            stdin.push('\0');
        }
        // Use `--no-index` so a `.gitignore`d directory that happens to contain a force-tracked
        // file (`git add -f build/keep.txt`) still tests as ignored; the batched `git ls-files`
        // below then narrows it to `TrackedOnly` instead of falling back to `WatchAll` and waking
        // on ignored build outputs.
        let check = git
            .run(
                "vcs_broadcaster.check_ignore",
                worktree_root,
                &["check-ignore", "-z", "--no-index", "--stdin"],
                GitOptions {
                    allow_non_zero_exit: true,
                    timeout: Some(QUICK_GIT_TIMEOUT),
                    stdin: Some(stdin),
                    ..Default::default()
                },
            )
            .await;

        let Ok(check_out) = check else {
            for (prefix, _) in chunk {
                policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            }
            continue;
        };
        let exit_ok = check_out.exit_code == Some(0) || check_out.exit_code == Some(1);
        if !exit_ok || check_out.stdout_truncated {
            // Any error or truncated output fails open so tracked/new files stay visible.
            for (prefix, _) in chunk {
                policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            }
            continue;
        }

        let ignored_set: HashSet<&str> = if check_out.exit_code == Some(0) {
            check_out
                .stdout
                .split('\0')
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_end_matches('/'))
                .collect()
        } else {
            HashSet::new()
        };

        for (prefix, arg) in chunk {
            if ignored_set.contains(arg.as_str()) {
                ignored_entries.push((prefix.clone(), arg.clone()));
            } else {
                policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            }
        }
    }

    for chunk in ignored_entries.chunks(MAX_LS_FILES_BATCH) {
        let mut args: Vec<&str> = Vec::with_capacity(chunk.len() + 3);
        args.push("ls-files");
        args.push("-z");
        args.push("--");
        for (_, arg) in chunk {
            args.push(arg.as_str());
        }

        let ls = git
            .run(
                "vcs_broadcaster.ls_files_noisy",
                worktree_root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    timeout: Some(QUICK_GIT_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;

        let Ok(ls_out) = ls else {
            for (prefix, _) in chunk {
                policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            }
            continue;
        };
        if !ls_out.success() || ls_out.stdout_truncated {
            for (prefix, _) in chunk {
                policies.insert(prefix.clone(), NoisyDirPolicy::WatchAll);
            }
            continue;
        }

        let mut tracked_by_prefix: Vec<(HashSet<PathBuf>, HashSet<PathBuf>)> =
            vec![(HashSet::new(), HashSet::new()); chunk.len()];
        for entry in ls_out.stdout.split('\0').filter(|s| !s.is_empty()) {
            let rel_path = git_rel_to_pathbuf(entry);
            for (idx, (_, arg)) in chunk.iter().enumerate() {
                if entry == arg.as_str()
                    || entry
                        .strip_prefix(arg.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                {
                    let (files, ancestors) = &mut tracked_by_prefix[idx];
                    let mut cur = rel_path.parent();
                    while let Some(parent) = cur {
                        if parent.as_os_str().is_empty() {
                            break;
                        }
                        ancestors.insert(parent.to_path_buf());
                        cur = parent.parent();
                    }
                    files.insert(rel_path.clone());
                }
            }
        }

        for ((prefix, _), (tracked_files, tracked_ancestors)) in chunk.iter().zip(tracked_by_prefix)
        {
            let policy = if tracked_files.is_empty() {
                NoisyDirPolicy::IgnoreAll
            } else {
                NoisyDirPolicy::TrackedOnly {
                    tracked_files,
                    tracked_ancestors,
                }
            };
            policies.insert(prefix.clone(), policy);
        }
    }

    policies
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

    resolve_noisy_dir_policies_batch(git, worktree_root, &prefixes).await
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
    let mut collapsed_dirs = Vec::new();

    for file in &status.working_tree.files {
        if file.path.ends_with('/') {
            let trimmed = file.path.trim_end_matches('/');
            if !trimmed.is_empty() {
                collapsed_dirs.push(trimmed.to_owned());
            } else {
                paths.push(file.path.clone());
            }
        } else {
            paths.push(file.path.clone());
        }
    }

    if !collapsed_dirs.is_empty() {
        // One git invocation expands every collapsed untracked directory without permanently
        // truncating at 32 directories or 128 files; per-tick I/O stays bounded to 64 files via
        // rotating buckets below.
        let mut args: Vec<&str> = vec!["ls-files", "--others", "--exclude-standard", "-z"];
        if collapsed_dirs.len() <= MAX_COLLAPSED_PATHSPEC_ARGS {
            args.push("--");
            for dir in &collapsed_dirs {
                args.push(dir.as_str());
            }
        }
        let expanded = git
            .run(
                "vcs_broadcaster.expand_untracked",
                worktree_root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    timeout: Some(QUICK_GIT_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;

        let mut added_any = false;
        if let Ok(out) = expanded
            && out.success()
        {
            for rel in out.stdout.split('\0').filter(|s| !s.is_empty()) {
                paths.push(rel.to_owned());
                added_any = true;
            }
        }
        if !added_any {
            for dir in collapsed_dirs {
                paths.push(format!("{dir}/"));
            }
        }
    }

    paths.sort();
    paths.dedup();
    paths
}

/// Compute a bounded rotating 64-file bucket digest over all dirty working-tree files (including
/// expanded collapsed untracked directories).
pub(super) async fn compute_dirty_fingerprint_batch(
    git: &Git,
    worktree_root: Option<PathBuf>,
    status: &GitStatusResult,
    next_bucket: usize,
    initialized: bool,
    prev_paths_digest: u64,
    max_stat_baseline_buckets: usize,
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
        let total_paths = all_paths.len();
        let mut all_paths_digest = FNV_OFFSET_BASIS;
        for rel in &all_paths {
            fnv_write(&mut all_paths_digest, rel.as_bytes());
            fnv_write(&mut all_paths_digest, &[0]);
        }

        let num_buckets = total_paths.div_ceil(MAX_FINGERPRINT_BATCH);
        let paths_reset = !initialized || all_paths_digest != prev_paths_digest;
        let bucket_idx = if paths_reset {
            0
        } else {
            next_bucket % num_buckets
        };

        let start = bucket_idx * MAX_FINGERPRINT_BATCH;
        let end = (start + MAX_FINGERPRINT_BATCH).min(total_paths);
        let (content_digest, stat_digest) = digest_file_slice(&root, &all_paths[start..end], true);

        let mut extra_stat_buckets = Vec::new();
        if paths_reset && num_buckets > 1 {
            let max_extra = num_buckets.min(max_stat_baseline_buckets.max(1));
            for b in 1..max_extra {
                let s = b * MAX_FINGERPRINT_BATCH;
                let e = (s + MAX_FINGERPRINT_BATCH).min(total_paths);
                let (_, b_stat) = digest_file_slice(&root, &all_paths[s..e], false);
                extra_stat_buckets.push((b, b_stat));
            }
        }

        DirtyFingerprintBatch {
            all_paths_digest,
            total_paths,
            bucket_idx,
            num_buckets,
            content_digest,
            stat_digest,
            extra_stat_buckets,
        }
    })
    .await
    .unwrap_or_default()
}

fn digest_file_slice(root: &Path, slice: &[String], with_hash: bool) -> (u64, u64) {
    let mut content_digest = FNV_OFFSET_BASIS;
    let mut stat_digest = FNV_OFFSET_BASIS;

    for rel in slice {
        fnv_write(&mut stat_digest, rel.as_bytes());
        fnv_write(&mut stat_digest, &[0]);
        fnv_write(&mut content_digest, rel.as_bytes());
        fnv_write(&mut content_digest, &[0]);

        let full = root.join(git_rel_to_pathbuf(rel));
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            fnv_write(&mut stat_digest, &[0]);
            fnv_write(&mut content_digest, &[0]);
            continue;
        };
        let len = meta.len();
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());

        fnv_write(&mut stat_digest, &[1]);
        fnv_write(&mut stat_digest, &len.to_le_bytes());
        fnv_write(&mut stat_digest, &mtime_nanos.to_le_bytes());

        fnv_write(&mut content_digest, &[1]);
        fnv_write(&mut content_digest, &len.to_le_bytes());
        fnv_write(&mut content_digest, &mtime_nanos.to_le_bytes());

        if with_hash {
            let mut file_hash = FNV_OFFSET_BASIS;
            if meta.is_file()
                && let Ok(file) = std::fs::File::open(&full)
            {
                let mut buf = [0u8; 4096];
                let mut reader = file.take(MAX_FINGERPRINT_BYTES_PER_FILE);
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    fnv_write(&mut file_hash, &buf[..n]);
                }
            }
            fnv_write(&mut content_digest, &file_hash.to_le_bytes());
        }
    }

    (content_digest, stat_digest)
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

    let refreshed =
        resolve_noisy_dir_policies_batch(git, &repo.worktree_root, &existing_prefixes).await;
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

    let prefixes: Vec<PathBuf> = pending.keys().cloned().collect();
    let mut resolved = resolve_noisy_dir_policies_batch(git, &repo.worktree_root, &prefixes).await;

    for (prefix, rels) in pending {
        let policy = resolved.remove(&prefix).unwrap_or(NoisyDirPolicy::WatchAll);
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
