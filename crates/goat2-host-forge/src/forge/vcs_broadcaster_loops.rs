//! Background debouncer and lifecycle-bound upstream poller tasks for [`super::vcs_broadcaster`].

use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::collections::HashSet;
#[cfg(target_os = "linux")]
use std::path::Component;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{GitStatusResult, VcsStatusUpdateKind};
use goat2_host_kit::scan_loop::{AdaptiveScanLoop, ScanCadence};
use notify::Event;
#[cfg(target_os = "linux")]
use notify::EventKind;
#[cfg(target_os = "linux")]
use tokio::sync::mpsc;
use tokio::sync::watch;

use crate::worktree::git::Git;

use super::git_actions::isolated_fetch::{UpstreamFetchCoordinator, UpstreamRefreshOutcome};
use super::git_actions::{GitActionError, GitStatusOptions, read_fresh_git_status_with_options};
use super::vcs_broadcaster::{BranchEntry, StatusEntry, VcsStatusUpdate};
use super::vcs_noisy_policy::{
    DirtyFingerprintBatch, compute_dirty_fingerprint_batch, refresh_cached_noisy_policies,
    resolve_initial_noisy_policies, resolve_pending_noisy_checks,
};
#[cfg(target_os = "linux")]
use super::vcs_noisy_policy::{NoisyDirPolicy, first_noisy_dir_prefix, resolve_noisy_dir_policy};
use super::vcs_watcher::{
    WatchEventClass, WatcherBundle, classify_branch_event, classify_status_event,
    install_branch_watches, install_status_watches, read_current_branch, resolve_repo_paths,
    status_watches_need_upgrade, watch_git_metadata,
};
#[cfg(target_os = "linux")]
use super::vcs_watcher::{remove_linux_watches_under, watch_linux_worktree_dirs};

pub(super) const LOCAL_DEBOUNCE: Duration = Duration::from_millis(300);
const INDEX_LOCK_RETRY_BASE: Duration = Duration::from_millis(200);
const INDEX_LOCK_RETRY_MAX: Duration = Duration::from_secs(30);
const MAX_INDEX_LOCK_RETRIES: usize = 6;
const MAX_TRANSIENT_STATUS_RETRIES: usize = 3;
const MIN_AUTO_FETCH_INTERVAL_MS: u32 = 100;
const WINDOWS_RESYNC_INTERVAL: Duration = Duration::from_secs(30);
/// After [DEGRADED_RESYNC_IDLE_STREAK] quiet polls, skip to this interval. Changes, watcher
/// events and host Git mutations restore the base period.
const DEGRADED_RESYNC_IDLE_FACTOR: u32 = 6;
const DEGRADED_RESYNC_IDLE_STREAK: u32 = 3;
const MAX_PENDING_NOISY_PREFIXES: usize = 64;
const MAX_PENDING_RELS_PER_PREFIX: usize = 16;
#[cfg(target_os = "linux")]
const LINUX_DIR_EVENT_QUEUE_CAP: usize = 128;

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
enum LinuxDirEvent {
    Created(PathBuf),
    Removed(PathBuf),
}

#[cfg(target_os = "linux")]
async fn recv_linux_dir_event(rx: &mut mpsc::Receiver<LinuxDirEvent>) -> Option<LinuxDirEvent> {
    rx.recv().await
}

#[cfg(not(target_os = "linux"))]
async fn recv_linux_dir_event(_rx: &mut ()) -> Option<()> {
    std::future::pending().await
}

