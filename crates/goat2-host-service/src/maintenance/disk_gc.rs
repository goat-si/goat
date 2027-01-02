//! Policy-driven stale worktree build-artifact and scratch/temp disk GC.
//!
//! Scans explicitly configured worktree and scratch roots for rebuildable build caches
//! (`target/`, `.build`, `app/build`, `.gradle`, `node_modules/.cache`) and disposable scratch
//! entries older than the per-volume effective TTL. Defaults to dry-run reporting; actual removal
//! requires explicit `dry_run: false`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_host_kit::cancel::CancellationToken;
use goat2_host_kit::util::now_rfc3339;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use super::disk_gc_ops::{
    os_is_file_locked, os_is_pid_alive, remove_candidate_quarantined, run_sanitized_git_has_output,
};
use super::disk_gc_safety::{
    canonicalize_active_set, check_candidate_own_name, check_dir_locks_and_pids,
    is_symlink_or_reparse, matches_active_worktree, resolve_relative_non_symlink,
    scan_candidate_tree, sorted_dir_entries, validate_artifact_relative_path, validate_scan_root,
    verify_confined_non_symlink, verify_git_worktree_safe,
};

/// Default staleness TTL before a worktree build cache or scratch entry is eligible (7 days).
pub const DEFAULT_MIN_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Default free-space low watermark triggering accelerated cleanup (40 GiB).
pub const DEFAULT_LOW_DISK_FREE_BYTES: u64 = 40 * 1024 * 1024 * 1024;
/// Default tightened TTL when free space drops below `low_disk_free_bytes` (24 hours).
pub const DEFAULT_LOW_DISK_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Default periodic interval between background disk GC passes (6 hours).
pub const DEFAULT_GC_SCHEDULE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Default initial delay after host startup before the first background GC pass (10 minutes).
pub const DEFAULT_GC_INITIAL_DELAY: Duration = Duration::from_secs(10 * 60);
/// Minimum allowed schedule interval so misconfiguration cannot thrash disk I/O.
pub const MIN_GC_SCHEDULE_INTERVAL: Duration = Duration::from_secs(60);

/// Default rebuildable build-artifact subdirectories inspected inside stale, clean worktrees.
#[must_use]
pub fn default_worktree_artifact_paths() -> Vec<PathBuf> {
    vec![
        PathBuf::from("target"),
        PathBuf::from("apps/mobile-ios/.build"),
        PathBuf::from("apps/mobile-android/app/build"),
        PathBuf::from("apps/mobile-android/.gradle"),
        PathBuf::from("node_modules/.cache"),
    ]
}

/// Classification of a configured scan root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskGcRootKind {
    /// Directory containing git worktrees (either `<root>/<wt>` or `<root>/<project>/<wt>`).
    Worktrees,
    /// Directory containing disposable scratch/temp entries (non-git).
    Scratch,
}

/// One root directory to scan for stale build artifacts or scratch caches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskGcRoot {
    pub path: PathBuf,
    pub kind: DiskGcRootKind,
}

impl DiskGcRoot {
    pub fn worktrees(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            kind: DiskGcRootKind::Worktrees,
        }
    }

    pub fn scratch(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            kind: DiskGcRootKind::Scratch,
        }
    }
}

/// Policy controlling stale worktree/build-artifact disk GC. Defaults to `dry_run: true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskGcPolicy {
    pub dry_run: bool,
    pub min_age: Duration,
    pub low_disk_free_bytes: Option<u64>,
    pub low_disk_min_age: Duration,
    pub only_when_low_disk: bool,
    pub max_entries_per_pass: usize,
    pub max_bytes_per_pass: Option<u64>,
    pub max_scan_depth: usize,
    pub max_scan_entries_per_target: usize,
    pub active_worktrees: BTreeSet<PathBuf>,
    pub artifact_relative_paths: Vec<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
}

