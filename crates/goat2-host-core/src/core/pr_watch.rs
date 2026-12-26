//! Persistent pull request watches. Polling and wake wording are ported from GOAT 1's
//! PullRequestWatchReactor.ts and pullRequestWatch.ts at aff016ec4486.
//!
//! A watch update never reaches a thread while its turn runs: the thread's actor refuses it
//! ([HELD]), the update stays pending here (a newer state of the same PR replaces it), and the
//! thread gets all its pending updates as one input when it is idle again ([batch]).
mod batch;
mod reads;
pub mod register;
use super::{
    Host,
    actor::{Msg, NewInput},
    commands,
};
use crate::api::Reason;
use crate::core::commands::Refused;
use crate::forge::protocol::PullRequestActivity;
pub use batch::{BUSY, HELD, SPLIT, flush_soon, is_block};
use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, PullRequestDetail, PullRequestRef, PullRequestState,
    ThreadId,
};
#[cfg(test)]
use goat2_contracts::{PullRequestCheckStatus, PullRequestMergeability};
#[cfg(any(test, feature = "test-support"))]
pub use reads::sweep_at;
pub use reads::{ReadState, sweep};
#[cfg(test)]
use register::unregister_without_caller;
pub use register::{NewLink, Undo, unregister, watching};
pub use register::{register_ui, unlink_thread_pr_and_unwatch, unregister_ui};
// The pure watch model, cursor, change detection and update composition live in goat2-host-forge
// (Wave F).
#[cfg(test)]
use goat2_host_forge::pr_watch::changes::{
    MAX_RETAINED_BYTES, RetainedEvent, WatchChanges, add_no_checks, changes_with_policy,
    comment_wake_count, context_bytes, remember_context,
};
#[cfg(test)]
use goat2_host_forge::pr_watch::cursor::{approval_change, gate};
use goat2_host_forge::pr_watch::cursor::{
    approval_check_states, approval_read_due, complete, cursor,
};
use goat2_host_forge::pr_watch::delivery::PROGRESS_NOTE;
#[cfg(test)]
use goat2_host_forge::pr_watch::model::Cursor;
use goat2_host_forge::pr_watch::model::INTERVAL;
use goat2_host_forge::pr_watch::model::{
    Pending, Watch, build_card_states, cancel_ids, compute_checks_pending, same, wake_ids,
};
pub use goat2_host_forge::pr_watch::model::{WatchCardState, eligible};
use goat2_host_forge::pr_watch::update::{Applied, next_update};
#[cfg(test)]
use std::collections::BTreeSet;
#[cfg(test)]
use std::time::Duration;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const READ_FAILURE_LIMIT: u32 = 8;
const FILE: &str = "pr-watches.json";

pub(crate) fn load_card_states(data_dir: &Path) -> HashMap<ThreadId, Vec<WatchCardState>> {
    read(&data_dir.join(FILE))
        .map(|watches| build_card_states(&watches))
        .unwrap_or_default()
}
#[cfg(test)]
mod tests;

fn save_and_sync(host: &Host, watches: &[Watch]) -> std::io::Result<()> {
    save(&path(host), watches)?;
    *host
        .inner
        .forge
        .lock_pr_watch_cache()
        .expect("pr watch cache") = build_card_states(watches);
    Ok(())
}

pub fn read(path: &Path) -> std::io::Result<Vec<Watch>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
pub fn save(path: &Path, watches: &[Watch]) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    write_faults::check(path)?;
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| std::io::Error::other("invalid watch path"))?,
    )?;
    let tmp = path.with_extension(format!("json.tmp.{}", crate::util::new_id("w")));
    let data = serde_json::to_vec(watches).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, data)?;
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(error);
    }
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
pub use goat2_host_ports::core::pr_watch_write_faults as write_faults;
fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

async fn remove_generation(host: &Host, generation: &str) -> std::io::Result<()> {
    let removed_thread = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        let mut watches = read(&path(host))?;
        let removed_thread = watches
            .iter()
            .find(|w| w.generation == generation)
            .map(|w| w.thread_id.clone());
        let before = watches.len();
        watches.retain(|w| w.generation != generation);
        if watches.len() != before {
            save_and_sync(host, &watches)?;
            removed_thread
        } else {
            None
        }
    };
    if let Some(tid) = removed_thread {
        host.forge().bump_refresh_epoch();
        host.refresh_pr_card(&tid);
    }
    Ok(())
}

/// The watches (their generations) whose updates the input `id` brings to `thread`.
pub fn carried_by(host: &Host, thread: &ThreadId, id: &str) -> Vec<String> {
    let watches = read(&path(host)).unwrap_or_default();
    (watches.into_iter())
        .filter(|w| &w.thread_id == thread)
        .filter(|w| w.pending.as_ref().is_some_and(|p| p.delivery() == id))
        .map(|w| w.generation)
        .collect()
}