pub(super) async fn wait_ready(ready_rx: &watch::Receiver<bool>) {
    let mut rx = ready_rx.clone();
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

/// First poll follows one period after the snapshot. Idle backoff is optional.
fn resync_scan(period: Duration, backoff: bool) -> AdaptiveScanLoop {
    let idle = if backoff {
        period.saturating_mul(DEGRADED_RESYNC_IDLE_FACTOR)
    } else {
        period
    };
    let cadence = ScanCadence {
        active: period,
        idle,
        idle_streak: DEGRADED_RESYNC_IDLE_STREAK,
    };
    // Watcher events wake the debouncer through its own entry wake, so this loop's waker stays unused.
    AdaptiveScanLoop::new(cadence, Arc::new(tokio::sync::Notify::new()))
        .with_first_pass_after(period)
}

async fn next_resync(resync: &mut Option<AdaptiveScanLoop>) {
    match resync {
        Some(scan) => scan.next_pass().await,
        None => std::future::pending::<()>().await,
    }
}

fn status_revision(entry: &StatusEntry) -> u64 {
    entry
        .snapshot
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .revision
}

pub(super) async fn wait_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    while !*shutdown_rx.borrow() {
        if shutdown_rx.changed().await.is_err() {
            break;
        }
    }
}

pub(super) fn publish_status_update(
    entry: &StatusEntry,
    status: GitStatusResult,
    dirty_batch: DirtyFingerprintBatch,
    included_branch_changes: bool,
    kind: VcsStatusUpdateKind,
    force_emit: bool,
) {
    let update = {
        let mut snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
        let dirty_changed = snap.dirty_cache.apply_batch(dirty_batch);
        let changed = snap.last_status.as_ref() != Some(&status)
            || dirty_changed
            || (included_branch_changes && !snap.included_branch_changes);
        if !force_emit && !changed {
            return;
        }
        snap.revision = snap.revision.saturating_add(1).max(1);
        snap.last_status = Some(status.clone());
        snap.included_branch_changes = included_branch_changes;
        VcsStatusUpdate {
            revision: snap.revision,
            kind,
            status,
        }
    };
    let _ = entry.updates.send(update);
}

pub(super) async fn retry_status_read<T, F, Fut>(
    shutdown_rx: &mut watch::Receiver<bool>,
    base_delay: Duration,
    mut read_once: F,
) -> Result<T, GitActionError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, GitActionError>>,
{
    let mut delay = base_delay;
    let mut index_lock_failures = 0usize;
    let mut transient_failures = 0usize;
    loop {
        match read_once().await {
            Ok(status) => return Ok(status),
            Err(GitActionError::Precondition(msg))
                if index_lock_failures < MAX_INDEX_LOCK_RETRIES
                    && msg.to_ascii_lowercase().contains("index is locked") =>
            {
                index_lock_failures += 1;
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = wait_shutdown(shutdown_rx) => {
                        return Err(GitActionError::Precondition(msg));
                    }
                }
                delay = (delay * 2).min(INDEX_LOCK_RETRY_MAX);
            }
            Err(GitActionError::GitFailed(msg))
                if transient_failures < MAX_TRANSIENT_STATUS_RETRIES =>
            {
                transient_failures += 1;
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = wait_shutdown(shutdown_rx) => {
                        return Err(GitActionError::GitFailed(msg));
                    }
                }
                delay = (delay * 2).min(INDEX_LOCK_RETRY_MAX);
            }
            Err(other) => return Err(other),
        }
    }
}

