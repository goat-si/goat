//! Live VCS status and current-branch broadcaster with OS filesystem watchers and a
//! lifecycle-bound isolated upstream fetch scheduler.
//!
//! Ported from GOAT 1 `apps/server/src/vcs/VcsStatusBroadcaster.ts`, `headWatchers.ts`, and
//! `headWatchSignals.ts` @ `9a305e95e5b`.
//!
//! Key guarantees:
//! - Zero background watchers or upstream fetches when a repository has zero active subscribers.
//! - Watch readiness barrier: OS watches are armed before the initial snapshot is returned so
//!   edits immediately after subscribe are never missed.
//! - `.git/objects` (including `tmp_objdir-goat-*` created by `isolated_fetch`) and `.git/logs`
//!   are never watched and are filtered out of recursive worktree events, so unchanged background
//!   upstream polls trigger zero watcher churn or spurious `VcsStatusChanged` frames.
//! - Candidate build/cache directories (`target`, `node_modules`, `dist`, `build`, etc.) are
//!   evaluated via Git (`git check-ignore` + `git ls-files`), so tracked or unignored files inside
//!   them still live-refresh on every OS while ignored build outputs emit zero churn.
//! - Watcher initialization/install failures or Linux inotify directory-cap overflow activate a
//!   bounded periodic local fallback resync (with dirty-file fingerprinting) so live status and
//!   branch streams never silently go stale.
//! - Real local `.git/` or worktree edits always increment the monotonic `revision` (even on
//!   same-line-count edits) so diff panels reload patches reliably.
//! - The `notify` event callback never acquires any lock held across `Watcher::watch`/`unwatch`
//!   or drop (avoiding macOS FSEvents run-loop restart deadlocks).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{GitStatusResult, VcsStatusUpdateKind};
use tokio::sync::{Notify, broadcast, watch};
use tokio::task::JoinHandle;

use crate::worktree::git::Git;

use super::git_actions::isolated_fetch::{UpstreamFetchCoordinator, UpstreamRefreshOutcome};
use super::git_actions::{GitActionError, GitStatusOptions, read_fresh_git_status_with_options};
use super::vcs_broadcaster_loops::{
    publish_status_update, read_status_with_lock_retry, run_branch_debouncer, run_status_debouncer,
    run_upstream_poller, wait_ready,
};
use super::vcs_noisy_policy::{
    DEFAULT_MAX_STAT_BASELINE_BUCKETS, DirtyFingerprintCache, NoisyDirMap,
    compute_dirty_fingerprint_batch,
};
pub use super::vcs_watcher::read_current_branch;
use super::vcs_watcher::{
    DEFAULT_MAX_LINUX_DIR_WATCHES, RepoPaths, WatcherBundle, drop_watcher_async,
};

const STATUS_CHANNEL_CAP: usize = 64;
const BRANCH_CHANNEL_CAP: usize = 32;
const DEFAULT_DEGRADED_LOCAL_RESYNC_INTERVAL: Duration = Duration::from_secs(5);

/// Live status payload emitted to `subscribe_vcs_status` subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsStatusUpdate {
    pub revision: u64,
    pub kind: VcsStatusUpdateKind,
    pub status: GitStatusResult,
}

/// Live current-branch payload emitted to `subscribe_vcs_branch` subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsBranchUpdate {
    pub ref_name: Option<String>,
    pub is_repo: bool,
}

/// OS events (watcher errors excluded) delivered so far to the live watchers of one repository;
/// `None` when no subscription of that kind is active for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VcsWatcherEventCounts {
    pub status: Option<u64>,
    pub branch: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct BroadcasterConfig {
    pub(super) max_linux_dir_watches: usize,
    pub(super) degraded_resync_interval: Duration,
    pub(super) max_stat_baseline_buckets: usize,
    #[cfg(test)]
    pub(super) force_watcher_init_failure: bool,
}

