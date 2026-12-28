//! Host-wide linked pull request refresh for the PR sync (RL-C4). Every due thread's linked pull
//! requests go to the forge in one [ForgeHost::refresh_linked_batch]: fingerprints are batched per
//! forge host and credential, the same pull request is asked and read once, and each read is
//! applied to every thread that links it. Each thread keeps its own due time, error backoff and
//! result (`run_batch`). The upstream version reads linked pull requests per project and pull request across
//! threads (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:558-566,821-845` @
//! e4cf750abd).
//!
//! [ForgeHost::refresh_linked_batch]: crate::forge::host::ForgeHost::refresh_linked_batch
use std::path::PathBuf;

use futures_util::stream::{self, StreamExt};
use goat2_contracts::{PullRequestState, PullRequestSummary, ThreadCard, ThreadId};

use super::{Host, Parts, SYNC_CONCURRENCY, finish, is_syncable_card};
use crate::forge::host::{LinkedRefresh, LinkedRefreshRequest};

/// Refresh the open linked pull requests of `threads` in one batch and apply each answer to its
/// thread (card refresh, merge settlement). Threads without a card or not syncable are left out.
pub(super) async fn sync_linked(host: &Host, threads: &[ThreadId]) -> Vec<(ThreadId, Parts)> {
    if threads.is_empty() || !host.forge().serves_forge() {
        return Vec::new();
    }
    let syncable: Vec<ThreadCard> = threads
        .iter()
        .filter_map(|id| host.inner.store.card(id))
        .filter(is_syncable_card)
        .collect();
    let cards: Vec<(ThreadCard, Vec<(PathBuf, PullRequestSummary)>)> =
        stream::iter(syncable.into_iter().map(|card| {
            let host = host.clone();
            async move {
                let cwd = goat2_host_worktree::thread_cwd::resolve_thread_cwd_in_background(&card)
                    .await
                    .ok()
                    .map(PathBuf::from);
                // A link stored with a folder that is not on this host (written before links
                // checked their folder, or by another machine) refreshes through the host's own
                // credential context, and the refreshed summary stores that folder instead.
                let mut linked = Vec::new();
                for entry in host.forge().linked_thread_prs(&card.id) {
                    let stored = if entry.cwd.as_os_str().is_empty() {
                        cwd.clone().unwrap_or_default()
                    } else {
                        entry.cwd
                    };
                    let fetch_cwd = host.forge().background_context_cwd(&stored).await;
                    linked.push((fetch_cwd, entry.summary));
                }
                (card, linked)
            }
        }))
        .buffered(SYNC_CONCURRENCY)
        .collect()
        .await;
    let requests = cards
        .iter()
        .map(|(card, linked)| LinkedRefreshRequest {
            thread: card.id.clone(),
            entries: linked.clone(),
            // Automatic (a sweep or a turn end): only changes are read.
            explicit: false,
        })
        .collect();
    let refreshed = host.forge().refresh_linked_batch(requests).await;
    let mut out = Vec::with_capacity(cards.len());
    for ((card, linked), results) in cards.into_iter().zip(refreshed) {
        let parts = apply(host, &card.id, linked, results).await;
        out.push((card.id, parts));
    }
    out
}

/// Store one thread's refreshed summaries: open -> merged/closed, checks, review decision and
/// mergeability reach its ThreadCard without a UI click.
async fn apply(
    host: &Host,
    thread: &ThreadId,
    linked: Vec<(PathBuf, PullRequestSummary)>,
    results: Vec<LinkedRefresh>,
) -> Parts {
    let mut parts = Parts::default();
    let mut terminal = false;
    for ((fetch_cwd, cached), result) in linked.into_iter().zip(results) {
        let LinkedRefresh::Read(result) = result else {
            continue;
        };
        match result {
            Ok(summary) => {
                let was_open = cached.state == PullRequestState::Open;
                let is_terminal = matches!(
                    summary.state,
                    PullRequestState::Merged | PullRequestState::Closed
                );
                let updated = {
                    let _watch_guard = host.inner.forge.lock_pr_watch().await;
                    host.forge()
                        .update_linked_pr_summary(thread, fetch_cwd, summary)
                };
                if updated {
                    parts.changed = true;
                    if was_open && is_terminal {
                        terminal = true;
                    }
                } else if is_terminal {
                    terminal = true;
                }
            }
            Err(crate::forge::host::ForgeHostError::Unavailable(_)) => {}
            Err(err) => {
                tracing::debug!(
                    thread = %thread,
                    pr = cached.number.get(),
                    error = %err,
                    "headless PR snapshot refresh failed"
                );
                if parts.refresh_err.is_none() {
                    parts.refresh_err = Some(err.to_string());
                }
            }
        }
    }
    if parts.changed || terminal {
        finish(host, thread, parts.changed, terminal).await;
    }
    parts
}