pub(super) async fn read_status_with_lock_retry(
    git: &Git,
    canonical_cwd: &Path,
    include_branch_changes: bool,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<GitStatusResult, GitActionError> {
    retry_status_read(shutdown_rx, INDEX_LOCK_RETRY_BASE, || {
        read_fresh_git_status_with_options(
            git,
            canonical_cwd,
            GitStatusOptions {
                include_branch_changes,
            },
        )
    })
    .await
}

fn queue_unknown_noisy_paths(
    pending: &std::sync::Mutex<HashMap<PathBuf, Vec<PathBuf>>>,
    unknown: Vec<(PathBuf, PathBuf)>,
    pending_local: &std::sync::atomic::AtomicBool,
) -> bool {
    if unknown.is_empty() {
        return false;
    }
    let mut map = pending.lock().unwrap_or_else(|p| p.into_inner());
    let mut woke = false;
    for (prefix, rel) in unknown {
        if !map.contains_key(&prefix) && map.len() >= MAX_PENDING_NOISY_PREFIXES {
            // Bounded overflow fails open: trigger one local check rather than silently dropping.
            pending_local.store(true, Ordering::Release);
            return true;
        }
        let rels = map.entry(prefix).or_default();
        if rels.len() < MAX_PENDING_RELS_PER_PREFIX && !rels.contains(&rel) {
            rels.push(rel);
            woke = true;
        }
    }
    woke
}

pub(super) async fn run_status_debouncer(
    entry: Arc<StatusEntry>,
    git: Git,
    ready_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    #[cfg(target_os = "linux")]
    let (linux_dir_tx, mut linux_dir_rx) =
        mpsc::channel::<LinuxDirEvent>(LINUX_DIR_EVENT_QUEUE_CAP);
    #[cfg(not(target_os = "linux"))]
    let mut linux_dir_rx = ();
    let initial_repo = resolve_repo_paths(&git, &entry.canonical_cwd).await;
    *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = initial_repo.clone();

    let initial_policies = if let Some(repo) = &initial_repo {
        resolve_initial_noisy_policies(
            &git,
            &repo.worktree_root,
            entry.config.max_linux_dir_watches,
        )
        .await
    } else {
        HashMap::new()
    };
    *entry
        .noisy_dir_policies
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = initial_policies.clone();

    let canonical_for_cb = entry.canonical_cwd.clone();
    let repo_for_cb = Arc::clone(&entry.repo_paths);
    let policies_for_cb = Arc::clone(&entry.noisy_dir_policies);
    let pending_local = Arc::clone(&entry.pending_local);
    let pending_remote_ref = Arc::clone(&entry.pending_remote_ref);
    let invalidate_noisy = Arc::clone(&entry.invalidate_noisy_cache);
    let pending_noisy = Arc::clone(&entry.pending_noisy_checks);
    let wake = Arc::clone(&entry.wake);
    let watcher_events = Arc::clone(&entry.watcher_events);
    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical_for_setup = entry.canonical_cwd.clone();
    let repo_for_setup = initial_repo.clone();
    let max_linux_dirs = entry.config.max_linux_dir_watches;
    #[cfg(test)]
    let force_fail = entry.config.force_watcher_init_failure;
    #[cfg(not(test))]
    let force_fail = false;

    let degraded = tokio::task::spawn_blocking(move || {
        if force_fail {
            return true;
        }
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                pending_local.store(true, Ordering::Release);
                wake.notify_one();
                return;
            };
            watcher_events.fetch_add(1, Ordering::AcqRel);
            let repo_guard = repo_for_cb.lock().unwrap_or_else(|p| p.into_inner());
            let policies_guard = policies_for_cb.lock().unwrap_or_else(|p| p.into_inner());
            let decision = classify_status_event(
                &event,
                &canonical_for_cb,
                repo_guard.as_ref(),
                &policies_guard,
            );
            drop(policies_guard);
            drop(repo_guard);

            #[cfg(target_os = "linux")]
            match &event.kind {
                EventKind::Create(_) => {
                    for p in &event.paths {
                        let _ = linux_dir_tx.try_send(LinuxDirEvent::Created(p.clone()));
                    }
                }
                EventKind::Remove(_) => {
                    for p in &event.paths {
                        let _ = linux_dir_tx.try_send(LinuxDirEvent::Removed(p.clone()));
                    }
                }
                EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                    for p in &event.paths {
                        let _ = linux_dir_tx.try_send(LinuxDirEvent::Removed(p.clone()));
                        let _ = linux_dir_tx.try_send(LinuxDirEvent::Created(p.clone()));
                    }
                }
                _ => {}
            }

            let mut should_wake = false;
            if decision.invalidate_noisy_cache {
                invalidate_noisy.store(true, Ordering::Release);
                should_wake = true;
            }
            if queue_unknown_noisy_paths(&pending_noisy, decision.unknown_noisy, &pending_local) {
                should_wake = true;
            }
            match decision.class {
                WatchEventClass::Local => {
                    pending_local.store(true, Ordering::Release);
                    should_wake = true;
                }
                WatchEventClass::RemoteRef => {
                    pending_remote_ref.store(true, Ordering::Release);
                    should_wake = true;
                }
                WatchEventClass::Ignore => {}
            }
            if should_wake {
                wake.notify_one();
            }
        });
        let Ok(watcher) = watcher else {
            return true;
        };
        let mut bundle = WatcherBundle {
            watcher,
            #[cfg(target_os = "linux")]
            watched_dirs: HashSet::new(),
            #[cfg(target_os = "linux")]
            linux_cap_hit: false,
            watching_repo: false,
            watching_refs_heads: false,
            watching_refs_remotes: false,
            watching_reftable: false,
        };
        let health = install_status_watches(
            &mut bundle,
            &canonical_for_setup,
            repo_for_setup.as_ref(),
            &initial_policies,
            max_linux_dirs,
        );
        *watcher_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(bundle);
        health.degraded
    })
    .await
    .unwrap_or(true);

    entry
        .fallback_resync_needed
        .store(degraded, Ordering::Release);
    let _ = ready_tx.send(true);

    let mut active_resync: Option<(Duration, bool)> = None;
    let mut resync: Option<AdaptiveScanLoop> = None;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let desired = if entry.fallback_resync_needed.load(Ordering::Acquire) {
            Some((entry.config.degraded_resync_interval, true))
        } else if cfg!(windows) {
            Some((WINDOWS_RESYNC_INTERVAL, false))
        } else {
            None
        };
        if desired != active_resync {
            active_resync = desired;
            resync = desired.map(|(period, backoff)| resync_scan(period, backoff));
        }

        let mut pending_fallback_resync = false;
        let has_work = entry.pending_local.load(Ordering::Acquire)
            || entry.pending_remote_ref.load(Ordering::Acquire)
            || entry.invalidate_noisy_cache.load(Ordering::Acquire)
            || !entry
                .pending_noisy_checks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty();

        if !has_work {
            tokio::select! {
                _ = entry.wake.notified() => {}
                Some(dir_event) = recv_linux_dir_event(&mut linux_dir_rx) => {
                    handle_linux_dir_event(&entry, &git, dir_event).await;
                    continue;
                }
                () = next_resync(&mut resync) => {
                    pending_fallback_resync = true;
                    #[cfg(test)]
                    entry.resync_polls.fetch_add(1, Ordering::AcqRel);
                }
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
        }

        if !pending_fallback_resync {
            let debounce = tokio::time::sleep(LOCAL_DEBOUNCE);
            tokio::pin!(debounce);
            loop {
                tokio::select! {
                    _ = &mut debounce => break,
                    Some(dir_event) = recv_linux_dir_event(&mut linux_dir_rx) => {
                        handle_linux_dir_event(&entry, &git, dir_event).await;
                    }
                    _ = wait_shutdown(&mut shutdown_rx) => return,
                }
            }
        }

        if entry.invalidate_noisy_cache.swap(false, Ordering::AcqRel) {
            refresh_cached_noisy_policies(&entry, &git).await;
        }
        resolve_pending_noisy_checks(&entry, &git).await;

        let is_local = entry.pending_local.swap(false, Ordering::AcqRel);
        let is_remote_ref = entry.pending_remote_ref.swap(false, Ordering::AcqRel);
        if !is_local && !is_remote_ref && !pending_fallback_resync {
            continue;
        }

        let want_branch = entry.branch_changes_demand.load(Ordering::Acquire) > 0;
        let Ok(status) =
            read_status_with_lock_retry(&git, &entry.canonical_cwd, want_branch, &mut shutdown_rx)
                .await
        else {
            continue;
        };

        if status.is_repo {
            maybe_upgrade_status_watches(&entry, &git, status.has_primary_remote).await;
        }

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
            &git,
            root,
            &status,
            next_bucket,
            initialized,
            prev_paths_digest,
            entry.config.max_stat_baseline_buckets,
        )
        .await;

        let revision_before = status_revision(&entry);
        if is_local {
            // Force revisions on dirty trees even when line counts match. Suppress identical
            // clean snapshots from delayed watcher events such as pre-subscribe macOS FSEvents.
            let force_emit = status.has_working_tree_changes;
            publish_status_update(
                &entry,
                status,
                dirty_batch,
                want_branch,
                VcsStatusUpdateKind::Local,
                force_emit,
            );
        } else if pending_fallback_resync {
            publish_status_update(
                &entry,
                status,
                dirty_batch,
                want_branch,
                VcsStatusUpdateKind::Local,
                false,
            );
        } else {
            publish_status_update(
                &entry,
                status,
                dirty_batch,
                want_branch,
                VcsStatusUpdateKind::Remote,
                false,
            );
        }
        if let Some(scan) = &mut resync {
            // Watcher-driven passes and polls that found a change keep the fast cadence.
            scan.record(!pending_fallback_resync || status_revision(&entry) != revision_before);
        }
    }
}