// Caller holds pr_watch_lock across admission, so unwatch cannot race the check.
pub fn pending_wake(host: &Host, thread: &ThreadId, id: &str) -> std::io::Result<bool> {
    let watches = read(&path(host))?;
    let carried: Vec<&Pending> = watches
        .iter()
        .filter(|w| &w.thread_id == thread)
        .filter_map(|w| w.pending.as_ref())
        .filter(|p| p.delivery() == id)
        .collect();
    Ok(!carried.is_empty()
        && carried
            .iter()
            .all(|p| p.batch_of.is_none_or(|of| of == carried.len())))
}

pub(crate) async fn end_thread(host: &Host, thread: &ThreadId) -> std::io::Result<Vec<String>> {
    let (changed, ids) = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        let mut watches = read(&path(host))?;
        let before = watches.len();
        let ids = watches
            .iter()
            .filter(|w| &w.thread_id == thread)
            .flat_map(wake_ids)
            .collect();
        watches.retain(|w| &w.thread_id != thread);
        let changed = watches.len() != before;
        if changed {
            save_and_sync(host, &watches)?;
        }
        (changed, ids)
    };
    if changed {
        host.forge().bump_refresh_epoch();
        host.refresh_pr_card(thread);
    }
    Ok(ids)
}

async fn snapshot(
    host: &Host,
    cwd: &Path,
    pr: &PullRequestRef,
) -> Result<(PullRequestDetail, PullRequestActivity, Option<u32>), String> {
    let (_, detail) = host
        .forge()
        .pull_request_get(cwd.to_owned(), pr.clone(), true, true)
        .await
        .map_err(|e| e.to_string())?;
    let detail = detail.ok_or_else(|| "forge returned no pull request detail".to_owned())?;
    let activity = host
        .forge()
        .pull_request_activity(cwd.to_owned(), pr.clone())
        .await
        .map_err(|e| e.to_string())?;
    let approvals = workflow_approvals(host, cwd, pr).await;
    Ok((detail, activity, approvals))
}

async fn workflow_approvals(host: &Host, cwd: &Path, pr: &PullRequestRef) -> Option<u32> {
    host.forge()
        .pull_request_capabilities(cwd.to_owned(), pr.clone())
        .await
        .ok()
        .and_then(|result| result.workflow_approvals_required)
}
#[cfg(test)]
pub async fn poll_approvals<F, Fut>(
    watch: &Watch,
    detail: &PullRequestDetail,
    read: F,
) -> Option<u32>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<u32>>,
{
    if approval_read_due(watch, detail) {
        read().await
    } else {
        watch
            .pending
            .as_ref()
            .map_or(&watch.cursor, |pending| &pending.cursor)
            .workflow_approvals_required
    }
}

#[cfg(test)]
pub fn changes(
    w: &Watch,
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    next: &Cursor,
) -> Result<Vec<String>, String> {
    Ok(changes_with_policy(w, detail, activity, next, &Default::default(), true)?.react)
}

/// Reads one watch's state into its pending update. Nothing is sent here: [batch::flush] sends
/// a thread's pending updates together once the thread is idle. A pending update that waits
/// (its turn is still running) is rebuilt from the last delivered state on each read, so the
/// newest state of the PR replaces it.
async fn apply(
    host: &Host,
    original: &Watch,
    detail: Option<PullRequestDetail>,
    activity: Option<PullRequestActivity>,
    approvals: Option<u32>,
) -> Result<(), String> {
    let Some(detail) = detail else {
        return Ok(());
    };
    let _lock = host.inner.forge.lock_pr_watch().await;
    let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
    let Some(index) = watches
        .iter()
        .position(|w| w.generation == original.generation)
    else {
        return Ok(());
    };
    let thread_id = watches[index].thread_id.clone();
    let applied = next_update(
        &mut watches[index],
        &detail,
        &activity,
        approvals,
        || host.inner.settings.get().pull_request_watch_policy,
        || host.store().card(&thread_id).map(|card| card.updated_at),
    )?;
    if applied == Applied::Untouched {
        return Ok(());
    }
    save_and_sync(host, &watches).map_err(|e| e.to_string())?;
    drop(_lock);
    host.refresh_pr_card(&original.thread_id);
    Ok(())
}
pub(crate) fn start(host: &Host) {
    let weak = std::sync::Arc::downgrade(&host.inner);
    let task = tokio::spawn(async move {
        let mut interval = goat2_host_kit::util::interval_after(INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let Some(inner) = weak.upgrade() else {
                break;
            };
            if let Err(error) = sweep(&Host { inner }).await {
                tracing::warn!(%error, "pull request watch sweep failed");
            }
        }
    });
    host.track(&task);
}