impl Default for DiskGcPolicy {
    fn default() -> Self {
        Self {
            dry_run: true,
            min_age: DEFAULT_MIN_AGE,
            low_disk_free_bytes: Some(DEFAULT_LOW_DISK_FREE_BYTES),
            low_disk_min_age: DEFAULT_LOW_DISK_MIN_AGE,
            only_when_low_disk: false,
            max_entries_per_pass: 128,
            max_bytes_per_pass: None,
            max_scan_depth: 16,
            max_scan_entries_per_target: 200_000,
            active_worktrees: BTreeSet::new(),
            artifact_relative_paths: default_worktree_artifact_paths(),
            home_dir: goat2_engine_api::home::host_home(),
            data_dir: None,
        }
    }
}

/// Schedule configuration for [`spawn_disk_gc_loop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskGcScheduleConfig {
    pub initial_delay: Duration,
    pub interval: Duration,
}

impl Default for DiskGcScheduleConfig {
    fn default() -> Self {
        Self {
            initial_delay: DEFAULT_GC_INITIAL_DELAY,
            interval: DEFAULT_GC_SCHEDULE_INTERVAL,
        }
    }
}

/// Outcome recorded for each inspected root, worktree, or artifact candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskGcOutcome {
    Planned,
    Removed,
    SkippedFresh,
    SkippedAboveFreeSpaceThreshold,
    SkippedBudgetExceeded,
    RefusedUnsafeRoot,
    RefusedSymlink,
    RefusedOutsideRoot,
    RefusedActiveWorktree,
    RefusedDirtyWorktree,
    RefusedNotWorktree,
    RefusedLiveLock,
    RefusedLivePid,
    RefusedProtectedContent,
    RefusedScanLimitExceeded,
    Failed,
}

impl DiskGcOutcome {
    pub fn is_skipped(self) -> bool {
        matches!(
            self,
            Self::SkippedFresh | Self::SkippedAboveFreeSpaceThreshold | Self::SkippedBudgetExceeded
        )
    }

    pub fn is_refused(self) -> bool {
        matches!(
            self,
            Self::RefusedUnsafeRoot
                | Self::RefusedSymlink
                | Self::RefusedOutsideRoot
                | Self::RefusedActiveWorktree
                | Self::RefusedDirtyWorktree
                | Self::RefusedNotWorktree
                | Self::RefusedLiveLock
                | Self::RefusedLivePid
                | Self::RefusedProtectedContent
                | Self::RefusedScanLimitExceeded
        )
    }
}

/// Audit record for one inspected root, worktree, or build-artifact candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskGcEntry {
    pub root_kind: DiskGcRootKind,
    pub path: String,
    pub outcome: DiskGcOutcome,
    pub reason: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
}

/// Structured report returned by [`run_disk_gc`] and [`run_disk_gc_with_env`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskGcReport {
    pub scanned_at: String,
    pub dry_run: bool,
    pub low_disk_triggered: bool,
    pub effective_min_age_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes_after: Option<u64>,
    pub scanned_roots: usize,
    pub scanned_worktrees: usize,
    pub reclaimable_bytes: u64,
    pub reclaimed_bytes: u64,
    pub removed_entries: usize,
    pub skipped_entries: usize,
    pub refused_entries: usize,
    pub entries: Vec<DiskGcEntry>,
}

/// Injectable environment seam for deterministic testing of clock, disk free space, git status,
/// git tracked-file checks, live worktree activity, cancellation, PID liveness, and OS file locks.
pub trait DiskGcEnv {
    fn now(&self) -> SystemTime;
    fn free_bytes(&self, path: &Path) -> Option<u64>;
    fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String>;
    fn has_git_tracked_files(&self, worktree: &Path, relative_path: &Path) -> Result<bool, String>;
    fn is_pid_alive(&self, pid: u32) -> bool;
    fn is_file_locked(&self, path: &Path) -> bool;
    fn is_worktree_active(&self, _worktree: &Path) -> bool {
        false
    }
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// Production host environment backed by OS clocks, `goat2_fleet::probe::read_disk`, sanitized
/// bounded `git` probes, and kernel process/lock checks.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDiskGcEnv;

impl DiskGcEnv for SystemDiskGcEnv {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        goat2_fleet::probe::read_disk(path).map(|(available, _total)| available)
    }

    fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String> {
        run_sanitized_git_has_output(
            worktree,
            &["status", "--porcelain=v1", "--untracked-files=normal"],
            &|| false,
        )
    }

    fn has_git_tracked_files(&self, worktree: &Path, relative_path: &Path) -> Result<bool, String> {
        let Some(rel) = relative_path.to_str() else {
            return Err("non-UTF-8 artifact path cannot be verified with git ls-files".to_owned());
        };
        run_sanitized_git_has_output(worktree, &["ls-files", "--", rel], &|| false)
    }

    fn is_pid_alive(&self, pid: u32) -> bool {
        os_is_pid_alive(pid)
    }

    fn is_file_locked(&self, path: &Path) -> bool {
        os_is_file_locked(path)
    }
}

/// Cancellable host environment wrapper used by background loops so shutdown stops in-flight
/// blocking passes and checks live active-worktree state right before quarantine removal.
pub struct LiveDiskGcEnv {
    cancel: CancellationToken,
    is_active: std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>,
}

impl LiveDiskGcEnv {
    pub fn new(
        cancel: CancellationToken,
        is_active: std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    ) -> Self {
        Self { cancel, is_active }
    }
}

impl DiskGcEnv for LiveDiskGcEnv {
    fn now(&self) -> SystemTime {
        SystemDiskGcEnv.now()
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        SystemDiskGcEnv.free_bytes(path)
    }

    fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String> {
        run_sanitized_git_has_output(
            worktree,
            &["status", "--porcelain=v1", "--untracked-files=normal"],
            &|| self.cancel.is_cancelled(),
        )
    }

    fn has_git_tracked_files(&self, worktree: &Path, relative_path: &Path) -> Result<bool, String> {
        let Some(rel) = relative_path.to_str() else {
            return Err("non-UTF-8 artifact path cannot be verified with git ls-files".to_owned());
        };
        run_sanitized_git_has_output(worktree, &["ls-files", "--", rel], &|| {
            self.cancel.is_cancelled()
        })
    }

    fn is_pid_alive(&self, pid: u32) -> bool {
        SystemDiskGcEnv.is_pid_alive(pid)
    }

    fn is_file_locked(&self, path: &Path) -> bool {
        SystemDiskGcEnv.is_file_locked(path)
    }

    fn is_worktree_active(&self, worktree: &Path) -> bool {
        (self.is_active)(worktree)
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Spawn a cancellable background disk GC loop that builds its pass inputs and executes GC on
/// Tokio's blocking pool so store reads, filesystem scans, and git checks never stall workers.
pub fn spawn_disk_gc_loop<B, A, R>(
    schedule: DiskGcScheduleConfig,
    cancel: CancellationToken,
    build_pass: B,
    is_active: A,
    mut on_report: R,
) -> JoinHandle<()>
where
    B: Fn() -> (Vec<DiskGcRoot>, DiskGcPolicy) + Send + Sync + 'static,
    A: Fn(&Path) -> bool + Send + Sync + 'static,
    R: FnMut(DiskGcReport) + Send + 'static,
{
    let build_pass = std::sync::Arc::new(build_pass);
    let is_active = std::sync::Arc::new(is_active);
    let interval = schedule.interval.max(MIN_GC_SCHEDULE_INTERVAL);
    let first_tick = tokio::time::Instant::now() + schedule.initial_delay;
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(first_tick, interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {
                    let builder = build_pass.clone();
                    let pass_env = LiveDiskGcEnv::new(cancel.clone(), is_active.clone());
                    let pass = tokio::task::spawn_blocking(move || {
                        if pass_env.is_cancelled() {
                            return None;
                        }
                        let (roots, policy) = builder();
                        if roots.is_empty() || pass_env.is_cancelled() {
                            return None;
                        }
                        Some(run_disk_gc_with_env(&roots, &policy, &pass_env))
                    });
                    match pass.await {
                        Ok(Some(report)) => on_report(report),
                        Ok(None) => {}
                        Err(err) => {
                            tracing::warn!(%err, "background disk GC pass failed unexpectedly");
                        }
                    }
                }
            }
        }
    })
}