#[cfg(not(target_os = "linux"))]
async fn handle_linux_dir_event(_entry: &StatusEntry, _git: &Git, _dir_event: ()) {}

#[cfg(target_os = "linux")]
async fn handle_linux_dir_event(entry: &StatusEntry, git: &Git, dir_event: LinuxDirEvent) {
    let repo_paths = entry
        .repo_paths
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    match dir_event {
        LinuxDirEvent::Removed(removed) => {
            let watcher_slot = Arc::clone(&entry.watcher);
            let _ = tokio::task::spawn_blocking(move || {
                let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(bundle) = guard.as_mut() {
                    remove_linux_watches_under(bundle, &removed);
                }
            })
            .await;
        }
        LinuxDirEvent::Created(candidate) => {
            let Some(repo) = repo_paths else {
                return;
            };
            if candidate.starts_with(&repo.git_common_dir) {
                let watcher_slot = Arc::clone(&entry.watcher);
                let degraded = tokio::task::spawn_blocking(move || {
                    let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
                    guard
                        .as_mut()
                        .is_some_and(|bundle| watch_git_metadata(bundle, &repo))
                })
                .await
                .unwrap_or(false);
                if degraded {
                    entry.fallback_resync_needed.store(true, Ordering::Release);
                }
                return;
            }
            let Ok(rel) = candidate.strip_prefix(&repo.worktree_root) else {
                return;
            };
            if rel
                .components()
                .any(|c| matches!(c, Component::Normal(s) if s == ".git"))
            {
                return;
            }
            if let Some(prefix) = first_noisy_dir_prefix(rel) {
                let existing = entry
                    .noisy_dir_policies
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&prefix)
                    .cloned();
                let policy = match existing {
                    Some(p) => p,
                    None => {
                        let resolved =
                            resolve_noisy_dir_policy(git, &repo.worktree_root, &prefix).await;
                        entry
                            .noisy_dir_policies
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(prefix, resolved.clone());
                        resolved
                    }
                };
                if matches!(
                    policy,
                    NoisyDirPolicy::IgnoreAll | NoisyDirPolicy::TrackedOnly { .. }
                ) {
                    return;
                }
            }

            let policies_snapshot = entry
                .noisy_dir_policies
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let watcher_slot = Arc::clone(&entry.watcher);
            let max_dirs = entry.config.max_linux_dir_watches;
            let (installed_any, degraded) = tokio::task::spawn_blocking(move || {
                let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
                let Some(bundle) = guard.as_mut() else {
                    return (false, false);
                };
                let before = bundle.watched_dirs.len();
                let health = watch_linux_worktree_dirs(
                    bundle,
                    &repo.worktree_root,
                    &candidate,
                    &policies_snapshot,
                    max_dirs,
                );
                (bundle.watched_dirs.len() > before, health.degraded)
            })
            .await
            .unwrap_or((false, false));
            if degraded {
                entry.fallback_resync_needed.store(true, Ordering::Release);
                entry.wake.notify_one();
            }
            if installed_any {
                entry.pending_local.store(true, Ordering::Release);
                entry.wake.notify_one();
            }
        }
    }
}