impl Default for BroadcasterConfig {
    fn default() -> Self {
        Self {
            max_linux_dir_watches: DEFAULT_MAX_LINUX_DIR_WATCHES,
            degraded_resync_interval: DEFAULT_DEGRADED_LOCAL_RESYNC_INTERVAL,
            max_stat_baseline_buckets: DEFAULT_MAX_STAT_BASELINE_BUCKETS,
            #[cfg(test)]
            force_watcher_init_failure: false,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct StatusSnapshotState {
    pub(super) revision: u64,
    pub(super) last_status: Option<GitStatusResult>,
    pub(super) dirty_cache: DirtyFingerprintCache,
    pub(super) included_branch_changes: bool,
}

#[derive(Debug, Default)]
pub(super) struct BranchSnapshotState {
    pub(super) generation: u64,
    pub(super) last_branch: Option<VcsBranchUpdate>,
}

pub(super) struct StatusEntry {
    pub(super) canonical_cwd: PathBuf,
    subscribers: AtomicUsize,
    pub(super) branch_changes_demand: AtomicUsize,
    pub(super) pending_local: Arc<AtomicBool>,
    pub(super) pending_remote_ref: Arc<AtomicBool>,
    pub(super) invalidate_noisy_cache: Arc<AtomicBool>,
    pub(super) pending_noisy_checks: Arc<Mutex<HashMap<PathBuf, Vec<PathBuf>>>>,
    pub(super) fallback_resync_needed: Arc<AtomicBool>,
    pub(super) wake: Arc<Notify>,
    pub(super) updates: broadcast::Sender<VcsStatusUpdate>,
    pub(super) snapshot: Mutex<StatusSnapshotState>,
    /// OS events delivered to the watcher callback (before classification, errors excluded); see
    /// `watcher_event_counts`.
    pub(super) watcher_events: Arc<AtomicU64>,
    pub(super) repo_paths: Arc<Mutex<Option<RepoPaths>>>,
    pub(super) noisy_dir_policies: Arc<Mutex<NoisyDirMap>>,
    pub(super) watcher: Arc<Mutex<Option<WatcherBundle>>>,
    pub(super) config: BroadcasterConfig,
    pub(super) ready_rx: watch::Receiver<bool>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

pub(super) struct BranchEntry {
    pub(super) canonical_cwd: PathBuf,
    subscribers: AtomicUsize,
    pub(super) pending: Arc<AtomicBool>,
    pub(super) fallback_resync_needed: Arc<AtomicBool>,
    pub(super) wake: Arc<Notify>,
    pub(super) updates: broadcast::Sender<VcsBranchUpdate>,
    pub(super) snapshot: Mutex<BranchSnapshotState>,
    /// OS events delivered to the watcher callback (before classification, errors excluded); see
    /// `watcher_event_counts`.
    pub(super) watcher_events: Arc<AtomicU64>,
    pub(super) repo_paths: Arc<Mutex<Option<RepoPaths>>>,
    pub(super) watcher: Arc<Mutex<Option<WatcherBundle>>>,
    pub(super) config: BroadcasterConfig,
    ready_rx: watch::Receiver<bool>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

/// Ref-counted live status subscription. Dropping it immediately releases demand and tears down
/// OS watchers and background upstream polling when the last subscriber for `cwd` disconnects.
pub struct VcsStatusSubscription {
    broadcaster: Arc<VcsStatusBroadcaster>,
    key: PathBuf,
    wants_branch_changes: bool,
    rx: broadcast::Receiver<VcsStatusUpdate>,
    last_delivered_revision: u64,
    initial: Option<VcsStatusUpdate>,
}

impl VcsStatusSubscription {
    /// Returns the initial snapshot captured after OS watches were armed.
    pub fn take_initial(&mut self) -> Option<VcsStatusUpdate> {
        self.initial.take()
    }

    /// Waits for the next live status update with strictly advancing revision (skipping stale
    /// startup duplicates and lagged intermediate states).
    pub async fn recv(&mut self) -> Option<VcsStatusUpdate> {
        loop {
            match self.rx.recv().await {
                Ok(update) => {
                    if update.revision <= self.last_delivered_revision {
                        continue;
                    }
                    self.last_delivered_revision = update.revision;
                    return Some(update);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(latest) = self.broadcaster.latest_status(&self.key)
                        && latest.revision > self.last_delivered_revision
                    {
                        self.last_delivered_revision = latest.revision;
                        return Some(latest);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Drop for VcsStatusSubscription {
    fn drop(&mut self) {
        self.broadcaster
            .release_status(&self.key, self.wants_branch_changes);
    }
}

/// Ref-counted lightweight current-branch subscription. Dropping it stops the `.git/HEAD` watch
/// when the last branch subscriber for `cwd` disconnects.
pub struct VcsBranchSubscription {
    broadcaster: Arc<VcsStatusBroadcaster>,
    key: PathBuf,
    rx: broadcast::Receiver<VcsBranchUpdate>,
    last_delivered_branch: Option<VcsBranchUpdate>,
    initial: Option<VcsBranchUpdate>,
}

impl VcsBranchSubscription {
    /// Returns the initial branch snapshot captured after `.git/HEAD` watch was armed.
    pub fn take_initial(&mut self) -> Option<VcsBranchUpdate> {
        self.initial.take()
    }

    /// Waits for the next live branch change.
    pub async fn recv(&mut self) -> Option<VcsBranchUpdate> {
        loop {
            match self.rx.recv().await {
                Ok(update) => {
                    if self.last_delivered_branch.as_ref() == Some(&update) {
                        continue;
                    }
                    self.last_delivered_branch = Some(update.clone());
                    return Some(update);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(latest) = self.broadcaster.latest_branch(&self.key)
                        && self.last_delivered_branch.as_ref() != Some(&latest)
                    {
                        self.last_delivered_branch = Some(latest.clone());
                        return Some(latest);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Drop for VcsBranchSubscription {
    fn drop(&mut self) {
        self.broadcaster.release_branch(&self.key);
    }
}

/// Host-wide broadcaster owning ref-counted per-repository status/branch watchers and the
/// lifecycle-bound isolated upstream fetch scheduler.
pub struct VcsStatusBroadcaster {
    git: Git,
    upstream_fetcher: Arc<UpstreamFetchCoordinator>,
    auto_fetch_interval_rx: watch::Receiver<u32>,
    config: BroadcasterConfig,
    status_entries: Mutex<HashMap<PathBuf, Arc<StatusEntry>>>,
    branch_entries: Mutex<HashMap<PathBuf, Arc<BranchEntry>>>,
    #[cfg(test)]
    auto_fetch_ticks: Arc<AtomicU64>,
}

impl VcsStatusBroadcaster {
    pub fn new(
        git: Git,
        upstream_fetcher: Arc<UpstreamFetchCoordinator>,
        auto_fetch_interval_rx: watch::Receiver<u32>,
    ) -> Arc<Self> {
        Self::with_config(
            git,
            upstream_fetcher,
            auto_fetch_interval_rx,
            BroadcasterConfig::default(),
        )
    }

    pub(super) fn with_config(
        git: Git,
        upstream_fetcher: Arc<UpstreamFetchCoordinator>,
        auto_fetch_interval_rx: watch::Receiver<u32>,
        config: BroadcasterConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            git,
            upstream_fetcher,
            auto_fetch_interval_rx,
            config,
            status_entries: Mutex::new(HashMap::new()),
            branch_entries: Mutex::new(HashMap::new()),
            #[cfg(test)]
            auto_fetch_ticks: Arc::new(AtomicU64::new(0)),
        })
    }

    /// Open a live VCS status subscription for `cwd`.
    ///
    /// Arms OS `.git/` and worktree watchers BEFORE returning the initial snapshot so edits right
    /// after subscription startup are never lost.
    pub async fn subscribe_status(
        self: &Arc<Self>,
        cwd: &Path,
        include_branch_changes: bool,
    ) -> Result<VcsStatusSubscription, GitActionError> {
        let canonical = canonicalize_cwd(cwd).await?;
        let entry = self.acquire_status_entry(canonical.clone(), include_branch_changes);
        let mut guard = StatusAcquireGuard {
            broadcaster: Arc::clone(self),
            key: canonical.clone(),
            wants_branch_changes: include_branch_changes,
            armed: true,
        };

        wait_ready(&entry.ready_rx).await;

        let rx = entry.updates.subscribe();
        let initial = self
            .load_initial_status(&entry, include_branch_changes)
            .await?;

        guard.armed = false;
        let last_delivered_revision = initial.revision;
        Ok(VcsStatusSubscription {
            broadcaster: Arc::clone(self),
            key: canonical,
            wants_branch_changes: include_branch_changes,
            rx,
            last_delivered_revision,
            initial: Some(initial),
        })
    }

    /// Open a lightweight live current-branch subscription for `cwd`.
    pub async fn subscribe_branch(
        self: &Arc<Self>,
        cwd: &Path,
    ) -> Result<VcsBranchSubscription, GitActionError> {
        let canonical = canonicalize_cwd(cwd).await?;
        let entry = self.acquire_branch_entry(canonical.clone());
        let mut guard = BranchAcquireGuard {
            broadcaster: Arc::clone(self),
            key: canonical.clone(),
            armed: true,
        };

        wait_ready(&entry.ready_rx).await;

        let rx = entry.updates.subscribe();
        let initial = self.load_initial_branch(&entry).await?;

        guard.armed = false;
        let last_delivered_branch = Some(initial.clone());
        Ok(VcsBranchSubscription {
            broadcaster: Arc::clone(self),
            key: canonical,
            rx,
            last_delivered_branch,
            initial: Some(initial),
        })
    }

    /// Notify active status and branch subscribers that a host Git mutation completed in `cwd`.
    pub fn notify_mutation(&self, cwd: &Path) {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        if let Some(entry) = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned()
        {
            entry.pending_local.store(true, Ordering::Release);
            entry.wake.notify_one();
        }
        if let Some(entry) = self
            .branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned()
        {
            entry.pending.store(true, Ordering::Release);
            entry.wake.notify_one();
        }
    }

    /// OS events (watcher errors excluded) delivered so far to the active status and branch
    /// watchers for `cwd`. Observability only: live tests poke the repository's `.git` directory
    /// until this count moves, which shows the OS watcher delivers events to its callback, before
    /// they arm a deadline on a live update. On macOS `FSEventStreamStart` returns before
    /// fseventsd delivers to the new stream, so the readiness barrier alone does not show that.
    #[doc(hidden)]
    pub fn watcher_event_counts(&self, cwd: &Path) -> VcsWatcherEventCounts {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let status = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .map(|entry| entry.watcher_events.load(Ordering::Acquire));
        let branch = self
            .branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .map(|entry| entry.watcher_events.load(Ordering::Acquire));
        VcsWatcherEventCounts { status, branch }
    }

    /// Run an explicit non-interactive isolated upstream fetch for `cwd` (bypassing automatic
    /// failure backoff), read fresh status, and broadcast any updated snapshot to active
    /// `subscribe_vcs_status` subscribers.
    pub async fn refresh_upstream_now(
        &self,
        cwd: &Path,
        include_branch_changes: bool,
    ) -> Result<GitStatusResult, GitActionError> {
        let canonical = canonicalize_cwd(cwd).await?;
        let outcome = self
            .upstream_fetcher
            .refresh_for_cwd_force(&self.git, &canonical)
            .await;

        let active_entry = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned();
        let want_branch = include_branch_changes
            || active_entry
                .as_ref()
                .is_some_and(|e| e.branch_changes_demand.load(Ordering::Acquire) > 0);
        let status = read_fresh_git_status_with_options(
            &self.git,
            &canonical,
            GitStatusOptions {
                include_branch_changes: want_branch,
            },
        )
        .await?;

        if let Some(entry) = active_entry {
            let root = entry
                .repo_paths
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .map(|r| r.worktree_root.clone());
            let (next_bucket, initialized, prev_paths_digest) = entry
                .snapshot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dirty_cache
                .snapshot_for_batch();
            let dirty_batch = compute_dirty_fingerprint_batch(
                &self.git,
                root,
                &status,
                next_bucket,
                initialized,
                prev_paths_digest,
                entry.config.max_stat_baseline_buckets,
            )
            .await;
            publish_status_update(
                &entry,
                status.clone(),
                dirty_batch,
                want_branch,
                VcsStatusUpdateKind::Remote,
                outcome == UpstreamRefreshOutcome::Updated,
            );
        }

        if include_branch_changes || !want_branch {
            Ok(status)
        } else {
            let mut trimmed = status;
            trimmed.branch_changes = None;
            Ok(trimmed)
        }
    }

    /// Notify active status subscribers after an external `refresh_upstream` moved remote refs.
    pub async fn notify_upstream_updated(&self, cwd: &Path) {
        let canonical = tokio::fs::canonicalize(cwd)
            .await
            .unwrap_or_else(|_| cwd.to_path_buf());
        let Some(entry) = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned()
        else {
            return;
        };
        let want_branch = entry.branch_changes_demand.load(Ordering::Acquire) > 0;
        if let Ok(status) = read_fresh_git_status_with_options(
            &self.git,
            &canonical,
            GitStatusOptions {
                include_branch_changes: want_branch,
            },
        )
        .await
        {
            let root = entry
                .repo_paths
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .map(|r| r.worktree_root.clone());
            let (next_bucket, initialized, prev_paths_digest) = entry
                .snapshot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dirty_cache
                .snapshot_for_batch();
            let dirty_batch = compute_dirty_fingerprint_batch(
                &self.git,
                root,
                &status,
                next_bucket,
                initialized,
                prev_paths_digest,
                entry.config.max_stat_baseline_buckets,
            )
            .await;
            publish_status_update(
                &entry,
                status,
                dirty_batch,
                want_branch,
                VcsStatusUpdateKind::Remote,
                true,
            );
        }
    }

    #[cfg(test)]
    pub(crate) fn active_status_count(&self) -> usize {
        self.status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    #[cfg(test)]
    pub(crate) fn active_branch_count(&self) -> usize {
        self.branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    #[cfg(test)]
    pub(crate) fn auto_fetch_tick_count(&self) -> u64 {
        self.auto_fetch_ticks.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn status_fallback_resync_active(&self, cwd: &Path) -> bool {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        self.status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .is_some_and(|e| e.fallback_resync_needed.load(Ordering::Acquire))
    }

    #[cfg(test)]
    pub(crate) fn branch_fallback_resync_active(&self, cwd: &Path) -> bool {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        self.branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .is_some_and(|e| e.fallback_resync_needed.load(Ordering::Acquire))
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn status_watched_dir_count(&self, cwd: &Path) -> usize {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let Some(entry) = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned()
        else {
            return 0;
        };
        entry
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map_or(0, |b| b.watched_dirs.len())
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn status_is_dir_watched(&self, cwd: &Path, dir: &Path) -> bool {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let target = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let Some(entry) = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&canonical)
            .cloned()
        else {
            return false;
        };
        entry
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|b| b.watched_dirs.contains(&target))
    }

    fn latest_status(&self, key: &Path) -> Option<VcsStatusUpdate> {
        let entry = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()?;
        let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
        snap.last_status.clone().map(|status| VcsStatusUpdate {
            revision: snap.revision,
            kind: VcsStatusUpdateKind::Local,
            status,
        })
    }

    fn latest_branch(&self, key: &Path) -> Option<VcsBranchUpdate> {
        let entry = self
            .branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()?;
        entry
            .snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .last_branch
            .clone()
    }

    fn acquire_status_entry(
        &self,
        canonical: PathBuf,
        include_branch_changes: bool,
    ) -> Arc<StatusEntry> {
        let mut map = self
            .status_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = map.get(&canonical) {
            existing.subscribers.fetch_add(1, Ordering::AcqRel);
            if include_branch_changes {
                existing
                    .branch_changes_demand
                    .fetch_add(1, Ordering::AcqRel);
            }
            return Arc::clone(existing);
        }

        let (updates, _) = broadcast::channel(STATUS_CHANNEL_CAP);
        let (ready_tx, ready_rx) = watch::channel(false);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let entry = Arc::new(StatusEntry {
            canonical_cwd: canonical.clone(),
            subscribers: AtomicUsize::new(1),
            branch_changes_demand: AtomicUsize::new(usize::from(include_branch_changes)),
            pending_local: Arc::new(AtomicBool::new(false)),
            pending_remote_ref: Arc::new(AtomicBool::new(false)),
            invalidate_noisy_cache: Arc::new(AtomicBool::new(false)),
            pending_noisy_checks: Arc::new(Mutex::new(HashMap::new())),
            fallback_resync_needed: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(Notify::new()),
            updates,
            snapshot: Mutex::new(StatusSnapshotState::default()),
            watcher_events: Arc::new(AtomicU64::new(0)),
            repo_paths: Arc::new(Mutex::new(None)),
            noisy_dir_policies: Arc::new(Mutex::new(NoisyDirMap::new())),
            watcher: Arc::new(Mutex::new(None)),
            config: self.config,
            ready_rx,
            shutdown_tx,
            tasks: Mutex::new(Vec::new()),
        });

        let debouncer_handle = tokio::spawn(run_status_debouncer(
            Arc::clone(&entry),
            self.git.clone(),
            ready_tx,
            shutdown_rx.clone(),
        ));
        let poller_handle = tokio::spawn(run_upstream_poller(
            Arc::clone(&entry),
            self.git.clone(),
            Arc::clone(&self.upstream_fetcher),
            self.auto_fetch_interval_rx.clone(),
            shutdown_rx,
            #[cfg(test)]
            Arc::clone(&self.auto_fetch_ticks),
        ));
        {
            let mut tasks = entry.tasks.lock().unwrap_or_else(|p| p.into_inner());
            tasks.push(debouncer_handle);
            tasks.push(poller_handle);
        }

        map.insert(canonical, Arc::clone(&entry));
        entry
    }

    fn release_status(&self, key: &Path, wants_branch_changes: bool) {
        let removed = {
            let mut map = self
                .status_entries
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let Some(entry) = map.get(key) else {
                return;
            };
            if wants_branch_changes {
                entry.branch_changes_demand.fetch_sub(1, Ordering::AcqRel);
            }
            if entry.subscribers.fetch_sub(1, Ordering::AcqRel) > 1 {
                return;
            }
            map.remove(key)
        };
        if let Some(entry) = removed {
            let _ = entry.shutdown_tx.send(true);
            entry.wake.notify_waiters();
            let tasks = std::mem::take(&mut *entry.tasks.lock().unwrap_or_else(|p| p.into_inner()));
            for handle in tasks {
                handle.abort();
            }
            drop_watcher_async(Arc::clone(&entry.watcher));
        }
    }

    fn acquire_branch_entry(&self, canonical: PathBuf) -> Arc<BranchEntry> {
        let mut map = self
            .branch_entries
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = map.get(&canonical) {
            existing.subscribers.fetch_add(1, Ordering::AcqRel);
            return Arc::clone(existing);
        }

        let (updates, _) = broadcast::channel(BRANCH_CHANNEL_CAP);
        let (ready_tx, ready_rx) = watch::channel(false);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let entry = Arc::new(BranchEntry {
            canonical_cwd: canonical.clone(),
            subscribers: AtomicUsize::new(1),
            pending: Arc::new(AtomicBool::new(false)),
            fallback_resync_needed: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(Notify::new()),
            updates,
            snapshot: Mutex::new(BranchSnapshotState::default()),
            watcher_events: Arc::new(AtomicU64::new(0)),
            repo_paths: Arc::new(Mutex::new(None)),
            watcher: Arc::new(Mutex::new(None)),
            config: self.config,
            ready_rx,
            shutdown_tx,
            tasks: Mutex::new(Vec::new()),
        });

        let handle = tokio::spawn(run_branch_debouncer(
            Arc::clone(&entry),
            self.git.clone(),
            ready_tx,
            shutdown_rx,
        ));
        entry
            .tasks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(handle);

        map.insert(canonical, Arc::clone(&entry));
        entry
    }

    fn release_branch(&self, key: &Path) {
        let removed = {
            let mut map = self
                .branch_entries
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let Some(entry) = map.get(key) else {
                return;
            };
            if entry.subscribers.fetch_sub(1, Ordering::AcqRel) > 1 {
                return;
            }
            map.remove(key)
        };
        if let Some(entry) = removed {
            let _ = entry.shutdown_tx.send(true);
            entry.wake.notify_waiters();
            let tasks = std::mem::take(&mut *entry.tasks.lock().unwrap_or_else(|p| p.into_inner()));
            for handle in tasks {
                handle.abort();
            }
            drop_watcher_async(Arc::clone(&entry.watcher));
        }
    }

    async fn load_initial_status(
        &self,
        entry: &StatusEntry,
        include_branch_changes: bool,
    ) -> Result<VcsStatusUpdate, GitActionError> {
        for _ in 0..3 {
            let start_rev = {
                let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(status) = &snap.last_status
                    && (!include_branch_changes || snap.included_branch_changes)
                {
                    return Ok(VcsStatusUpdate {
                        revision: snap.revision,
                        kind: VcsStatusUpdateKind::Snapshot,
                        status: status.clone(),
                    });
                }
                snap.revision
            };
            let want_branch =
                include_branch_changes || entry.branch_changes_demand.load(Ordering::Acquire) > 0;
            let status = read_status_with_lock_retry(
                &self.git,
                &entry.canonical_cwd,
                want_branch,
                &mut entry.shutdown_tx.subscribe(),
            )
            .await?;
            let root = entry
                .repo_paths
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .map(|r| r.worktree_root.clone());
            let (next_bucket, initialized, prev_paths_digest) = entry
                .snapshot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dirty_cache
                .snapshot_for_batch();
            let dirty_batch = compute_dirty_fingerprint_batch(
                &self.git,
                root,
                &status,
                next_bucket,
                initialized,
                prev_paths_digest,
                entry.config.max_stat_baseline_buckets,
            )
            .await;

            let mut snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            if snap.revision > start_rev {
                if let Some(newer) = &snap.last_status
                    && (!include_branch_changes || snap.included_branch_changes)
                {
                    return Ok(VcsStatusUpdate {
                        revision: snap.revision,
                        kind: VcsStatusUpdateKind::Snapshot,
                        status: newer.clone(),
                    });
                }
                // A newer snapshot without branchChanges arrived concurrently; retry rather than
                // overwriting newer state with our older read.
                continue;
            }
            if snap.revision == 0 {
                snap.revision = 1;
            }
            let revision = snap.revision;
            snap.last_status = Some(status.clone());
            let _ = snap.dirty_cache.apply_batch(dirty_batch);
            snap.included_branch_changes = want_branch;
            return Ok(VcsStatusUpdate {
                revision,
                kind: VcsStatusUpdateKind::Snapshot,
                status,
            });
        }

        // After retries under heavy churn, read once and return without clobbering a newer cache.
        let status = read_status_with_lock_retry(
            &self.git,
            &entry.canonical_cwd,
            include_branch_changes,
            &mut entry.shutdown_tx.subscribe(),
        )
        .await?;
        let revision = entry
            .snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revision
            .max(1);
        Ok(VcsStatusUpdate {
            revision,
            kind: VcsStatusUpdateKind::Snapshot,
            status,
        })
    }

    async fn load_initial_branch(
        &self,
        entry: &BranchEntry,
    ) -> Result<VcsBranchUpdate, GitActionError> {
        let start_gen = {
            let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(branch) = &snap.last_branch {
                return Ok(branch.clone());
            }
            snap.generation
        };
        let branch = read_current_branch(&self.git, &entry.canonical_cwd).await?;
        Ok(commit_initial_branch(&entry.snapshot, start_gen, branch))
    }
}

pub(super) fn commit_initial_branch(
    snapshot: &Mutex<BranchSnapshotState>,
    start_gen: u64,
    branch: VcsBranchUpdate,
) -> VcsBranchUpdate {
    let mut snap = snapshot.lock().unwrap_or_else(|p| p.into_inner());
    if snap.generation > start_gen
        && let Some(newer) = &snap.last_branch
    {
        return newer.clone();
    }
    snap.generation = snap.generation.max(1);
    snap.last_branch = Some(branch.clone());
    branch
}

struct StatusAcquireGuard {
    broadcaster: Arc<VcsStatusBroadcaster>,
    key: PathBuf,
    wants_branch_changes: bool,
    armed: bool,
}

impl Drop for StatusAcquireGuard {
    fn drop(&mut self) {
        if self.armed {
            self.broadcaster
                .release_status(&self.key, self.wants_branch_changes);
        }
    }
}

struct BranchAcquireGuard {
    broadcaster: Arc<VcsStatusBroadcaster>,
    key: PathBuf,
    armed: bool,
}

impl Drop for BranchAcquireGuard {
    fn drop(&mut self) {
        if self.armed {
            self.broadcaster.release_branch(&self.key);
        }
    }
}

async fn canonicalize_cwd(cwd: &Path) -> Result<PathBuf, GitActionError> {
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
    Ok(tokio::fs::canonicalize(cwd)
        .await
        .unwrap_or_else(|_| cwd.to_path_buf()))
}

#[cfg(test)]
#[path = "vcs_broadcaster_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "vcs_broadcaster_degraded_tests.rs"]
mod degraded_tests;