/// Run a policy-driven worktree/build-artifact disk GC pass using the real host environment.
pub fn run_disk_gc(roots: &[DiskGcRoot], policy: &DiskGcPolicy) -> DiskGcReport {
    run_disk_gc_with_env(roots, policy, &SystemDiskGcEnv)
}

/// Run a policy-driven worktree/build-artifact disk GC pass with an injected [`DiskGcEnv`].
pub fn run_disk_gc_with_env(
    roots: &[DiskGcRoot],
    policy: &DiskGcPolicy,
    env: &dyn DiskGcEnv,
) -> DiskGcReport {
    let now = env.now();
    let active_set = canonicalize_active_set(&policy.active_worktrees);
    let mut validated_roots: Vec<(DiskGcRoot, PathBuf, Option<u64>, bool, Duration)> = Vec::new();
    let mut entries = Vec::new();

    for root in roots {
        if env.is_cancelled() {
            break;
        }
        match validate_scan_root(
            &root.path,
            root.kind,
            policy.home_dir.as_deref(),
            policy.data_dir.as_deref(),
        ) {
            Ok(Some(canon)) => {
                // Evaluate free-space pressure per root volume rather than across unrelated mounts.
                let free = env.free_bytes(&canon);
                let low_disk = match (policy.low_disk_free_bytes, free) {
                    (Some(threshold), Some(avail)) => avail < threshold,
                    _ => false,
                };
                let effective_ttl = if low_disk {
                    policy.min_age.min(policy.low_disk_min_age)
                } else {
                    policy.min_age
                };
                validated_roots.push((root.clone(), canon, free, low_disk, effective_ttl));
            }
            Ok(None) => {}
            Err((outcome, reason)) => {
                entries.push(DiskGcEntry {
                    root_kind: root.kind,
                    path: root.path.display().to_string(),
                    outcome,
                    reason,
                    bytes: 0,
                    age_secs: None,
                });
            }
        }
    }

    let free_bytes_before = validated_roots.iter().filter_map(|r| r.2).min();
    let any_low_disk = validated_roots.iter().any(|r| r.3);
    let min_effective_age = validated_roots
        .iter()
        .map(|r| r.4)
        .min()
        .unwrap_or(policy.min_age);

    let mut ctx = PassContext {
        policy,
        env,
        now,
        active_set,
        scanned_worktrees: 0,
        reclaimable_bytes: 0,
        reclaimed_bytes: 0,
        acted_entries: 0,
        acted_bytes: 0,
        removed_entries: 0,
        entries,
    };

    for (root, canon_root, _free, low_disk, effective_ttl) in &validated_roots {
        if env.is_cancelled() {
            break;
        }
        let vol = VolumeState {
            low_disk: *low_disk,
            effective_min_age: *effective_ttl,
        };
        match root.kind {
            DiskGcRootKind::Worktrees => ctx.scan_worktrees_root(&root.path, canon_root, vol),
            DiskGcRootKind::Scratch => ctx.scan_scratch_root(&root.path, canon_root, vol),
        }
    }

    let free_bytes_after = if !policy.dry_run && ctx.removed_entries > 0 {
        validated_roots
            .iter()
            .filter_map(|(_, canon, _, _, _)| env.free_bytes(canon))
            .min()
    } else {
        free_bytes_before
    };

    let skipped_entries = ctx
        .entries
        .iter()
        .filter(|e| e.outcome.is_skipped())
        .count();
    let refused_entries = ctx
        .entries
        .iter()
        .filter(|e| e.outcome.is_refused())
        .count();

    DiskGcReport {
        scanned_at: now_rfc3339(),
        dry_run: policy.dry_run,
        low_disk_triggered: any_low_disk,
        effective_min_age_secs: min_effective_age.as_secs(),
        free_bytes_before,
        free_bytes_after,
        scanned_roots: validated_roots.len(),
        scanned_worktrees: ctx.scanned_worktrees,
        reclaimable_bytes: ctx.reclaimable_bytes,
        reclaimed_bytes: ctx.reclaimed_bytes,
        removed_entries: ctx.removed_entries,
        skipped_entries,
        refused_entries,
        entries: ctx.entries,
    }
}