async fn maybe_upgrade_status_watches(entry: &StatusEntry, git: &Git, has_primary_remote: bool) {
    let repo_snapshot = entry
        .repo_paths
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let needs_upgrade = {
        let guard = entry.watcher.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().is_some_and(|b| {
            status_watches_need_upgrade(b, repo_snapshot.as_ref(), has_primary_remote)
        })
    };
    if !needs_upgrade {
        return;
    }
    let Some(repo) = resolve_repo_paths(git, &entry.canonical_cwd).await else {
        return;
    };
    *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = Some(repo.clone());
    let policies = resolve_initial_noisy_policies(
        git,
        &repo.worktree_root,
        entry.config.max_linux_dir_watches,
    )
    .await;
    *entry
        .noisy_dir_policies
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = policies.clone();

    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical = entry.canonical_cwd.clone();
    let max_dirs = entry.config.max_linux_dir_watches;
    let degraded = tokio::task::spawn_blocking(move || {
        let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
        let Some(bundle) = guard.as_mut() else {
            return false;
        };
        if !bundle.watching_repo {
            install_status_watches(bundle, &canonical, Some(&repo), &policies, max_dirs).degraded
        } else {
            watch_git_metadata(bundle, &repo)
        }
    })
    .await
    .unwrap_or(false);
    if degraded {
        entry.fallback_resync_needed.store(true, Ordering::Release);
    }
}

