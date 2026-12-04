//! Background debouncer and lifecycle-bound upstream poller tasks for [`super::vcs_broadcaster`].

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
use notify::{Event, EventKind};
use tokio::sync::{mpsc, watch};

use crate::worktree::git::Git;

use super::git_actions::isolated_fetch::{UpstreamFetchCoordinator, UpstreamRefreshOutcome};
use super::git_actions::{GitActionError, GitStatusOptions, read_git_status_with_options};
use super::vcs_broadcaster::{BranchEntry, StatusEntry, VcsStatusUpdate};
use super::vcs_watcher::{
    WatchEventClass, WatcherBundle, classify_branch_event, classify_status_event,
    install_branch_watches, install_status_watches, read_current_branch, resolve_repo_paths,
    watch_git_metadata,
};
#[cfg(target_os = "linux")]
use super::vcs_watcher::{is_ignored_worktree_component, watch_linux_worktree_dirs};

const LOCAL_DEBOUNCE: Duration = Duration::from_millis(80);
const INDEX_LOCK_RETRY_BASE: Duration = Duration::from_millis(200);
const INDEX_LOCK_RETRY_MAX: Duration = Duration::from_secs(30);
const MIN_AUTO_FETCH_INTERVAL_MS: u32 = 100;
const WINDOWS_RESYNC_INTERVAL: Duration = Duration::from_secs(30);

pub(super) async fn wait_ready(ready_rx: &watch::Receiver<bool>) {
    let mut rx = ready_rx.clone();
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            break;
        }
    }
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
    included_branch_changes: bool,
    kind: VcsStatusUpdateKind,
    force_emit: bool,
) {
    let update = {
        let mut snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
        let changed = snap.last_status.as_ref() != Some(&status)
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

pub(super) async fn read_status_with_lock_retry(
    git: &Git,
    canonical_cwd: &Path,
    include_branch_changes: bool,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<GitStatusResult, GitActionError> {
    let mut delay = INDEX_LOCK_RETRY_BASE;
    loop {
        match read_git_status_with_options(
            git,
            canonical_cwd,
            GitStatusOptions {
                include_branch_changes,
            },
        )
        .await
        {
            Ok(status) => return Ok(status),
            Err(GitActionError::Precondition(msg))
                if msg.to_ascii_lowercase().contains("index is locked") =>
            {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = wait_shutdown(shutdown_rx) => {
                        return Err(GitActionError::Precondition(msg));
                    }
                }
                delay = (delay * 2).min(INDEX_LOCK_RETRY_MAX);
            }
            Err(other) => return Err(other),
        }
    }
}

pub(super) async fn run_status_debouncer(
    entry: Arc<StatusEntry>,
    git: Git,
    ready_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
    new_dir_tx: mpsc::Sender<PathBuf>,
    mut new_dir_rx: mpsc::Receiver<PathBuf>,
) {
    let initial_repo = resolve_repo_paths(&git, &entry.canonical_cwd).await;
    *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = initial_repo.clone();

    let canonical_for_cb = entry.canonical_cwd.clone();
    let repo_for_cb = Arc::clone(&entry.repo_paths);
    let pending_local = Arc::clone(&entry.pending_local);
    let pending_remote_ref = Arc::clone(&entry.pending_remote_ref);
    let wake = Arc::clone(&entry.wake);
    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical_for_setup = entry.canonical_cwd.clone();
    let repo_for_setup = initial_repo.clone();

    let _ = tokio::task::spawn_blocking(move || {
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                pending_local.store(true, Ordering::Release);
                wake.notify_one();
                return;
            };
            let repo_guard = repo_for_cb.lock().unwrap_or_else(|p| p.into_inner());
            let class = classify_status_event(&event, &canonical_for_cb, repo_guard.as_ref());
            if cfg!(target_os = "linux")
                && matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
                )
            {
                for p in &event.paths {
                    let _ = new_dir_tx.try_send(p.clone());
                }
            }
            drop(repo_guard);
            match class {
                WatchEventClass::Local => {
                    pending_local.store(true, Ordering::Release);
                    wake.notify_one();
                }
                WatchEventClass::RemoteRef => {
                    pending_remote_ref.store(true, Ordering::Release);
                    wake.notify_one();
                }
                WatchEventClass::Ignore => {}
            }
        })
        .ok();
        if let Some(watcher) = watcher {
            let mut bundle = WatcherBundle {
                watcher,
                #[cfg(target_os = "linux")]
                watched_dirs: HashSet::new(),
                watching_repo: false,
                watching_refs_heads: false,
                watching_refs_remotes: false,
                watching_reftable: false,
            };
            install_status_watches(&mut bundle, &canonical_for_setup, repo_for_setup.as_ref());
            *watcher_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(bundle);
        }
    })
    .await;
    let _ = ready_tx.send(true);

    let mut windows_resync = if cfg!(windows) {
        Some(tokio::time::interval(WINDOWS_RESYNC_INTERVAL))
    } else {
        None
    };
    if let Some(interval) = &mut windows_resync {
        interval.tick().await;
    }

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        if !entry.pending_local.load(Ordering::Acquire)
            && !entry.pending_remote_ref.load(Ordering::Acquire)
        {
            tokio::select! {
                _ = entry.wake.notified() => {}
                Some(candidate) = new_dir_rx.recv() => {
                    maybe_watch_new_dirs(&entry, candidate).await;
                    continue;
                }
                _ = async {
                    match &mut windows_resync {
                        Some(interval) => { interval.tick().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    entry.pending_remote_ref.store(true, Ordering::Release);
                }
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
        }

        let debounce = tokio::time::sleep(LOCAL_DEBOUNCE);
        tokio::pin!(debounce);
        loop {
            tokio::select! {
                _ = &mut debounce => break,
                Some(candidate) = new_dir_rx.recv() => {
                    maybe_watch_new_dirs(&entry, candidate).await;
                }
                _ = wait_shutdown(&mut shutdown_rx) => return,
            }
        }

        let is_local = entry.pending_local.swap(false, Ordering::AcqRel);
        let is_remote_ref = entry.pending_remote_ref.swap(false, Ordering::AcqRel);
        if !is_local && !is_remote_ref {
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

        if is_local {
            publish_status_update(
                &entry,
                status,
                want_branch,
                VcsStatusUpdateKind::Local,
                true,
            );
        } else {
            publish_status_update(
                &entry,
                status,
                want_branch,
                VcsStatusUpdateKind::Remote,
                false,
            );
        }
    }
}

async fn maybe_watch_new_dirs(entry: &StatusEntry, candidate: PathBuf) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (entry, candidate);
    }
    #[cfg(target_os = "linux")]
    {
        let watcher_slot = Arc::clone(&entry.watcher);
        let repo_paths = entry
            .repo_paths
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let installed_any = tokio::task::spawn_blocking(move || {
            let Some(repo) = repo_paths else {
                return false;
            };
            let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
            let Some(bundle) = guard.as_mut() else {
                return false;
            };
            if candidate.starts_with(&repo.git_common_dir) {
                watch_git_metadata(bundle, &repo);
                return false;
            }
            let Ok(rel) = candidate.strip_prefix(&repo.worktree_root) else {
                return false;
            };
            if rel.components().any(|c| {
                matches!(c, Component::Normal(s) if s.to_str().is_some_and(is_ignored_worktree_component))
            }) {
                return false;
            }
            let before = bundle.watched_dirs.len();
            watch_linux_worktree_dirs(bundle, &candidate);
            bundle.watched_dirs.len() > before
        })
        .await
        .unwrap_or(false);
        if installed_any {
            entry.pending_local.store(true, Ordering::Release);
            entry.wake.notify_one();
        }
    }
}