#[derive(Clone, Copy)]
struct VolumeState {
    low_disk: bool,
    effective_min_age: Duration,
}

struct PassContext<'a> {
    policy: &'a DiskGcPolicy,
    env: &'a dyn DiskGcEnv,
    now: SystemTime,
    active_set: BTreeSet<PathBuf>,
    scanned_worktrees: usize,
    reclaimable_bytes: u64,
    reclaimed_bytes: u64,
    acted_entries: usize,
    acted_bytes: u64,
    removed_entries: usize,
    entries: Vec<DiskGcEntry>,
}

impl PassContext<'_> {
    fn record(
        &mut self,
        root_kind: DiskGcRootKind,
        path: &Path,
        outcome: DiskGcOutcome,
        reason: impl Into<String>,
        bytes: u64,
        age_secs: Option<u64>,
    ) {
        self.entries.push(DiskGcEntry {
            root_kind,
            path: path.display().to_string(),
            outcome,
            reason: reason.into(),
            bytes,
            age_secs,
        });
    }

    fn scan_worktrees_root(&mut self, raw_root: &Path, canon_root: &Path, vol: VolumeState) {
        let Ok(children) = sorted_dir_entries(canon_root) else {
            return;
        };
        for child in children {
            let Ok(meta) = fs::symlink_metadata(&child) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) {
                self.record(
                    DiskGcRootKind::Worktrees,
                    &child,
                    DiskGcOutcome::RefusedSymlink,
                    "refusing symlink entry under worktrees root",
                    0,
                    None,
                );
                continue;
            }
            if !meta.is_dir() {
                continue;
            }
            if fs::symlink_metadata(child.join(".git")).is_ok() {
                self.process_worktree(raw_root, canon_root, &child, vol);
            } else {
                // Support GOAT's two-level `<worktrees>/<project>/<worktree>` layout.
                let Ok(nested) = sorted_dir_entries(&child) else {
                    continue;
                };
                let mut saw_nested_dir = false;
                for wt in nested {
                    let Ok(wt_meta) = fs::symlink_metadata(&wt) else {
                        continue;
                    };
                    if is_symlink_or_reparse(&wt_meta) {
                        saw_nested_dir = true;
                        self.record(
                            DiskGcRootKind::Worktrees,
                            &wt,
                            DiskGcOutcome::RefusedSymlink,
                            "refusing symlink worktree entry",
                            0,
                            None,
                        );
                        continue;
                    }
                    if wt_meta.is_dir() {
                        saw_nested_dir = true;
                        self.process_worktree(raw_root, canon_root, &wt, vol);
                    }
                }
                if !saw_nested_dir {
                    self.record(
                        DiskGcRootKind::Worktrees,
                        &child,
                        DiskGcOutcome::RefusedNotWorktree,
                        "directory under worktrees root has no .git marker (fail-closed)",
                        0,
                        None,
                    );
                }
            }
        }
    }

    fn process_worktree(
        &mut self,
        raw_root: &Path,
        canon_root: &Path,
        wt_path: &Path,
        vol: VolumeState,
    ) {
        self.scanned_worktrees += 1;
        let canon_wt = match verify_confined_non_symlink(
            raw_root,
            canon_root,
            wt_path,
            self.policy.home_dir.as_deref(),
        ) {
            Ok(p) => p,
            Err((outcome, reason)) => {
                self.record(DiskGcRootKind::Worktrees, wt_path, outcome, reason, 0, None);
                return;
            }
        };

        if matches_active_worktree(&canon_wt, &self.active_set)
            || self.env.is_worktree_active(&canon_wt)
        {
            self.record(
                DiskGcRootKind::Worktrees,
                &canon_wt,
                DiskGcOutcome::RefusedActiveWorktree,
                "worktree is marked active",
                0,
                None,
            );
            return;
        }

        if let Err((outcome, reason)) = verify_git_worktree_safe(&canon_wt, self.env) {
            self.record(
                DiskGcRootKind::Worktrees,
                &canon_wt,
                outcome,
                reason,
                0,
                None,
            );
            return;
        }

        for rel in &self.policy.artifact_relative_paths {
            let parts = match validate_artifact_relative_path(rel) {
                Ok(parts) => parts,
                Err((outcome, reason)) => {
                    self.record(
                        DiskGcRootKind::Worktrees,
                        &canon_wt.join(rel),
                        outcome,
                        reason,
                        0,
                        None,
                    );
                    continue;
                }
            };
            let Some(candidate) = (match resolve_relative_non_symlink(&canon_wt, &parts) {
                Ok(found) => found,
                Err((outcome, reason)) => {
                    self.record(
                        DiskGcRootKind::Worktrees,
                        &canon_wt.join(rel),
                        outcome,
                        reason,
                        0,
                        None,
                    );
                    continue;
                }
            }) else {
                continue;
            };
            match self.env.has_git_tracked_files(&canon_wt, rel) {
                Ok(false) => {}
                Ok(true) => {
                    self.record(
                        DiskGcRootKind::Worktrees,
                        &candidate,
                        DiskGcOutcome::RefusedProtectedContent,
                        "artifact path contains git-tracked files",
                        0,
                        None,
                    );
                    continue;
                }
                Err(err) => {
                    self.record(
                        DiskGcRootKind::Worktrees,
                        &candidate,
                        DiskGcOutcome::RefusedProtectedContent,
                        format!("cannot verify artifact is untracked by git (fail-closed): {err}"),
                        0,
                        None,
                    );
                    continue;
                }
            }
            self.evaluate_and_clean_candidate(
                DiskGcRootKind::Worktrees,
                &canon_wt,
                &canon_wt,
                &candidate,
                Some(rel),
                vol,
            );
        }
    }

    fn scan_scratch_root(&mut self, raw_root: &Path, canon_root: &Path, vol: VolumeState) {
        let Ok(children) = sorted_dir_entries(canon_root) else {
            return;
        };
        for child in children {
            if self.env.is_cancelled() {
                return;
            }
            if matches_active_worktree(&child, &self.active_set)
                || self.env.is_worktree_active(&child)
            {
                self.record(
                    DiskGcRootKind::Scratch,
                    &child,
                    DiskGcOutcome::RefusedActiveWorktree,
                    "scratch entry overlaps an active worktree",
                    0,
                    None,
                );
                continue;
            }
            self.evaluate_and_clean_candidate(
                DiskGcRootKind::Scratch,
                raw_root,
                canon_root,
                &child,
                None,
                vol,
            );
        }
    }

    fn evaluate_and_clean_candidate(
        &mut self,
        root_kind: DiskGcRootKind,
        raw_root: &Path,
        canon_root: &Path,
        candidate: &Path,
        worktree_rel: Option<&Path>,
        vol: VolumeState,
    ) {
        let canon_candidate = match verify_confined_non_symlink(
            raw_root,
            canon_root,
            candidate,
            self.policy.home_dir.as_deref(),
        ) {
            Ok(p) => p,
            Err((outcome, reason)) => {
                self.record(root_kind, candidate, outcome, reason, 0, None);
                return;
            }
        };

        if let Err((outcome, reason)) = check_candidate_own_name(&canon_candidate, self.env) {
            self.record(root_kind, &canon_candidate, outcome, reason, 0, None);
            return;
        }

        if let Err((outcome, reason)) = check_dir_locks_and_pids(&canon_candidate, self.env) {
            self.record(root_kind, &canon_candidate, outcome, reason, 0, None);
            return;
        }

        let scan = match scan_candidate_tree(
            &canon_candidate,
            &canon_candidate,
            self.policy.max_scan_depth,
            self.policy.max_scan_entries_per_target,
            self.env,
        ) {
            Ok(scan) => scan,
            Err((outcome, reason)) => {
                self.record(root_kind, &canon_candidate, outcome, reason, 0, None);
                return;
            }
        };

        let age = match scan
            .newest_mtime
            .and_then(|t| self.now.duration_since(t).ok())
        {
            Some(age) => age,
            None => {
                self.record(
                    root_kind,
                    &canon_candidate,
                    DiskGcOutcome::SkippedFresh,
                    "entry has missing or future modification timestamp (fail-closed)",
                    scan.bytes,
                    None,
                );
                return;
            }
        };
        let age_secs = Some(age.as_secs());

        if age < vol.effective_min_age {
            self.record(
                root_kind,
                &canon_candidate,
                DiskGcOutcome::SkippedFresh,
                format!(
                    "entry age {}s is below effective TTL {}s",
                    age.as_secs(),
                    vol.effective_min_age.as_secs()
                ),
                scan.bytes,
                age_secs,
            );
            return;
        }

        if self.policy.only_when_low_disk && !vol.low_disk {
            self.record(
                root_kind,
                &canon_candidate,
                DiskGcOutcome::SkippedAboveFreeSpaceThreshold,
                "free space is above low-disk threshold",
                scan.bytes,
                age_secs,
            );
            return;
        }

        if self.acted_entries >= self.policy.max_entries_per_pass
            || self
                .policy
                .max_bytes_per_pass
                .is_some_and(|cap| self.acted_bytes.saturating_add(scan.bytes) > cap)
        {
            self.record(
                root_kind,
                &canon_candidate,
                DiskGcOutcome::SkippedBudgetExceeded,
                "pass entry or byte budget reached",
                scan.bytes,
                age_secs,
            );
            return;
        }

        self.acted_entries += 1;
        self.acted_bytes = self.acted_bytes.saturating_add(scan.bytes);
        self.reclaimable_bytes = self.reclaimable_bytes.saturating_add(scan.bytes);

        if self.policy.dry_run {
            self.record(
                root_kind,
                &canon_candidate,
                DiskGcOutcome::Planned,
                "eligible stale artifact (dry-run; no files modified)",
                scan.bytes,
                age_secs,
            );
            return;
        }

        // Re-verify activity, confinement, locks, and git safety right before quarantine removal.
        if self.env.is_cancelled() {
            return;
        }
        if matches_active_worktree(canon_root, &self.active_set)
            || self.env.is_worktree_active(canon_root)
            || self.env.is_worktree_active(&canon_candidate)
        {
            self.record(
                root_kind,
                &canon_candidate,
                DiskGcOutcome::RefusedActiveWorktree,
                "entry became active before removal",
                0,
                age_secs,
            );
            return;
        }
        if let Err((outcome, reason)) = verify_confined_non_symlink(
            raw_root,
            canon_root,
            &canon_candidate,
            self.policy.home_dir.as_deref(),
        ) {
            self.record(root_kind, &canon_candidate, outcome, reason, 0, age_secs);
            return;
        }
        if let Some(rel) = worktree_rel {
            if let Err((outcome, reason)) = verify_git_worktree_safe(canon_root, self.env) {
                self.record(root_kind, &canon_candidate, outcome, reason, 0, age_secs);
                return;
            }
            if self
                .env
                .has_git_tracked_files(canon_root, rel)
                .unwrap_or(true)
            {
                self.record(
                    root_kind,
                    &canon_candidate,
                    DiskGcOutcome::RefusedProtectedContent,
                    "artifact became git-tracked or unverifiable before removal",
                    0,
                    age_secs,
                );
                return;
            }
        }

        match remove_candidate_quarantined(
            canon_root,
            &canon_candidate,
            scan.id,
            self.now,
            vol.effective_min_age,
            self.policy.max_scan_depth,
            self.policy.max_scan_entries_per_target,
            self.env,
        ) {
            Ok(verified_bytes) => {
                self.removed_entries += 1;
                self.reclaimed_bytes = self.reclaimed_bytes.saturating_add(verified_bytes);
                self.record(
                    root_kind,
                    &canon_candidate,
                    DiskGcOutcome::Removed,
                    "removed stale artifact",
                    verified_bytes,
                    age_secs,
                );
            }
            Err((outcome, reason)) => {
                self.record(root_kind, &canon_candidate, outcome, reason, 0, age_secs);
            }
        }
    }
}

#[cfg(test)]
#[path = "disk_gc_tests.rs"]
mod tests;