pub(super) async fn run_upstream_poller(
    entry: Arc<StatusEntry>,
    git: Git,
    upstream_fetcher: Arc<UpstreamFetchCoordinator>,
    mut interval_rx: watch::Receiver<u32>,
    mut shutdown_rx: watch::Receiver<bool>,
    #[cfg(test)] ticks: Arc<AtomicU64>,
) {
    wait_ready(&entry.ready_rx).await;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let interval_ms = *interval_rx.borrow_and_update();
        if interval_ms == 0 {
            tokio::select! {
                res = interval_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    continue;
                }
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
        }

        let delay = Duration::from_millis(u64::from(interval_ms.max(MIN_AUTO_FETCH_INTERVAL_MS)));
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            res = interval_rx.changed() => {
                if res.is_err() {
                    break;
                }
                continue;
            }
            _ = wait_shutdown(&mut shutdown_rx) => break,
        }

        if *shutdown_rx.borrow() || *interval_rx.borrow() == 0 {
            continue;
        }

        let might_have_remote = {
            let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            snap.last_status
                .as_ref()
                .is_none_or(|s| s.is_repo && s.has_primary_remote)
        };
        if !might_have_remote {
            continue;
        }

        #[cfg(test)]
        ticks.fetch_add(1, Ordering::AcqRel);

        let outcome = upstream_fetcher
            .refresh_for_cwd(&git, &entry.canonical_cwd)
            .await;
        if outcome == UpstreamRefreshOutcome::Updated && !*shutdown_rx.borrow() {
            let want_branch = entry.branch_changes_demand.load(Ordering::Acquire) > 0;
            if let Ok(status) = read_status_with_lock_retry(
                &git,
                &entry.canonical_cwd,
                want_branch,
                &mut shutdown_rx,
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
                    &git,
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
    }
}

