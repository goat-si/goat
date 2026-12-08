//! Which forge reads a pull request watch sweep makes, ported from GOAT 1 / v1
//! PullRequestWatchReactor.ts (`planRead`, `readGroup`, `pass`). Every watch of one pull request
//! shares one read; one batched fingerprint request ([ForgeHost::pull_request_watch_fingerprints])
//! tells which pull requests changed (a fingerprint a linked refresh fetched under the same
//! credential in the last minute answers without a request); detail is read only when the status part changed (or a checks
//! deadline is due) and activity only when the remarks part changed or
//! [FINGERPRINT_REREAD_MS] passed; at most [GROUP_READS] pull requests are read at once; and a rate
//! limit stops the sweep until its reset. When GitHub gives no fingerprint (a null alias or a failed
//! fingerprint read) a quiet pull request is read again after [QUIET_REREAD_MS]; forges that offer
//! no fingerprint keep a full read on every sweep.
//!
//! What was last read is kept in memory ([ReadState]): a quiet sweep writes nothing, and the first
//! sweep after a restart reads every pull request once.
//!
//! [ForgeHost::pull_request_watch_fingerprints]: crate::forge::host::ForgeHost::pull_request_watch_fingerprints
use super::Host;
use super::{
    INTERVAL, PROGRESS_NOTE, Pending, READ_FAILURE_LIMIT, Watch, apply, approval_read_due, batch,
    complete, eligible, path, read, remove_generation, save_and_sync, workflow_approvals,
};
use crate::forge::host::ForgeHostError;
use crate::forge::protocol::{PullRequestActivity, WatchFingerprintRead};
use futures_util::StreamExt as _;
use goat2_contracts::{
    PullRequestCheckStatus, PullRequestMergeability, PullRequestState, ThreadId,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

/// Without a fingerprint, a quiet pull request is read again after this long (v1 `QUIET_REREAD_MS`).
pub(super) const QUIET_REREAD_MS: i64 = 10 * 60_000;
/// Activity is read again after this long although the fingerprint did not change: it misses edits
/// inside review threads (v1 `FINGERPRINT_REREAD_MS`).
pub(super) const FINGERPRINT_REREAD_MS: i64 = 30 * 60_000;
/// The no-checks notice is due this long after a head with no checks (apply's 15 minutes).
const NO_CHECKS_MS: i64 = 15 * 60_000;
/// Pull requests read at once in one sweep (v1 `concurrency: 4`).
pub(super) const GROUP_READS: usize = 4;
/// Watch folders checked at once in a sweep (each check is bounded by the folder probe gate,
/// which also caps probes of one folder and of the whole host).
const FOLDER_CHECKS: usize = 8;

/// What the sweeps last read, per watch generation, and how long a rate limit pauses them.
#[derive(Debug, Default)]
pub(crate) struct ReadState {
    last: HashMap<String, LastRead>,
    paused_until_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LastRead {
    /// When activity was last read completely (or the first read, if it never was).
    at_ms: i64,
    /// The linked summary when this was read, for pull requests without a fingerprint.
    snapshot: String,
    /// Checks still ran or mergeability was unknown (v1 `inFlight`).
    in_flight: bool,
    /// The forge reported no or placeholder check data: the fingerprint cannot tell when it fills in.
    checks_incomplete: bool,
    remarks_complete: bool,
    status: Option<String>,
    remarks: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ReadPlan {
    detail: bool,
    activity: bool,
}

/// Nothing on the forge changes when the no-checks deadline passes, so it alone prompts a read.
fn checks_due(watch: &Watch, now: i64) -> bool {
    watch.checks_pending.is_none()
        || (!watch.no_checks_reported
            && watch
                .checks_waiting_since_ms
                .is_some_and(|since| now.saturating_sub(since) >= NO_CHECKS_MS))
}

/// v1 `planRead`.
fn plan(
    watch: &Watch,
    last: Option<&LastRead>,
    fingerprint: &WatchFingerprintRead,
    snapshot: &str,
    now: i64,
) -> ReadPlan {
    let full = ReadPlan {
        detail: true,
        activity: true,
    };
    let Some(last) = last else {
        return full;
    };
    let due = checks_due(watch, now);
    let fingerprint = match fingerprint {
        // A forge without fingerprints (not GitHub) keeps its reads on every sweep.
        WatchFingerprintRead::NotOffered => return full,
        WatchFingerprintRead::Missing => None,
        WatchFingerprintRead::Found(fingerprint) => Some(fingerprint),
    };
    let Some(fingerprint) = fingerprint else {
        let read = last.in_flight
            || !last.remarks_complete
            || last.snapshot != snapshot
            || now.saturating_sub(last.at_ms) >= QUIET_REREAD_MS;
        return ReadPlan {
            detail: read || due,
            activity: read,
        };
    };
    let activity = last.remarks.as_deref() != Some(fingerprint.remarks.as_str())
        || !last.remarks_complete
        || now.saturating_sub(last.at_ms) >= FINGERPRINT_REREAD_MS;
    ReadPlan {
        detail: activity
            || due
            || last.status.as_deref() != Some(fingerprint.status.as_str())
            || last.checks_incomplete,
        activity,
    }
}

/// The watch's linked pull request as other host reads last saw it (v1 `snapshotFingerprint`).
fn snapshot(host: &Host, watch: &Watch) -> String {
    host.forge()
        .linked_thread_prs(&watch.thread_id)
        .into_iter()
        .find(|link| {
            let summary = &link.summary;
            summary.number == watch.pr.number
                && summary.host.eq_ignore_ascii_case(&watch.pr.host)
                && summary
                    .repository
                    .eq_ignore_ascii_case(&watch.pr.repository)
        })
        .map(|link| {
            let s = link.summary;
            serde_json::to_string(&(
                s.state,
                s.updated_at,
                s.checks_state,
                s.mergeability,
                s.rebase_required,
                s.review_decision,
                s.is_draft,
            ))
            .expect("summary fields are serializable")
        })
        .unwrap_or_default()
}

/// A final update, one on its way to the thread, or one an older build wrote is only sent.
fn readable(watch: &Watch) -> bool {
    !watch
        .pending
        .as_ref()
        .is_some_and(|p| p.ended || p.batch.is_some() || p.base.is_none())
}

/// One pull request's watches share one read. That keeps credentials apart: the forge resolves a
/// read's credential from the forge host alone (`ForgeHost::resolve_credential_source`), so every
/// watch of one pull request reads under the same credential, and the fingerprint call resolves
/// and checks it per target before batching or reusing anything.
fn group_key(watch: &Watch) -> (String, String, u32) {
    (
        watch.pr.host.to_ascii_lowercase(),
        watch.pr.repository.to_ascii_lowercase(),
        watch.pr.number.get(),
    )
}

#[derive(Clone, Debug)]
pub(super) enum PollError {
    Read(String),
    RateLimited(Option<u64>),
    Delivery(String),
}

impl From<ForgeHostError> for PollError {
    fn from(error: ForgeHostError) -> Self {
        match error {
            ForgeHostError::RateLimited { retry_at } => Self::RateLimited(retry_at),
            other => Self::Read(other.to_string()),
        }
    }
}

pub(crate) async fn sweep(host: &Host) -> Result<(), String> {
    sweep_at(host, chrono::Utc::now().timestamp_millis()).await
}

/// One sweep at `now` (milliseconds since the epoch; tests pass their own clock).
pub(crate) async fn sweep_at(host: &Host, now: i64) -> Result<(), String> {
    let mut watches = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        read(&path(host)).map_err(|e| e.to_string())?
    };
    // A watch stored with a folder that is not on this host (written before watches checked
    // their folder, or by another machine) reads through the host's own credentials, so it can
    // never fail the reads of the other watches in its group. Updates re-read the file by
    // generation, so this only changes where the reads run.
    // One bounded disk check per distinct folder and sweep, several at a time, so stalled folders
    // cost the sweep about one probe bound each batch instead of one each.
    let folders: BTreeSet<std::path::PathBuf> = watches.iter().map(|w| w.cwd.clone()).collect();
    let placed: HashMap<std::path::PathBuf, std::path::PathBuf> =
        futures_util::stream::iter(folders)
            .map(|folder| async move {
                #[cfg(test)]
                super::write_faults::reach("sweep.place", &folder).await;
                let placed = host.forge().credential_context_cwd(&folder).await;
                (folder, placed)
            })
            .buffer_unordered(FOLDER_CHECKS)
            .collect()
            .await;
    for watch in &mut watches {
        if let Some(folder) = placed.get(&watch.cwd) {
            watch.cwd = folder.clone();
        }
    }
    let mut present = HashSet::new();
    let mut keys: HashMap<(String, String, u32), usize> = HashMap::new();
    let mut groups: Vec<Vec<Watch>> = Vec::new();
    for watch in watches {
        if !eligible(host.inner.store.card(&watch.thread_id).as_ref()) {
            remove_generation(host, &watch.generation)
                .await
                .map_err(|e| e.to_string())?;
            continue;
        }
        present.insert(watch.generation.clone());
        if !readable(&watch) {
            continue;
        }
        let index = *keys.entry(group_key(&watch)).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[index].push(watch);
    }
    let paused = {
        let mut state = host
            .inner
            .forge
            .lock_pr_watch_reads()
            .expect("pr watch reads");
        state
            .last
            .retain(|generation, _| present.contains(generation));
        state.paused_until_ms > now
    };
    // A watch started since the last failure reads at once and shares the read (v1 `due`).
    groups.retain(|group| group.iter().any(|watch| watch.retry_at_ms <= now));
    let mut failed = false;
    if !paused && !groups.is_empty() {
        let targets: Vec<_> = groups
            .iter()
            .map(|group| (group[0].cwd.clone(), group[0].pr.clone()))
            .collect();
        match host
            .forge()
            .pull_request_watch_sweep_fingerprints(&targets)
            .await
        {
            Err(ForgeHostError::RateLimited { retry_at }) => pause(host, retry_at, now),
            result => {
                let fingerprints =
                    result.unwrap_or_else(|_| vec![WatchFingerprintRead::Missing; groups.len()]);
                let stop = AtomicBool::new(false);
                let stop = &stop;
                let reads = futures_util::stream::iter(groups.into_iter().zip(fingerprints))
                    .map(|(group, fingerprint)| read_group(host, group, fingerprint, now, stop))
                    .buffer_unordered(GROUP_READS)
                    .collect::<Vec<bool>>()
                    .await;
                failed = reads.iter().any(|ok| !ok);
            }
        }
    }
    // Each thread gets its pending updates together, now if it is idle, else when its turn ends.
    let threads: BTreeSet<ThreadId> = {
        let _lock = host.inner.forge.lock_pr_watch().await;
        read(&path(host))
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|w| w.pending.is_some())
            .map(|w| w.thread_id)
            .collect()
    };
    for thread in threads {
        if let Err(error) = batch::flush(host, &thread).await {
            failed = true;
            tracing::warn!(thread = %thread, %error, "pull request watch delivery failed");
        }
    }
    if failed {
        Err("one or more pull request watch reads failed".to_owned())
    } else {
        Ok(())
    }
}

/// No sweep reads before the forge's reset (at least one sweep interval away).
fn pause(host: &Host, retry_at: Option<u64>, now: i64) {
    let until = retry_at_ms(retry_at, now);
    let mut state = host
        .inner
        .forge
        .lock_pr_watch_reads()
        .expect("pr watch reads");
    state.paused_until_ms = state.paused_until_ms.max(until);
    tracing::info!(
        until,
        "pull request watch reads paused by the forge rate limit"
    );
}

fn retry_at_ms(retry_at: Option<u64>, now: i64) -> i64 {
    let floor = now + i64::try_from(INTERVAL.as_millis()).unwrap_or(i64::MAX);
    retry_at
        .and_then(|at| i64::try_from(at).ok())
        .unwrap_or(floor)
        .max(floor)
}

fn forget(host: &Host, watches: &[Watch]) {
    let mut state = host
        .inner
        .forge
        .lock_pr_watch_reads()
        .expect("pr watch reads");
    for watch in watches {
        state.last.remove(&watch.generation);
    }
}

/// Reads one pull request for every watch of it; false when a read or a delivery failed.
async fn read_group(
    host: &Host,
    group: Vec<Watch>,
    fingerprint: WatchFingerprintRead,
    now: i64,
    stop: &AtomicBool,
) -> bool {
    if stop.load(Ordering::SeqCst) {
        return true;
    }
    let snapshots: Vec<String> = group.iter().map(|watch| snapshot(host, watch)).collect();
    let plans: Vec<ReadPlan> = {
        let state = host
            .inner
            .forge
            .lock_pr_watch_reads()
            .expect("pr watch reads");
        group
            .iter()
            .zip(&snapshots)
            .map(|(watch, snapshot)| {
                plan(
                    watch,
                    state.last.get(&watch.generation),
                    &fingerprint,
                    snapshot,
                    now,
                )
            })
            .collect()
    };
    if !plans.iter().any(|plan| plan.detail) {
        return true;
    }
    // A waiting update is rebuilt only from a complete read ([apply]), so it brings activity along.
    let read_activity =
        plans.iter().any(|plan| plan.activity) || group.iter().any(|w| w.pending.is_some());
    let (cwd, pr) = (group[0].cwd.clone(), group[0].pr.clone());
    let detail = match host
        .forge()
        .pull_request_get(cwd.clone(), pr.clone(), true, true)
        .await
    {
        Ok((_, Some(detail))) => detail,
        Ok((_, None)) => {
            let error = PollError::Read("forge returned no pull request detail".into());
            return fail_all(host, &group, error, now, stop).await;
        }
        Err(error) => return fail_all(host, &group, PollError::from(error), now, stop).await,
    };
    for watch in &group {
        if host.forge().update_linked_pr_summary(
            &watch.thread_id,
            watch.cwd.clone(),
            detail.summary.clone(),
        ) {
            host.refresh_pr_card(&watch.thread_id);
        }
    }
    let mut ok = true;
    if matches!(
        detail.summary.state,
        PullRequestState::Merged | PullRequestState::Closed
    ) {
        forget(host, &group);
        for watch in &group {
            if let Err(error) = apply(host, watch, Some(detail.clone()), None, None).await {
                ok = false;
                record_failure(host, watch, PollError::Delivery(error), now, stop).await;
            }
        }
        return ok;
    }
    // One approvals read serves every watch that needs it.
    let approvals = if group.iter().any(|watch| approval_read_due(watch, &detail)) {
        workflow_approvals(host, &cwd, &pr).await
    } else {
        None
    };
    let activity: Option<Result<PullRequestActivity, PollError>> = if read_activity {
        Some(
            host.forge()
                .pull_request_activity(cwd, pr)
                .await
                .map_err(PollError::from)
                .and_then(|activity| {
                    complete(&activity).map_err(PollError::Read)?;
                    Ok(activity)
                }),
        )
    } else {
        None
    };
    let mut delivered = Vec::with_capacity(group.len());
    for watch in &group {
        let approvals = if approval_read_due(watch, &detail) {
            approvals
        } else {
            watch
                .pending
                .as_ref()
                .map_or(&watch.cursor, |pending| &pending.cursor)
                .workflow_approvals_required
        };
        let complete_activity = activity
            .as_ref()
            .and_then(|read| read.as_ref().ok())
            .cloned();
        match apply(
            host,
            watch,
            Some(detail.clone()),
            complete_activity,
            approvals,
        )
        .await
        {
            Err(error) => {
                ok = false;
                record_failure(host, watch, PollError::Delivery(error), now, stop).await;
                delivered.push(false);
            }
            Ok(()) => {
                if let Some(Err(error)) = activity.as_ref() {
                    ok = false;
                    if watch.retry_at_ms <= now {
                        record_failure(host, watch, error.clone(), now, stop).await;
                    }
                }
                delivered.push(true);
            }
        }
    }
    let activity_read = matches!(activity, Some(Ok(_)));
    let checks_incomplete = detail
        .checks
        .as_ref()
        .is_none_or(|checks| checks.iter().any(|check| check.placeholder == Some(true)));
    let in_flight = checks_incomplete
        || matches!(
            detail.summary.mergeability,
            Some(PullRequestMergeability::KnownUnknown)
        )
        || detail.checks.iter().flatten().any(|check| {
            matches!(
                check.status,
                PullRequestCheckStatus::Pending | PullRequestCheckStatus::ActionRequired
            )
        });
    // The read itself may have refreshed the linked summary.
    let snapshots: Vec<String> = group.iter().map(|watch| snapshot(host, watch)).collect();
    let found = match &fingerprint {
        WatchFingerprintRead::Found(found) => Some(found),
        _ => None,
    };
    let mut state = host
        .inner
        .forge
        .lock_pr_watch_reads()
        .expect("pr watch reads");
    for ((watch, snapshot), delivered) in group.iter().zip(snapshots).zip(delivered) {
        if !delivered {
            state.last.remove(&watch.generation);
            continue;
        }
        let last = state.last.get(&watch.generation);
        let read = LastRead {
            at_ms: if activity_read {
                now
            } else {
                last.map_or(now, |last| last.at_ms)
            },
            snapshot,
            in_flight,
            checks_incomplete,
            remarks_complete: if read_activity {
                activity_read
            } else {
                last.is_some_and(|last| last.remarks_complete)
            },
            status: found.map(|f| f.status.clone()),
            remarks: found.map(|f| f.remarks.clone()),
        };
        state.last.insert(watch.generation.clone(), read);
    }
    ok
}

async fn fail_all(
    host: &Host,
    group: &[Watch],
    error: PollError,
    now: i64,
    stop: &AtomicBool,
) -> bool {
    forget(host, group);
    // A watch still backing off joined the read only because another one was due: the failure
    // counts against the due ones, so it never ends an older watch before its own retry.
    for watch in group.iter().filter(|watch| watch.retry_at_ms <= now) {
        record_failure(host, watch, error.clone(), now, stop).await;
    }
    false
}

/// Counts a failed read on the watch: backs off, gives up after [READ_FAILURE_LIMIT] reads in a
/// row, and on a rate limit stops this sweep and pauses the next ones until the forge's reset.
async fn record_failure(host: &Host, watch: &Watch, error: PollError, now: i64, stop: &AtomicBool) {
    tracing::warn!(thread = %watch.thread_id, error = ?error, "pull request watch poll failed");
    if let PollError::RateLimited(retry_at) = error {
        stop.store(true, Ordering::SeqCst);
        pause(host, retry_at, now);
    }
    let _lock = host.inner.forge.lock_pr_watch().await;
    let Ok(mut watches) = read(&path(host)) else {
        return;
    };
    let Some(w) = watches
        .iter_mut()
        .find(|w| w.generation == watch.generation)
    else {
        return;
    };
    match error {
        PollError::RateLimited(retry_at) => {
            w.retry_at_ms = retry_at_ms(retry_at, now);
        }
        PollError::Read(ref message) => {
            tracing::debug!(%message, "pull request watch read failed");
            w.failures = w.failures.saturating_add(1);
            let delay =
                (120_000_i64 * 2_i64.pow(w.failures.saturating_sub(1).min(4))).min(1_800_000);
            w.retry_at_ms = now + delay;
            // A waiting progress update is kept inside the final one.
            let waiting = match w.pending.as_ref() {
                None => Some(None),
                Some(p) if !p.ended && p.batch.is_none() => Some(Some(
                    p.text.trim_end_matches(PROGRESS_NOTE).trim_end().to_owned(),
                )),
                Some(_) => None,
            };
            if w.failures >= READ_FAILURE_LIMIT
                && let Some(waiting) = waiting
            {
                let stop = format!(
                    "GOAT stopped watching pull request #{} ({}) because it failed to read it from the host 8 times in a row. Check it yourself, and call goat_pull_request_watch only if it is still open.",
                    w.pr.number, w.url
                );
                let since_ms = w.pending.as_ref().map_or(now, |p| p.since_ms);
                w.pending = Some(Pending {
                    id: format!("pr-watch:terminal:{}", crate::util::new_id("wake")),
                    text: waiting.map_or(stop.clone(), |text| format!("{text}\n\n{stop}")),
                    cursor: w.cursor.clone(),
                    ended: true,
                    batch: None,
                    batch_of: None,
                    base: None,
                    since_ms,
                    context_ids: Vec::new(),
                });
                w.retry_at_ms = 0;
            }
        }
        PollError::Delivery(ref message) => {
            tracing::debug!(%message, "pull request watch delivery failed");
            return;
        }
    }
    if let Err(error) = save_and_sync(host, &watches) {
        tracing::warn!(%error, "pull request watch failure was not saved");
    }
}