async fn maybe_upgrade_status_watches(entry: &StatusEntry, git: &Git, has_primary_remote: bool) {
    let needs_upgrade = {
        let guard = entry.watcher.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().is_some_and(|b| {
            !b.watching_repo
                || !b.watching_refs_heads
                || (has_primary_remote && !b.watching_refs_remotes)
        })
    };
    if !needs_upgrade {
        return;
    }
    let Some(repo) = resolve_repo_paths(git, &entry.canonical_cwd).await else {
        return;
    };
    *entry.repo_paths.lock().unwrap_or_else(|p| p.into_inner()) = Some(repo.clone());
    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical = entry.canonical_cwd.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let mut guard = watcher_slot.lock().unwrap_or_else(|p| p.into_inner());
        let Some(bundle) = guard.as_mut() else {
            return;
        };
        if !bundle.watching_repo {
            install_status_watches(bundle, &canonical, Some(&repo));
        } else {
            watch_git_metadata(bundle, &repo);
        }
    })
    .await;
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
                publish_status_update(
                    &entry,
                    status,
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
    let watcher_slot = Arc::clone(&entry.watcher);
    let canonical_for_setup = entry.canonical_cwd.clone();
    let repo_for_setup = initial_repo.clone();

    let _ = tokio::task::spawn_blocking(move || {
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                pending.store(true, Ordering::Release);
                wake.notify_one();
                return;
            };
            let repo_guard = repo_for_cb.lock().unwrap_or_else(|p| p.into_inner());
            let hit = classify_branch_event(&event, &canonical_for_cb, repo_guard.as_ref());
            drop(repo_guard);
            if hit {
                pending.store(true, Ordering::Release);
                wake.notify_one();
            }
        })
        .ok();
        if let Some(watcher) = watcher {
            let mut bundle = WatcherBundle {
                watcher,
                #[cfg(target_os = "linux")]
                watched_dirs: HashSet::new(),
                watching_repo: false,
                watching_refs_heads: false,
                watching_refs_remotes: false,
                watching_reftable: false,
            };
            install_branch_watches(&mut bundle, &canonical_for_setup, repo_for_setup.as_ref());
            *watcher_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(bundle);
        }
    })
    .await;
    let _ = ready_tx.send(true);

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        if !entry.pending.load(Ordering::Acquire) {
            tokio::select! {
                _ = entry.wake.notified() => {}
                _ = wait_shutdown(&mut shutdown_rx) => break,
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(LOCAL_DEBOUNCE) => {}
            _ = wait_shutdown(&mut shutdown_rx) => break,
        }
        if !entry.pending.swap(false, Ordering::AcqRel) {
            continue;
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
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(bundle) = watcher_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_mut()
                    {
                        install_branch_watches(bundle, &canonical, Some(&repo));
                    }
                })
                .await;
            }
        }
        let changed = {
            let mut last = entry.last_branch.lock().unwrap_or_else(|p| p.into_inner());
            if last.as_ref() != Some(&branch) {
                *last = Some(branch.clone());
                true
            } else {
                false
            }
        };
        if changed {
            let _ = entry.updates.send(branch);
        }
    }
}