pub(super) async fn run_branch_debouncer(
    entry: Arc<BranchEntry>,
    git: Git,
    ready_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let initial_repo = resolve_repo_paths(&git, &entry.canonical_cwd).await;
    *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = initial_repo.clone();

    let canonical_for_cb = entry.canonical_cwd.clone();
    let repo_for_cb = Arc::clone(&entry.repo_paths);
    let pending = Arc::clone(&entry.pending);
    let wake = Arc::clone(&entry.wake);
    let watcher_events = Arc::clone(&entry.watcher_events);
    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical_for_setup = entry.canonical_cwd.clone();
    let repo_for_setup = initial_repo.clone();
    #[cfg(test)]
    let force_fail = entry.config.force_watcher_init_failure;
    #[cfg(not(test))]
    let force_fail = false;

    let degraded = tokio::task::spawn_blocking(move || {
        if force_fail {
            return true;
        }
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                pending.store(true, Ordering::Release);
                wake.notify_one();
                return;
            };
            watcher_events.fetch_add(1, Ordering::AcqRel);
            let repo_guard = repo_for_cb.lock().unwrap_or_else(|p| p.into_inner());
            let hit = classify_branch_event(&event, &canonical_for_cb, repo_guard.as_ref());
            drop(repo_guard);
            if hit {
                pending.store(true, Ordering::Release);
                wake.notify_one();
            }
        });
        let Ok(watcher) = watcher else {
            return true;
        };
        let mut bundle = WatcherBundle {
            watcher,
            #[cfg(target_os = "linux")]
            watched_dirs: HashSet::new(),
            #[cfg(target_os = "linux")]
            linux_cap_hit: false,
            watching_repo: false,
            watching_refs_heads: false,
            watching_refs_remotes: false,
            watching_reftable: false,
        };
        let degraded =
            install_branch_watches(&mut bundle, &canonical_for_setup, repo_for_setup.as_ref());
        *watcher_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(bundle);
        degraded
    })
    .await
    .unwrap_or(true);

    entry
        .fallback_resync_needed
        .store(degraded, Ordering::Release);
    let _ = ready_tx.send(true);

    let mut active_resync_period: Option<Duration> = None;
    let mut resync: Option<AdaptiveScanLoop> = None;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let desired_period = entry
            .fallback_resync_needed
            .load(Ordering::Acquire)
            .then_some(entry.config.degraded_resync_interval);
        if desired_period != active_resync_period {
            active_resync_period = desired_period;
            resync = desired_period.map(|period| resync_scan(period, true));
        }

        let mut polled = false;
        if !entry.pending.load(Ordering::Acquire) {
            tokio::select! {
                _ = entry.wake.notified() => {}
                () = next_resync(&mut resync) => {
                    polled = true;
                }
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
        }
        if !polled {
            tokio::select! {
                _ = tokio::time::sleep(LOCAL_DEBOUNCE) => {}
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
            if !entry.pending.swap(false, Ordering::AcqRel) {
                continue;
            }
        } else {
            entry.pending.store(false, Ordering::Release);
        }

        let Ok(branch) = read_current_branch(&git, &entry.canonical_cwd).await else {
            continue;
        };
        if branch.is_repo {
            let needs_upgrade = entry
                .watcher
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|b| !b.watching_repo);
            if needs_upgrade
                && let Some(repo) = resolve_repo_paths(&git, &entry.canonical_cwd).await
            {
                *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = Some(repo.clone());
                let watcher_slot = Arc::clone(&entry.watcher);
                let canonical = entry.canonical_cwd.clone();
                let upgrade_degraded = tokio::task::spawn_blocking(move || {
                    watcher_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_mut()
                        .is_some_and(|bundle| {
                            install_branch_watches(bundle, &canonical, Some(&repo))
                        })
                })
                .await
                .unwrap_or(false);
                if upgrade_degraded {
                    entry.fallback_resync_needed.store(true, Ordering::Release);
                }
            }
        }
        let changed = {
            let mut snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            if snap.last_branch.as_ref() != Some(&branch) {
                snap.generation = snap.generation.saturating_add(1).max(1);
                snap.last_branch = Some(branch.clone());
                true
            } else {
                false
            }
        };
        if changed {
            let _ = entry.updates.send(branch);
        }
        if let Some(scan) = &mut resync {
            // Watcher-driven passes and polls that found a change keep the fast cadence.
            scan.record(!polled || changed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn stale_index_lock_status_read_stops_after_bounded_retries() {
        let (_tx, mut shutdown_rx) = watch::channel(false);
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_ref = Arc::clone(&attempts);
        let res = tokio::time::timeout(
            Duration::from_millis(250),
            retry_status_read(&mut shutdown_rx, Duration::from_millis(1), move || {
                attempts_ref.fetch_add(1, Ordering::SeqCst);
                async {
                    Err::<(), _>(GitActionError::Precondition(
                        "Git index is locked by another process".into(),
                    ))
                }
            }),
        )
        .await
        .expect("stale index.lock retry must terminate within bound");
        assert!(matches!(res, Err(GitActionError::Precondition(_))));
        assert_eq!(attempts.load(Ordering::SeqCst), MAX_INDEX_LOCK_RETRIES + 1);
    }
}
