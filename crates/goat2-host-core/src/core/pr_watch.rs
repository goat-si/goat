//! Persistent pull request watches. Polling and wake wording are ported from GOAT 1's
//! PullRequestWatchReactor.ts and pullRequestWatch.ts at aff016ec4486.
//!
//! A watch update never reaches a thread while its turn runs: the thread's actor refuses it
//! ([HELD]), the update stays pending here (a newer state of the same PR replaces it), and the
//! thread gets all its pending updates as one input when it is idle again ([batch]).
mod batch;
mod watch_fingerprints;
use super::{
    Host,
    actor::{Msg, NewInput},
    commands,
};
use crate::api::Reason;
use crate::core::commands::Refused;
use crate::forge::protocol::{PullRequestActivity, PullRequestRemark};
pub(crate) use batch::{BUSY, HELD, SPLIT, flush_soon, is_block};
use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, PullRequestCheck, PullRequestCheckStatus,
    PullRequestChecksState, PullRequestDetail, PullRequestMergeability, PullRequestRef,
    PullRequestState, ThreadId,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::Duration,
};

/// Compact in-memory watch projection cached on `Inner` so `with_fence` / `serve_card` reads
/// watch state in O(1) without touching `pr-watches.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WatchCardState {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
    pub holding: bool,
    pub started_at: Option<String>,
}

const INTERVAL: Duration = Duration::from_secs(120);
const READ_FAILURE_LIMIT: u32 = 8;
const FILE: &str = "pr-watches.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Cursor {
    #[serde(default)]
    merge_queue_removal: Option<String>,
    #[serde(default)]
    merge_queue_baselined: bool,
    #[serde(default)]
    rebase_required: Option<bool>,
    #[serde(default)]
    rebase_notified: bool,
    head: Option<String>,
    checks: Option<Vec<String>>,
    remarks_through: String,
    remark_ids: BTreeSet<String>,
    state: PullRequestState,
    mergeability: Option<PullRequestMergeability>,
    conflicting: bool,
    #[serde(default)]
    failed_checks: Option<Vec<String>>,
    #[serde(default)]
    workflow_approvals_required: Option<u32>,
    #[serde(default)]
    approval_head: Option<String>,
    #[serde(default)]
    approval_checks: Option<Vec<String>>,
    #[serde(default)]
    context: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pending {
    id: String,
    text: String,
    cursor: Cursor,
    ended: bool,
    /// The input that carries this update (its client request id: this pending's own id, or a
    /// block's id), written before it is sent: replay after a crash finds it in the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch: Option<String>,
    /// How many updates that input carries: the thread takes it only while all of them still
    /// wait (an unwatched PR's update never reaches it with the rest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch_of: Option<usize>,
    /// The watch's counters before this update, so a newer read rebuilds it from the last
    /// delivered state. Absent on a final update and on updates older builds wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<Base>,
    /// When this PR's first undelivered change was seen: a block lists PRs in this order.
    #[serde(default)]
    since_ms: i64,
    #[serde(default)]
    context_ids: Vec<String>,
}

impl Pending {
    fn delivery(&self) -> &str {
        self.batch.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Base {
    comment_wakes: u32,
    checks_waiting_since_ms: Option<i64>,
    no_checks_reported: bool,
}

impl Base {
    fn of(w: &Watch) -> Self {
        Self {
            comment_wakes: w.comment_wakes,
            checks_waiting_since_ms: w.checks_waiting_since_ms,
            no_checks_reported: w.no_checks_reported,
        }
    }
    fn restore(&self, w: &mut Watch) {
        w.comment_wakes = self.comment_wakes;
        w.checks_waiting_since_ms = self.checks_waiting_since_ms;
        w.no_checks_reported = self.no_checks_reported;
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Watch {
    generation: String,
    thread_id: ThreadId,
    cwd: PathBuf,
    pr: PullRequestRef,
    url: String,
    cursor: Cursor,
    pending: Option<Pending>,
    failures: u32,
    retry_at_ms: i64,
    #[serde(default)]
    comment_wakes: u32,
    #[serde(default)]
    checks_waiting_since_ms: Option<i64>,
    #[serde(default)]
    no_checks_reported: bool,
    #[serde(default)]
    delivered_wakes: Vec<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    checks_pending: Option<bool>,
    #[serde(default)]
    retained_context: Vec<RetainedEvent>,
    #[serde(default)]
    watch_fingerprint: Option<String>,
    #[serde(default)]
    fingerprint_skips: u8,
}

fn build_card_states(watches: &[Watch]) -> HashMap<ThreadId, Vec<WatchCardState>> {
    let mut map: HashMap<ThreadId, Vec<WatchCardState>> = HashMap::new();
    for w in watches {
        map.entry(w.thread_id.clone())
            .or_default()
            .push(WatchCardState {
                host: w.pr.host.clone(),
                repository: w.pr.repository.clone(),
                number: w.pr.number,
                // GOAT 1 orchestrationV2PendingBackgroundWork.ts:347: holds while checksPending !== false.
                holding: w.checks_pending != Some(false),
                started_at: w.started_at.clone(),
            });
    }
    map
}

pub(crate) fn load_card_states(data_dir: &Path) -> HashMap<ThreadId, Vec<WatchCardState>> {
    read(&data_dir.join(FILE))
        .map(|watches| build_card_states(&watches))
        .unwrap_or_default()
}

fn save_and_sync(host: &Host, watches: &[Watch]) -> std::io::Result<()> {
    save(&path(host), watches)?;
    *host.inner.pr_watch_cache.lock().expect("pr watch cache") = build_card_states(watches);
    Ok(())
}

fn compute_checks_pending(detail: &PullRequestDetail, no_checks_reported: bool) -> Option<bool> {
    if let Some(checks) = detail.checks.as_ref() {
        if checks.iter().any(|c| c.placeholder == Some(true)) {
            return Some(true);
        }
        if checks.is_empty() {
            return Some(!no_checks_reported);
        }
        let required = checks.iter().any(|c| c.required == Some(true));
        let pending = checks
            .iter()
            .filter(|c| !required || c.required == Some(true))
            .any(|c| {
                matches!(
                    c.status,
                    PullRequestCheckStatus::Pending
                        | PullRequestCheckStatus::ActionRequired
                        | PullRequestCheckStatus::Unknown(_)
                )
            });
        return Some(pending);
    }
    match detail.summary.checks_state {
        Some(PullRequestChecksState::Passing | PullRequestChecksState::Failing) => Some(false),
        Some(PullRequestChecksState::Pending) => Some(true),
        _ => None,
    }
}

fn read(path: &Path) -> std::io::Result<Vec<Watch>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
fn save(path: &Path, watches: &[Watch]) -> std::io::Result<()> {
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
fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}
fn same(w: &Watch, thread: &ThreadId, pr: &PullRequestRef) -> bool {
    &w.thread_id == thread
        && w.pr.number == pr.number
        && w.pr.host.eq_ignore_ascii_case(&pr.host)
        && w.pr.repository.eq_ignore_ascii_case(&pr.repository)
}

// GOAT 1 PullRequestWatchReactor.ts:571-575 ends settled watches before reading.
pub(crate) fn eligible(card: Option<&goat2_contracts::ThreadCard>) -> bool {
    card.is_some_and(|card| {
        card.archived_at.is_none()
            && card.settled_at.is_none()
            && card.settled_override != Some(goat2_contracts::SettledOverride::Settled)
    })
}

async fn remove_generation(host: &Host, generation: &str) -> std::io::Result<()> {
    let removed_thread = {
        let _lock = host.inner.pr_watch_lock.lock().await;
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

fn wake_ids(w: &Watch) -> Vec<String> {
    w.delivered_wakes
        .iter()
        .cloned()
        .chain(
            w.pending
                .iter()
                .flat_map(|p| [Some(p.id.clone()), p.batch.clone()])
                .flatten(),
        )
        .collect()
}

/// The wake inputs to cancel when `removed` watches stop: never one that also carries an update
/// of a watch that stays (a block of several PRs), so that update is not lost.
fn cancel_ids<'a>(removed: impl IntoIterator<Item = &'a Watch>, kept: &[Watch]) -> Vec<String> {
    let shared: BTreeSet<String> = kept.iter().flat_map(wake_ids).collect();
    let mut ids: Vec<String> = removed
        .into_iter()
        .flat_map(wake_ids)
        .filter(|id| !shared.contains(id))
        .collect();
    ids.dedup();
    ids
}

// Caller holds pr_watch_lock across admission, so unwatch cannot race the check.
pub(crate) fn pending_wake(host: &Host, thread: &ThreadId, id: &str) -> std::io::Result<bool> {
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
        let _lock = host.inner.pr_watch_lock.lock().await;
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

fn timestamp(remark: &PullRequestRemark) -> &str {
    remark.edited_at.as_deref().unwrap_or(&remark.created_at)
}
fn time(value: &str) -> Result<chrono::DateTime<chrono::FixedOffset>, String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map_err(|_| "forge returned an invalid remark timestamp".to_owned())
}
fn gate(checks: Option<&Vec<PullRequestCheck>>) -> Option<Vec<String>> {
    let checks = checks?;
    if checks.is_empty() || checks.iter().any(|c| c.placeholder == Some(true)) {
        return None;
    }
    let required = checks.iter().any(|c| c.required == Some(true));
    let gate: Vec<_> = checks
        .iter()
        .filter(|c| !required || c.required == Some(true))
        .collect();
    if gate.iter().any(|c| {
        matches!(
            c.status,
            PullRequestCheckStatus::Pending
                | PullRequestCheckStatus::ActionRequired
                | PullRequestCheckStatus::Unknown(_)
        )
    }) {
        return None;
    }
    let mut values: Vec<String> = gate
        .iter()
        .map(|c| {
            format!(
                "{}\u{0}{}\u{0}{}",
                c.name,
                c.url.as_deref().unwrap_or(""),
                serde_json::to_value(&c.status)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            )
        })
        .collect();
    values.sort();
    Some(values)
}
fn complete(activity: &PullRequestActivity) -> Result<(), String> {
    if activity.comments_truncated || activity.review_threads_truncated {
        return Err("forge activity is incomplete; no watch cursor was advanced".to_owned());
    }
    for remark in &activity.comments {
        time(timestamp(remark))?;
    }
    Ok(())
}
fn cursor(
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    old: Option<&Cursor>,
) -> Result<Cursor, String> {
    let mut through = old
        .map(|c| c.remarks_through.clone())
        .unwrap_or_else(crate::util::now_rfc3339);
    let mut ids = old.map(|c| c.remark_ids.clone()).unwrap_or_default();
    if let Some(activity) = activity {
        complete(activity)?;
        for remark in &activity.comments {
            let at = timestamp(remark);
            let ordering = time(at)?.cmp(&time(&through)?);
            if ordering.is_gt() {
                through = at.to_owned();
                ids.clear();
            }
            if ordering.is_ge() {
                ids.insert(remark.id.clone());
            }
        }
    } else if old.is_none() {
        return Err("a complete activity baseline is required".to_owned());
    }
    let checks_incomplete = detail
        .checks
        .as_ref()
        .is_none_or(|checks| checks.iter().any(|c| c.placeholder == Some(true)));
    let checks = match detail.checks.as_ref() {
        None => old
            .map(|c| c.checks.clone())
            .ok_or("forge did not report check data")?,
        Some(checks) if checks.iter().any(|c| c.placeholder == Some(true)) => old
            .map(|c| c.checks.clone())
            .ok_or("forge check data is incomplete")?,
        Some(checks) => gate(Some(checks)),
    };
    Ok(Cursor {
        merge_queue_removal: detail
            .merge_queue_removal
            .as_ref()
            .map(|event| event.id.clone())
            .or_else(|| old.and_then(|cursor| cursor.merge_queue_removal.clone())),
        merge_queue_baselined: true,
        rebase_required: detail
            .summary
            .rebase_required
            .or_else(|| old.and_then(|c| c.rebase_required)),
        rebase_notified: old.is_some_and(|c| {
            let moved = !checks_incomplete && c.head.is_some() && detail.head_sha != c.head;
            let transition = detail.summary.rebase_required == Some(true)
                && (c.rebase_required == Some(false) || (moved && c.rebase_required.is_some()));
            transition || (!moved && c.rebase_notified)
        }),
        head: if checks_incomplete {
            old.and_then(|c| c.head.clone())
        } else {
            detail.head_sha.clone()
        },
        checks,
        remarks_through: through,
        remark_ids: ids,
        state: detail.summary.state.clone(),
        mergeability: detail.summary.mergeability.clone(),
        failed_checks: if checks_incomplete {
            old.and_then(|c| c.failed_checks.clone())
        } else {
            let mut names: Vec<_> = detail
                .checks
                .as_ref()
                .into_iter()
                .flatten()
                .filter(|c| {
                    matches!(
                        c.status,
                        PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
                    )
                })
                .map(|c| c.name.clone())
                .collect();
            names.sort();
            names.dedup();
            Some(names)
        },
        approval_head: old.and_then(|c| c.approval_head.clone()),
        approval_checks: old.and_then(|c| c.approval_checks.clone()),
        workflow_approvals_required: old.and_then(|c| {
            if !checks_incomplete && c.head.is_some() && detail.head_sha != c.head {
                None
            } else {
                c.workflow_approvals_required
            }
        }),
        context: old.map_or_else(Vec::new, |c| c.context.clone()),
        conflicting: match detail.summary.mergeability {
            Some(PullRequestMergeability::Conflicting) => true,
            Some(PullRequestMergeability::Mergeable) => false,
            _ => old.is_some_and(|c| c.conflicting),
        },
    })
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

// Remember the checks against which the approval read succeeded. An incomplete checks read
// cannot establish that checks changed; a missing approval value always retries.
fn approval_check_states(detail: &PullRequestDetail) -> Option<Vec<String>> {
    let checks = detail.checks.as_ref()?;
    if checks.iter().any(|check| check.placeholder == Some(true)) {
        return None;
    }
    let mut states: Vec<_> = checks
        .iter()
        .map(|check| {
            serde_json::to_string(&(&check.name, &check.status, &check.required, &check.url))
                .expect("check fields are serializable")
        })
        .collect();
    states.sort();
    Some(states)
}

async fn poll_approvals<F, Fut>(watch: &Watch, detail: &PullRequestDetail, read: F) -> Option<u32>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<u32>>,
{
    // A pending update may have read approvals after the last delivered cursor.
    let cursor = watch
        .pending
        .as_ref()
        .map_or(&watch.cursor, |pending| &pending.cursor);
    let states = approval_check_states(detail);
    let checks_changed = states
        .as_ref()
        .is_some_and(|states| Some(states) != cursor.approval_checks.as_ref());
    let head_changed = detail.head_sha.is_some() && detail.head_sha != cursor.approval_head;
    if cursor.workflow_approvals_required.is_none() || head_changed || checks_changed {
        read().await
    } else {
        cursor.workflow_approvals_required
    }
}

fn approval_change(before: Option<u32>, after: Option<u32>) -> Option<String> {
    after
        .filter(|count| *count > 0 && Some(*count) != before)
        .map(|count| {
            format!(
                "- {count} workflow {} awaiting approval.",
                if count == 1 { "run is" } else { "runs are" }
            )
        })
}

pub(crate) async fn watching(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> std::io::Result<bool> {
    let _lock = host.inner.pr_watch_lock.lock().await;
    Ok(read(&path(host))?.iter().any(|w| same(w, thread, pr)))
}
pub(crate) async fn register(
    host: &Host,
    caller: &crate::api::Caller,
    thread: ThreadId,
    cwd: PathBuf,
    pr: PullRequestRef,
    url: String,
) -> Result<bool, String> {
    {
        let _lock = host.inner.pr_watch_lock.lock().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(format!(
                "Thread {thread} is settled or archived and cannot watch pull requests."
            ));
        }
        if read(&path(host))
            .map_err(|e| e.to_string())?
            .iter()
            .any(|w| same(w, &thread, &pr))
        {
            return Ok(true);
        }
    }
    let (detail, activity, approvals) = snapshot(host, &cwd, &pr).await?;
    if detail.summary.state != PullRequestState::Open {
        return Err("Only open pull requests can be watched".to_owned());
    }
    let mut cursor = cursor(&detail, Some(&activity), None)?;
    cursor.workflow_approvals_required = approvals;
    if approvals.is_some() {
        cursor.approval_head = detail.head_sha.clone();
        cursor.approval_checks = approval_check_states(&detail);
    }
    // Lock order: the caller's fence first, then pr_watch_lock. The actor awaits pr_watch_lock in
    // end_thread (Stop/Organize/settle) while thread_stop holds a caller's fence across another
    // actor's Stop, so taking pr_watch_lock first and then a fence can deadlock the host.
    let _fence = host
        .fence(caller)
        .await
        .map_err(|_| "calling run ended while starting the watch".to_owned())?;
    let _lock = host.inner.pr_watch_lock.lock().await;
    if !eligible(host.inner.store.card(&thread).as_ref()) {
        return Err(format!(
            "Thread {thread} is settled or archived and cannot watch pull requests."
        ));
    }
    if host
        .forge()
        .is_pr_dismissed(&thread, &pr.host, &pr.repository, pr.number)
    {
        return Err(
            "Pull request was unlinked from this thread; link it again before watching.".to_owned(),
        );
    }
    if host
        .runtime_of(&caller.thread_id)
        .is_some_and(|runtime| runtime.stopping)
    {
        return Err("calling run is stopping; the watch was not started".to_owned());
    }
    let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
    if watches.iter().any(|w| same(w, &thread, &pr)) {
        return Ok(true);
    }
    let checks_waiting_since_ms = detail
        .checks
        .as_ref()
        .filter(|c| c.is_empty())
        .map(|_| chrono::Utc::now().timestamp_millis());
    let no_checks_reported = checks_waiting_since_ms.is_none();
    let checks_pending = compute_checks_pending(&detail, no_checks_reported);
    watches.push(Watch {
        generation: crate::util::new_id("pr-watch"),
        thread_id: thread.clone(),
        cwd: cwd.clone(),
        pr: pr.clone(),
        url,
        cursor,
        pending: None,
        failures: 0,
        retry_at_ms: 0,
        comment_wakes: 0,
        checks_waiting_since_ms,
        no_checks_reported,
        delivered_wakes: Vec::new(),
        started_at: Some(crate::util::now_rfc3339()),
        checks_pending,
        retained_context: Vec::new(),
        watch_fingerprint: None,
        fingerprint_skips: 0,
    });
    save_and_sync(host, &watches).map_err(|e| e.to_string())?;
    host.forge()
        .update_linked_pr_summary(&thread, cwd.clone(), detail.summary);
    drop(_lock);
    drop(_fence);
    host.forge().invalidate_pr(&crate::forge::PullRequestRef {
        cwd,
        host: pr.host,
        repository: pr.repository,
        number: pr.number,
    });
    host.refresh_pr_card(&thread);
    Ok(false)
}

/// UI watch start (`ClientFrame::WatchThreadPullRequest { watching: true }`): starts an explicit
/// watch on an open PR for a live, non-archived, non-settled thread without requiring an active
/// MCP run fence.
pub(crate) async fn register_ui(
    host: &Host,
    thread: ThreadId,
    cwd: PathBuf,
    pr: PullRequestRef,
    url: Option<String>,
) -> Result<bool, Refused> {
    {
        let _lock = host.inner.pr_watch_lock.lock().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(Refused::passing(
                Reason::NotAllowed,
                "Thread is settled or archived and cannot watch pull requests.",
            ));
        }
        if read(&path(host))
            .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?
            .iter()
            .any(|w| same(w, &thread, &pr))
        {
            return Ok(true);
        }
    }
    let (detail, activity, approvals) = snapshot(host, &cwd, &pr)
        .await
        .map_err(|e| Refused::passing(Reason::NotAvailable, e))?;
    if detail.summary.state != PullRequestState::Open {
        return Err(Refused::passing_error(CommandError {
            code: AgentSurfaceErrorCode::FailedPrecondition,
            reason: "failed_precondition".to_owned(),
            message: "Only open pull requests can be watched.".to_owned(),
            retryable: false,
            details: None,
        }));
    }
    let mut cursor = cursor(&detail, Some(&activity), None)
        .map_err(|e| Refused::passing(Reason::NotAvailable, e))?;
    cursor.workflow_approvals_required = approvals;
    if approvals.is_some() {
        cursor.approval_head = detail.head_sha.clone();
        cursor.approval_checks = approval_check_states(&detail);
    }
    let watch_url = url
        .filter(|u| goat2_contracts::valid_pr_url(u, &pr))
        .unwrap_or_else(|| detail.summary.url.clone());
    // Link and watch commit atomically under pr_watch_lock so a concurrent unlink cannot
    // tombstone the PR between link and watch save and leave a hidden live watch.
    let already_watching = {
        let _lock = host.inner.pr_watch_lock.lock().await;
        if !eligible(host.inner.store.card(&thread).as_ref()) {
            return Err(Refused::passing(
                Reason::NotAllowed,
                "Thread is settled or archived and cannot watch pull requests.",
            ));
        }
        let mut watches =
            read(&path(host)).map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        host.forge()
            .try_link_thread_pr(thread.clone(), cwd.clone(), detail.summary.clone())
            .map_err(crate::forge::ws::map_forge_error)?;
        if watches.iter().any(|w| same(w, &thread, &pr)) {
            true
        } else {
            let checks_waiting_since_ms = detail
                .checks
                .as_ref()
                .filter(|c| c.is_empty())
                .map(|_| chrono::Utc::now().timestamp_millis());
            let no_checks_reported = checks_waiting_since_ms.is_none();
            let checks_pending = compute_checks_pending(&detail, no_checks_reported);
            watches.push(Watch {
                generation: crate::util::new_id("pr-watch"),
                thread_id: thread.clone(),
                cwd: cwd.clone(),
                pr: pr.clone(),
                url: watch_url,
                cursor,
                pending: None,
                failures: 0,
                retry_at_ms: 0,
                comment_wakes: 0,
                checks_waiting_since_ms,
                no_checks_reported,
                delivered_wakes: Vec::new(),
                started_at: Some(crate::util::now_rfc3339()),
                checks_pending,
                retained_context: Vec::new(),
                watch_fingerprint: None,
                fingerprint_skips: 0,
            });
            save_and_sync(host, &watches)
                .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
            false
        }
    };
    host.forge().invalidate_pr(&crate::forge::PullRequestRef {
        cwd,
        host: pr.host,
        repository: pr.repository,
        number: pr.number,
    });
    host.refresh_pr_card(&thread);
    Ok(already_watching)
}

async fn unregister_without_caller(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> std::io::Result<bool> {
    let (removed, ids, cwd_opt) = {
        let _lock = host.inner.pr_watch_lock.lock().await;
        let mut watches = read(&path(host))?;
        let before = watches.len();
        let cwd_opt = watches
            .iter()
            .find(|w| same(w, thread, pr))
            .map(|w| w.cwd.clone());
        let ids: Vec<&Watch> = watches.iter().filter(|w| same(w, thread, pr)).collect();
        let ids = {
            let kept: Vec<Watch> = watches
                .iter()
                .filter(|w| !same(w, thread, pr))
                .cloned()
                .collect();
            cancel_ids(ids, &kept)
        };
        watches.retain(|w| !same(w, thread, pr));
        let removed = before != watches.len();
        if removed {
            save_and_sync(host, &watches)?;
        }
        (removed, ids, cwd_opt)
    };
    if !ids.is_empty()
        && (host.runtime_of(thread).is_some()
            || host.inner.store.card(thread).is_some_and(|c| {
                c.status == goat2_contracts::ThreadStatus::Queued || c.active_run_id.is_some()
            }))
    {
        let _ = commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx)).await;
    }
    if removed {
        host.forge().invalidate_pr(&crate::forge::PullRequestRef {
            cwd: cwd_opt.unwrap_or_default(),
            host: pr.host.clone(),
            repository: pr.repository.clone(),
            number: pr.number,
        });
        host.refresh_pr_card(thread);
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(removed)
}

/// UI watch stop (`ClientFrame::WatchThreadPullRequest { watching: false }`).
pub(crate) async fn unregister_ui(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> Result<bool, Refused> {
    unregister_without_caller(host, thread, pr)
        .await
        .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))
}

/// Atomically stop any active PR watch and tombstone the thread PR link under `pr_watch_lock`
/// (v1 `Orchestrator.ts:3335-3347`). Persists watch removal before tombstoning so a watch-file
/// I/O error fails closed without leaving a hidden live watch on a tombstoned PR, and restores
/// the watch best-effort if tombstoning fails.
pub(crate) async fn unlink_thread_pr_and_unwatch(
    host: &Host,
    thread: &ThreadId,
    pr: &PullRequestRef,
) -> Result<bool, Refused> {
    let (unlinked, removed_watch, ids, cwd_opt) = {
        let _lock = host.inner.pr_watch_lock.lock().await;
        let mut watches =
            read(&path(host)).map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        let mut removed_watches = Vec::new();
        let mut kept_watches = Vec::with_capacity(watches.len());
        for watch in watches.drain(..) {
            if same(&watch, thread, pr) {
                removed_watches.push(watch);
            } else {
                kept_watches.push(watch);
            }
        }
        let removed_watch = !removed_watches.is_empty();
        let cwd_opt = removed_watches.first().map(|w| w.cwd.clone());
        let ids = cancel_ids(&removed_watches, &kept_watches);
        if removed_watch {
            save_and_sync(host, &kept_watches)
                .map_err(|e| Refused::passing(Reason::Internal, e.to_string()))?;
        }
        let unlinked = match host.forge().unlink_thread_pr(thread, pr) {
            Ok(unlinked) => unlinked,
            Err(err) => {
                if removed_watch {
                    kept_watches.extend(removed_watches);
                    if let Err(restore_err) = save_and_sync(host, &kept_watches) {
                        tracing::warn!(
                            thread = %thread,
                            error = %restore_err,
                            "failed to restore PR watch after unlink persistence failure"
                        );
                    }
                }
                return Err(crate::forge::ws::map_forge_error(err).into());
            }
        };
        (unlinked, removed_watch, ids, cwd_opt)
    };
    if !ids.is_empty()
        && (host.runtime_of(thread).is_some()
            || host.inner.store.card(thread).is_some_and(|c| {
                c.status == goat2_contracts::ThreadStatus::Queued || c.active_run_id.is_some()
            }))
    {
        let _ = commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx)).await;
    }
    if removed_watch {
        host.forge().invalidate_pr(&crate::forge::PullRequestRef {
            cwd: cwd_opt.unwrap_or_default(),
            host: pr.host.clone(),
            repository: pr.repository.clone(),
            number: pr.number,
        });
    }
    host.refresh_pr_card(thread);
    if unlinked || removed_watch {
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(unlinked)
}

pub(crate) async fn unregister(
    host: &Host,
    caller: &crate::api::Caller,
    thread: &ThreadId,
    pr: Option<&PullRequestRef>,
) -> std::io::Result<bool> {
    // Lock order: fence first, then pr_watch_lock (see register).
    let _fence = host
        .fence(caller)
        .await
        .map_err(|_| std::io::Error::other("calling run ended while stopping the watch"))?;
    let _lock = host.inner.pr_watch_lock.lock().await;
    let mut watches = read(&path(host))?;
    let before = watches.len();
    let ids: Vec<&Watch> = watches
        .iter()
        .filter(|w| &w.thread_id == thread && pr.is_none_or(|pr| same(w, thread, pr)))
        .collect();
    let keep = |w: &Watch| &w.thread_id != thread || pr.is_some_and(|pr| !same(w, thread, pr));
    let ids = {
        let kept: Vec<Watch> = watches.iter().filter(|w| keep(w)).cloned().collect();
        cancel_ids(ids, &kept)
    };
    watches.retain(keep);
    let removed = before != watches.len();
    if removed {
        save_and_sync(host, &watches)?;
    }
    drop(_lock);
    drop(_fence);
    if !ids.is_empty() {
        commands::ask(host, thread, |tx| Msg::CancelWatchWakes(ids, tx))
            .await
            .map_err(|e| std::io::Error::other(e.message))?;
    }
    if removed {
        host.forge().bump_refresh_epoch();
        host.refresh_pr_card(thread);
        crate::thread_actions::timers::settle_thread_if_due(host, thread).await;
    }
    Ok(removed)
}
const MAX_RETAINED_EVENTS: usize = 100;
const MAX_RETAINED_BYTES: usize = 32 * 1024;
const MAX_EVENT_BYTES: usize = 4 * 1024;
const OMITTED_CONTEXT: &str =
    "- Earlier retained watch events were omitted after reaching the limit.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct RetainedEvent {
    id: String,
    text: String,
    comment: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Comment,
    Other,
}

fn clip(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_owned();
    }
    let mut end = max.saturating_sub(3).min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &value[..end])
}

fn event_id(key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

fn context_bytes(events: &[RetainedEvent]) -> usize {
    serde_json::to_vec(events)
        .expect("retained events are serializable")
        .len()
}

fn bound_context(events: &mut Vec<RetainedEvent>) {
    for event in events.iter_mut() {
        event.id = clip(&event.id, 128);
        event.text = clip(&event.text, MAX_EVENT_BYTES);
    }
    let mut dropped = false;
    while events.len() > MAX_RETAINED_EVENTS || context_bytes(events) > MAX_RETAINED_BYTES {
        events.remove(0);
        dropped = true;
    }
    if dropped && !events.iter().any(|e| e.id == "omitted") {
        let notice = RetainedEvent {
            id: "omitted".into(),
            text: OMITTED_CONTEXT.into(),
            comment: false,
        };
        events.insert(0, notice);
        while events.len() > MAX_RETAINED_EVENTS || context_bytes(events) > MAX_RETAINED_BYTES {
            events.remove(1);
        }
    }
}

#[derive(Default)]
struct WatchChanges {
    react: Vec<String>,
    context: Vec<RetainedEvent>,
    reacting_comments: bool,
    reacting_other: bool,
}
impl WatchChanges {
    fn add(
        &mut self,
        mode: goat2_contracts::PullRequestWatchWakeMode,
        kind: EventKind,
        key: &str,
        lines: Vec<String>,
    ) {
        use goat2_contracts::PullRequestWatchWakeMode::*;
        match mode {
            React => {
                self.reacting_comments |= kind == EventKind::Comment;
                self.reacting_other |= kind == EventKind::Other;
                self.react.extend(lines);
            }
            KeepAsContext => {
                let event = RetainedEvent {
                    id: event_id(key),
                    text: clip(&lines.join("\n"), MAX_EVENT_BYTES),
                    comment: kind == EventKind::Comment,
                };
                if !self.context.iter().any(|existing| existing.id == event.id) {
                    self.context.push(event);
                }
                bound_context(&mut self.context);
            }
            Ignore => {}
        }
    }
}

fn remember_context(watch: &mut Watch, incoming: Vec<RetainedEvent>) -> bool {
    let mut new_progress = false;
    for event in incoming {
        if !watch.retained_context.iter().any(|old| {
            old.id == event.id || (old.id.starts_with("legacy:") && old.text == event.text)
        }) {
            new_progress |= !event.comment;
            watch.retained_context.push(event);
        }
    }
    bound_context(&mut watch.retained_context);
    new_progress
}

fn add_no_checks(
    events: &mut WatchChanges,
    policy: &goat2_contracts::PullRequestWatchPolicy,
    head: &Option<String>,
    notice: String,
) {
    events.add(
        policy.checks_failed,
        EventKind::Other,
        &format!("no-checks:{head:?}"),
        vec![notice],
    );
}

fn comment_wake_count(
    previous: u32,
    head_moved: bool,
    reacting_comments: bool,
    reacting_other: bool,
    new_retained_other: bool,
) -> (u32, bool) {
    let comments_only = reacting_comments && !reacting_other;
    let mut count = if head_moved || reacting_other || new_retained_other {
        0
    } else {
        previous
    };
    if comments_only {
        count = count.saturating_add(1);
    }
    (count, comments_only)
}

fn is_coderabbit_acknowledgement(remark: &PullRequestRemark) -> bool {
    use std::sync::OnceLock;
    static ACK: OnceLock<regex::Regex> = OnceLock::new();
    let Some(author) = remark.author.as_ref() else {
        return false;
    };
    let login = author.login.to_ascii_lowercase();
    if login.strip_suffix("[bot]").unwrap_or(&login) != "coderabbitai" {
        return false;
    }
    let mut units = 0usize;
    let prefix: String = remark
        .body
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 1000
        })
        .collect();
    ACK.get_or_init(|| regex::Regex::new(r"(?s)<!-- This is an auto-generated reply by CodeRabbit -->.*?<summary>[^\p{L}<]*Actions? performed</summary>\s*(?:<dl>\s*<dd>\s*<br>\s*)?(?:Full review|Review) triggered\.").expect("constant acknowledgement pattern")).is_match(&prefix)
}

fn remark_mode(
    remark: &PullRequestRemark,
    policy: &goat2_contracts::PullRequestWatchPolicy,
) -> goat2_contracts::PullRequestWatchWakeMode {
    let Some(author) = remark.author.as_ref() else {
        return policy.human_remarks;
    };
    let login = author.login.to_ascii_lowercase();
    let bot = author.is_bot == Some(true) || login.ends_with("[bot]");
    let canonical = login.strip_suffix("[bot]").unwrap_or(&login);
    let allowed = policy.allowed_bot_logins.iter().any(|entry| {
        let entry = entry.to_ascii_lowercase();
        entry.strip_suffix("[bot]").unwrap_or(&entry) == canonical
    });
    if bot && !allowed {
        policy.bot_remarks
    } else {
        policy.human_remarks
    }
}

fn changes_with_policy(
    w: &Watch,
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    next: &Cursor,
    policy: &goat2_contracts::PullRequestWatchPolicy,
    conflict_allowed: bool,
) -> Result<WatchChanges, String> {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    let mut result = WatchChanges::default();
    if let Some(removal) = detail.merge_queue_removal.as_ref()
        && w.pr.host.eq_ignore_ascii_case("github.com")
        && Some(&removal.id) != w.cursor.merge_queue_removal.as_ref()
        && removal.reason.as_deref() != Some("merged")
        && (w.cursor.merge_queue_baselined
            || w.started_at
                .as_deref()
                .and_then(|started| time(started).ok())
                .zip(time(&removal.removed_at).ok())
                .is_some_and(|(started, removed)| removed.timestamp() >= started.timestamp()))
    {
        result.add(
            policy.checks_failed,
            EventKind::Other,
            &format!("queue:{}", removal.id),
            vec![format!(
                "- It was removed from the merge queue without merging{}.",
                removal
                    .reason
                    .as_ref()
                    .map(|r| format!(": {}", clip(r, 512)))
                    .unwrap_or_default()
            )],
        );
    }
    let commit = next
        .head
        .as_ref()
        .map(|sha| format!(" on {}", sha.chars().take(7).collect::<String>()))
        .unwrap_or_default();
    if let (Some(previous), Some(_), Some(checks)) = (
        &w.cursor.failed_checks,
        &next.failed_checks,
        detail.checks.as_ref(),
    ) && !checks.iter().any(|check| check.placeholder == Some(true))
    {
        let head_moved = w.cursor.head.is_some() && next.head != w.cursor.head;
        let fresh: Vec<_> = checks
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
                )
            })
            .filter(|c| head_moved || !previous.contains(&c.name))
            .collect();
        if !fresh.is_empty() {
            let line = |check: &PullRequestCheck| {
                format!(
                    "  - {} ({}){}",
                    clip(&check.name, 256),
                    match check.required {
                        Some(true) => "required",
                        Some(false) => "advisory",
                        None => "required status unknown",
                    },
                    check
                        .url
                        .as_ref()
                        .map(|u| format!(" {}", clip(u, 1024)))
                        .unwrap_or_default()
                )
            };
            if policy.checks_failed == Mode::KeepAsContext {
                for check in fresh {
                    result.add(
                        policy.checks_failed,
                        EventKind::Other,
                        &format!("failed:{:?}:{}:{:?}", next.head, check.name, check.url),
                        vec![format!("- Checks failed{commit}:"), line(check)],
                    );
                }
            } else {
                let mut lines = vec![format!("- Checks failed{commit}:")];
                lines.extend(fresh.iter().map(|check| line(check)));
                result.add(policy.checks_failed, EventKind::Other, "failures", lines);
            }
        }
    }
    if let Some(line) = approval_change(
        w.cursor.workflow_approvals_required,
        next.workflow_approvals_required,
    ) {
        result.add(
            policy.checks_failed,
            EventKind::Other,
            &format!(
                "approval:{:?}:{:?}",
                next.head, next.workflow_approvals_required
            ),
            vec![line],
        );
    }
    if next.checks.is_some() && (next.head != w.cursor.head || next.checks != w.cursor.checks) {
        let checks = detail
            .checks
            .as_ref()
            .expect("checks represented by cursor");
        let required = checks.iter().any(|c| c.required == Some(true));
        let selected: Vec<_> = checks
            .iter()
            .filter(|c| !required || c.required == Some(true))
            .collect();
        if selected.iter().all(|c| {
            !matches!(
                c.status,
                PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
            )
        }) {
            result.add(
                policy.checks_passed,
                EventKind::Other,
                &format!("passed:{:?}:{:?}", next.head, next.checks),
                vec![format!(
                    "- All {} {}{} passed{}.",
                    selected.len(),
                    if required { "required " } else { "" },
                    if selected.len() == 1 {
                        "check"
                    } else {
                        "checks"
                    },
                    commit
                )],
            );
        }
    }
    let through = time(&w.cursor.remarks_through)?;
    let fresh: Vec<_> = activity
        .map(|activity| {
            activity
                .comments
                .iter()
                .filter(|r| {
                    let Ok(at) = time(timestamp(r)) else {
                        return false;
                    };
                    (at > through || (at == through && !w.cursor.remark_ids.contains(&r.id)))
                        && r.author
                            .as_ref()
                            .is_none_or(|a| !a.login.eq_ignore_ascii_case(&activity.viewer))
                        && !is_coderabbit_acknowledgement(r)
                })
                .collect()
        })
        .unwrap_or_default();
    let render = |r: &PullRequestRemark| {
        format!(
            "  - {}: {}{}",
            r.author
                .as_ref()
                .map(|a| clip(&a.login, 256))
                .unwrap_or_else(|| "someone".into()),
            if r.body.trim().is_empty() {
                clip(r.review_state.as_deref().unwrap_or("reviewed"), 300)
            } else {
                clip(&r.body, 1200)
            },
            r.url
                .as_ref()
                .map(|u| format!(" {}", clip(u, 1024)))
                .unwrap_or_default()
        )
    };
    for mode in [Mode::React, Mode::KeepAsContext] {
        let remarks: Vec<_> = fresh
            .iter()
            .copied()
            .filter(|r| remark_mode(r, policy) == mode)
            .collect();
        if mode == Mode::KeepAsContext {
            for r in remarks {
                result.add(
                    mode,
                    EventKind::Comment,
                    &format!("remark:{}:{}", r.id, timestamp(r)),
                    vec!["- 1 new comment:".into(), render(r)],
                );
            }
        } else if !remarks.is_empty() {
            let mut lines = vec![format!(
                "- {} new {}:",
                remarks.len(),
                if remarks.len() == 1 {
                    "comment"
                } else {
                    "comments"
                }
            )];
            lines.extend(remarks.iter().map(|r| render(r)));
            result.add(mode, EventKind::Comment, "remarks", lines);
        }
    }
    let head_moved = w.cursor.head.is_some() && next.head != w.cursor.head;
    if conflict_allowed && next.conflicting && (!w.cursor.conflicting || head_moved) {
        result.add(
            policy.conflicts,
            EventKind::Other,
            &format!("conflict:{:?}", next.head),
            vec![format!(
                "- The branch now conflicts with {}.",
                clip(&detail.summary.base_branch, 256)
            )],
        );
    } else if conflict_allowed
        && !next.conflicting
        && next.rebase_required == Some(true)
        && (!w.cursor.rebase_notified || head_moved)
        && (w.cursor.rebase_required == Some(false)
            || (head_moved && w.cursor.rebase_required.is_some()))
    {
        result.add(
            policy.conflicts,
            EventKind::Other,
            &format!("rebase:{:?}", next.head),
            vec![format!(
                "- The branch requires a rebase onto {}.",
                clip(&detail.summary.base_branch, 256)
            )],
        );
    }
    Ok(result)
}

#[cfg(test)]
fn changes(
    w: &Watch,
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    next: &Cursor,
) -> Result<Vec<String>, String> {
    Ok(changes_with_policy(w, detail, activity, next, &Default::default(), true)?.react)
}
/// The closing note of a progress update (one per block when several PRs report together).
pub(super) const PROGRESS_NOTE: &str = "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.";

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
    fingerprint: Option<String>,
) -> Result<(), String> {
    let Some(detail) = detail else {
        return Ok(());
    };
    let _lock = host.inner.pr_watch_lock.lock().await;
    let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
    let Some(index) = watches
        .iter()
        .position(|w| w.generation == original.generation)
    else {
        return Ok(());
    };
    let complete_read = activity.is_some();
    // A final update, one on its way to the thread, or one an older build wrote stays as it is.
    let replacing = match watches[index].pending.as_ref() {
        None => None,
        Some(p) if p.ended || p.batch.is_some() => return Ok(()),
        Some(p) => match p.base.clone() {
            Some(base) => Some((base, p.since_ms, p.id.clone(), p.text.clone())),
            None => return Ok(()),
        },
    };
    let terminal = matches!(
        detail.summary.state,
        PullRequestState::Merged | PullRequestState::Closed
    );
    // Without the activity read a rebuilt update would miss the comments it carries: it waits
    // for the next complete read (a merge or close still replaces it).
    if replacing.is_some() && !complete_read && !terminal {
        return Ok(());
    }
    if complete_read {
        watches[index].watch_fingerprint = fingerprint;
        watches[index].fingerprint_skips = 0;
    }
    if let Some((base, ..)) = replacing.as_ref() {
        base.restore(&mut watches[index]);
    }
    let mut base = Base::of(&watches[index]);
    let legacy = std::mem::take(&mut watches[index].cursor.context);
    if !legacy.is_empty() {
        let text = clip(&legacy.join("\n"), MAX_EVENT_BYTES);
        let id = format!("legacy:{}", event_id(&text));
        remember_context(
            &mut watches[index],
            vec![RetainedEvent {
                id,
                text,
                comment: false,
            }],
        );
    }
    if let Some(pending) = watches[index].pending.as_ref()
        && pending.context_ids.is_empty()
        && let Some((_, text)) = pending
            .text
            .split_once("- Earlier watch events retained as context:\n")
    {
        let text = clip(text.trim_end_matches(PROGRESS_NOTE).trim(), MAX_EVENT_BYTES);
        let id = format!("legacy:{}", event_id(&text));
        remember_context(
            &mut watches[index],
            vec![RetainedEvent {
                id,
                text,
                comment: false,
            }],
        );
    }
    let mut next = if terminal {
        let mut next = watches[index].cursor.clone();
        next.state = detail.summary.state.clone();
        next.mergeability = detail.summary.mergeability.clone();
        next
    } else {
        cursor(&detail, activity.as_ref(), Some(&watches[index].cursor))?
    };
    if let Some(count) = approvals {
        next.workflow_approvals_required = Some(count);
        if detail.head_sha.is_some() && next.approval_head != detail.head_sha {
            next.approval_checks = None;
        }
        if detail.head_sha.is_some() {
            next.approval_head = detail.head_sha.clone();
        }
        if let Some(states) = approval_check_states(&detail) {
            next.approval_checks = Some(states);
        }
    }
    let policy = host.inner.settings.get().pull_request_watch_policy;
    let conflict_allowed = policy.conflict_max_idle_days.is_none_or(|days| {
        host.store()
            .card(&watches[index].thread_id)
            .as_ref()
            .and_then(|card| time(&card.updated_at).ok())
            .is_none_or(|updated| {
                chrono::Utc::now()
                    .signed_duration_since(updated)
                    .num_seconds()
                    <= i64::from(days) * 24 * 60 * 60
            })
    });
    let mut events = if terminal {
        WatchChanges::default()
    } else {
        changes_with_policy(
            &watches[index],
            &detail,
            activity.as_ref(),
            &next,
            &policy,
            conflict_allowed,
        )?
    };
    // GOAT 1 pullRequestWatch.ts:251-273,521-523 reports a head with no checks once.
    if !terminal
        && let Some(checks) = detail.checks.as_ref()
        && !checks.iter().any(|check| check.placeholder == Some(true))
    {
        let w = &mut watches[index];
        if next.head != w.cursor.head {
            w.checks_waiting_since_ms = None;
            w.no_checks_reported = false;
        }
        if checks.is_empty() {
            let now = chrono::Utc::now().timestamp_millis();
            let since = *w.checks_waiting_since_ms.get_or_insert(now);
            if !w.no_checks_reported && now.saturating_sub(since) >= 15 * 60_000 {
                let commit = next
                    .head
                    .as_ref()
                    .map(|sha| format!(" on {}", sha.chars().take(7).collect::<String>()))
                    .unwrap_or_default();
                let notice = format!(
                    "- No checks have reported{commit} after {} minutes. None may be configured to run on this change.",
                    (now - since) / 60_000
                );
                add_no_checks(&mut events, &policy, &next.head, notice);
                w.no_checks_reported = true;
            }
        } else {
            w.checks_waiting_since_ms = None;
            w.no_checks_reported = true;
        }
    }
    let new_retained_other = remember_context(&mut watches[index], events.context);
    // A pending wake is rebuilt from its base. Preserve the progress reset there as well,
    // because a repeated read will deduplicate the already-retained event.
    if new_retained_other {
        base.comment_wakes = 0;
    }
    let (count, comments_only) = comment_wake_count(
        watches[index].comment_wakes,
        next.head != watches[index].cursor.head,
        events.reacting_comments,
        events.reacting_other,
        new_retained_other,
    );
    watches[index].comment_wakes = count;
    let exhausted = comments_only && count >= 10;
    let mut lines = events.react;
    let mut context_ids = Vec::new();
    if (terminal || !lines.is_empty()) && !watches[index].retained_context.is_empty() {
        lines.push("- Earlier watch events retained as context:".to_owned());
        for event in &watches[index].retained_context {
            context_ids.push(event.id.clone());
            lines.push(event.text.clone());
        }
    }
    if complete_read {
        watches[index].failures = 0;
        watches[index].retry_at_ms = 0;
    }
    watches[index].checks_pending =
        compute_checks_pending(&detail, watches[index].no_checks_reported);
    let text = if terminal {
        let retained = if lines.is_empty() {
            String::new()
        } else {
            format!("\n{}", lines.join("\n"))
        };
        format!(
            "Pull request #{} ({}) was {}, so GOAT stopped watching it.{retained}",
            watches[index].pr.number,
            watches[index].url,
            if detail.summary.state == PullRequestState::Merged {
                "merged"
            } else {
                "closed"
            }
        )
    } else if !lines.is_empty() {
        format!(
            "Update on pull request #{} ({}), which GOAT is watching for you:\n{}\n\n{}",
            watches[index].pr.number,
            watches[index].url,
            lines.join("\n"),
            if exhausted {
                "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again."
            } else {
                PROGRESS_NOTE
            }
        )
    } else {
        // Nothing to report (a waiting update whose change went away is dropped).
        watches[index].cursor = next;
        watches[index].pending = None;
        save_and_sync(host, &watches).map_err(|e| e.to_string())?;
        drop(_lock);
        host.refresh_pr_card(&original.thread_id);
        return Ok(());
    };
    let ended = terminal || exhausted;
    // Persist a fresh ID with the pending wake; replay after a crash keeps that same ID.
    // Progress wakes are tagged `pr-watch:progress:` so the actor sets `background_wake`
    // (v1 `latestRunBackgroundWake`) only on non-terminal wakes. A waiting update whose text did
    // not change keeps its ID.
    let (id, since_ms) = match replacing {
        Some((_, since_ms, id, old_text)) if old_text == text && !ended => (id, since_ms),
        other => (
            if ended {
                format!("pr-watch:terminal:{}", crate::util::new_id("wake"))
            } else {
                format!("pr-watch:progress:{}", crate::util::new_id("wake"))
            },
            other.map_or_else(
                || chrono::Utc::now().timestamp_millis(),
                |(_, since, ..)| since,
            ),
        ),
    };
    watches[index].pending = Some(Pending {
        id,
        text,
        cursor: next,
        ended,
        batch: None,
        batch_of: None,
        base: (!ended).then_some(base),
        since_ms,
        context_ids,
    });
    save_and_sync(host, &watches).map_err(|e| e.to_string())?;
    drop(_lock);
    host.refresh_pr_card(&original.thread_id);
    Ok(())
}
#[derive(Debug)]
enum PollError {
    Read(String),
    RateLimited(Option<u64>),
    Delivery(String),
}

impl From<crate::forge::host::ForgeHostError> for PollError {
    fn from(error: crate::forge::host::ForgeHostError) -> Self {
        match error {
            crate::forge::host::ForgeHostError::RateLimited { retry_at } => {
                Self::RateLimited(retry_at)
            }
            other => Self::Read(other.to_string()),
        }
    }
}

async fn poll_one(host: &Host, w: Watch, fingerprint: Option<String>) -> Result<(), PollError> {
    // A final update, or one on its way to the thread, is only sent ([batch::flush]); a waiting
    // progress update is read again so the newest state replaces it.
    if w.pending
        .as_ref()
        .is_some_and(|p| p.ended || p.batch.is_some() || p.base.is_none())
    {
        return Ok(());
    }
    let (_, detail) = host
        .forge()
        .pull_request_get(w.cwd.clone(), w.pr.clone(), true, true)
        .await
        .map_err(PollError::from)?;
    let detail =
        detail.ok_or_else(|| PollError::Read("forge returned no pull request detail".into()))?;
    if host
        .forge()
        .update_linked_pr_summary(&w.thread_id, w.cwd.clone(), detail.summary.clone())
    {
        host.refresh_pr_card(&w.thread_id);
    }
    if matches!(
        detail.summary.state,
        PullRequestState::Merged | PullRequestState::Closed
    ) {
        return apply(host, &w, Some(detail), None, None, None)
            .await
            .map_err(PollError::Delivery);
    }
    let approvals = poll_approvals(&w, &detail, || workflow_approvals(host, &w.cwd, &w.pr)).await;
    let activity = host
        .forge()
        .pull_request_activity(w.cwd.clone(), w.pr.clone())
        .await
        .map_err(PollError::from)
        .and_then(|activity| {
            complete(&activity).map_err(PollError::Read)?;
            Ok(activity)
        });
    match activity {
        Ok(activity) => apply(
            host,
            &w,
            Some(detail),
            Some(activity),
            approvals,
            fingerprint,
        )
        .await
        .map_err(PollError::Delivery),
        Err(error) => {
            apply(host, &w, Some(detail), None, approvals, None)
                .await
                .map_err(PollError::Delivery)?;
            Err(error)
        }
    }
}
pub(crate) async fn sweep(host: &Host) -> Result<(), String> {
    let watches = {
        let _lock = host.inner.pr_watch_lock.lock().await;
        read(&path(host)).map_err(|e| e.to_string())?
    };
    // Pending updates are always rebuilt with full reads. Never let a fingerprint delay a
    // no-check deadline or a retry after a failed read.
    let now = chrono::Utc::now().timestamp_millis();
    let targets: Vec<_> = watches
        .iter()
        .filter(|watch| {
            eligible(host.inner.store.card(&watch.thread_id).as_ref())
                && watch.retry_at_ms <= now
                && watch.pending.is_none()
        })
        .map(|watch| {
            (
                watch.generation.clone(),
                (watch.cwd.clone(), watch.pr.clone()),
            )
        })
        .collect();
    let requests: Vec<_> = targets.iter().map(|(_, target)| target.clone()).collect();
    let values = host
        .forge()
        .pull_request_watch_fingerprints(&requests)
        .await;
    let fingerprints: HashMap<_, _> = targets
        .into_iter()
        .zip(values)
        .filter_map(|((id, _), value)| value.map(|value| (id, value)))
        .collect();
    let mut failed = false;
    for watch in watches {
        if !eligible(host.inner.store.card(&watch.thread_id).as_ref()) {
            remove_generation(host, &watch.generation)
                .await
                .map_err(|e| e.to_string())?;
            continue;
        }
        if watch.retry_at_ms > chrono::Utc::now().timestamp_millis() {
            continue;
        }
        let fingerprint = fingerprints.get(&watch.generation).cloned();
        let observed_now = chrono::Utc::now().timestamp_millis();
        let deadline_due = !watch.no_checks_reported
            && watch
                .checks_waiting_since_ms
                .is_some_and(|since| observed_now.saturating_sub(since) >= 15 * 60_000);
        let force = watch.pending.is_some()
            || watch.failures > 0
            || watch.checks_pending.is_none()
            || deadline_due;
        if !watch_fingerprints::needs_full_read(
            watch.watch_fingerprint.as_deref(),
            fingerprint.as_deref(),
            watch.fingerprint_skips,
            force,
        ) {
            let _lock = host.inner.pr_watch_lock.lock().await;
            let mut current = read(&path(host)).map_err(|e| e.to_string())?;
            if let Some(entry) = current
                .iter_mut()
                .find(|entry| entry.generation == watch.generation)
                && entry.pending.is_none()
                && entry.failures == 0
                && entry.watch_fingerprint == watch.watch_fingerprint
                && entry.fingerprint_skips == watch.fingerprint_skips
                && entry.checks_pending == watch.checks_pending
                && entry.checks_waiting_since_ms == watch.checks_waiting_since_ms
                && entry.no_checks_reported == watch.no_checks_reported
            {
                entry.fingerprint_skips = entry.fingerprint_skips.saturating_add(1);
                save_and_sync(host, &current).map_err(|e| e.to_string())?;
                continue;
            }
        }
        if let Err(error) = poll_one(host, watch.clone(), fingerprint).await {
            failed = true;
            tracing::warn!(thread = %watch.thread_id, error = ?error, "pull request watch poll failed");
            let _lock = host.inner.pr_watch_lock.lock().await;
            let mut watches = read(&path(host)).map_err(|e| e.to_string())?;
            if let Some(w) = watches
                .iter_mut()
                .find(|w| w.generation == watch.generation)
            {
                let now = chrono::Utc::now().timestamp_millis();
                match error {
                    PollError::RateLimited(retry_at) => {
                        w.retry_at_ms = retry_at
                            .and_then(|at| i64::try_from(at).ok())
                            .unwrap_or(now + 120_000)
                            .max(now + 120_000);
                    }
                    PollError::Read(ref message) => {
                        tracing::debug!(%message, "pull request watch read failed");
                        w.failures = w.failures.saturating_add(1);
                        let delay = (120_000_i64 * 2_i64.pow(w.failures.saturating_sub(1).min(4)))
                            .min(1_800_000);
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
                                text: waiting
                                    .map_or(stop.clone(), |text| format!("{text}\n\n{stop}")),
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
                    }
                }
                save_and_sync(host, &watches).map_err(|e| e.to_string())?;
            }
            drop(_lock);
        }
    }
    // Each thread gets its pending updates together, now if it is idle, else when its turn ends.
    let threads: BTreeSet<ThreadId> = {
        let _lock = host.inner.pr_watch_lock.lock().await;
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
pub(crate) fn start(host: &Host) {
    let weak = std::sync::Arc::downgrade(&host.inner);
    let task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(INTERVAL);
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn detail(status: &str) -> PullRequestDetail {
        serde_json::from_value(json!({
            "summary": { "host":"github.com", "repository":"acme/repo", "number":7,
                "url":"https://github.com/acme/repo/pull/7", "state":"open", "title":"example",
                "headBranch":"work", "baseBranch":"main", "isDraft":false, "updatedAt":null, "syncedAt":"now" },
            "headSha":"abc", "checks":[{"name":"test", "status":status, "description":null, "url":null, "required":true}]
        })).unwrap()
    }
    fn activity() -> PullRequestActivity {
        serde_json::from_value(json!({"comments":[], "commentsTruncated":false, "reviewThreadsTruncated":false, "viewer":"agent", "checkRuns":[]})).unwrap()
    }
    fn watch() -> Watch {
        Watch {
            generation: "generation".into(),
            thread_id: ThreadId::new("thread"),
            cwd: PathBuf::from("/repo"),
            pr: PullRequestRef {
                host: "github.com".into(),
                repository: "acme/repo".into(),
                number: 7.try_into().unwrap(),
            },
            url: "https://github.com/acme/repo/pull/7".into(),
            cursor: Cursor {
                merge_queue_removal: None,
                merge_queue_baselined: false,
                rebase_required: None,
                rebase_notified: false,
                head: Some("abc".into()),
                checks: None,
                remarks_through: "2026-01-01T00:00:00Z".into(),
                remark_ids: BTreeSet::new(),
                state: PullRequestState::Open,
                mergeability: None,
                conflicting: false,
                failed_checks: None,
                workflow_approvals_required: None,
                approval_head: None,
                approval_checks: None,
                context: Vec::new(),
            },
            pending: None,
            failures: 0,
            retry_at_ms: 0,
            comment_wakes: 0,
            checks_waiting_since_ms: None,
            no_checks_reported: false,
            delivered_wakes: Vec::new(),
            started_at: None,
            checks_pending: None,
            retained_context: Vec::new(),
            watch_fingerprint: None,
            fingerprint_skips: 0,
        }
    }

    #[test]
    fn newly_failed_checks_wake_while_others_run_and_do_not_repeat() {
        let mut w = watch();
        let mut d = detail("pending");
        d.checks.as_mut().unwrap().push(serde_json::from_value(json!({"name":"lint", "status":"pending", "description":null, "url":null, "required":false})).unwrap());
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        let lines = changes(&w, &d, None, &next).unwrap().join("\n");
        assert!(
            lines.contains("test") && lines.contains("required"),
            "{lines}"
        );
        w.cursor = next;
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    }

    #[test]
    fn newly_failed_checks_distinguish_advisory_and_unknown() {
        let mut w = watch();
        let mut d = detail("success");
        d.checks.as_mut().unwrap().extend([serde_json::from_value(json!({"name":"advisory", "status":"pending", "description":null, "url":null, "required":false})).unwrap(), serde_json::from_value(json!({"name":"unknown", "status":"pending", "description":null, "url":null})).unwrap()]);
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        d.checks.as_mut().unwrap()[1].status = PullRequestCheckStatus::Failure;
        d.checks.as_mut().unwrap()[2].status = PullRequestCheckStatus::Failure;
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        let lines = changes(&w, &d, None, &next).unwrap().join("\n");
        assert!(
            lines.contains("advisory") && lines.contains("unknown"),
            "{lines}"
        );
        assert!(
            lines.contains("advisory") && lines.contains("required status unknown"),
            "{lines}"
        );
    }

    #[test]
    fn incomplete_checks_preserve_failure_baseline_without_waking() {
        let mut w = watch();
        let mut d = detail("success");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
        d.checks.as_mut().unwrap().push(serde_json::from_value(json!({"name":"unread", "status":"pending", "description":null, "url":null, "placeholder":true})).unwrap());
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert_eq!(next.failed_checks, w.cursor.failed_checks);
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
        d.checks.as_mut().unwrap().pop();
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &d, None, &next)
                .unwrap()
                .join("\n")
                .contains("test")
        );
    }

    #[tokio::test]
    async fn approval_reads_only_when_head_or_checks_change() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let mut w = watch();
        let mut d = detail("pending");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        w.cursor.workflow_approvals_required = Some(0);
        w.cursor.approval_head = d.head_sha.clone();
        w.cursor.approval_checks = approval_check_states(&d);
        let read = || {
            calls.set(calls.get() + 1);
            async { Some(2) }
        };
        assert_eq!(poll_approvals(&w, &d, read).await, Some(0));
        assert_eq!(calls.get(), 0);
        d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
        assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
        assert_eq!(calls.get(), 1);
        w.cursor.approval_checks = approval_check_states(&d);
        d.head_sha = Some("newhead".into());
        assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
        assert_eq!(calls.get(), 2);
        w.cursor.workflow_approvals_required = None;
        d.head_sha = w.cursor.approval_head.clone();
        assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
        assert_eq!(calls.get(), 3);
        w.cursor.workflow_approvals_required = Some(0);
        d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Success;
        let failed_read = || {
            calls.set(calls.get() + 1);
            async { None }
        };
        assert_eq!(poll_approvals(&w, &d, failed_read).await, None);
        assert_eq!(poll_approvals(&w, &d, read).await, Some(2));
        assert_eq!(calls.get(), 5);
    }

    #[test]
    fn workflow_approval_transition_is_reported_once() {
        assert!(approval_change(Some(0), Some(2)).is_some());
        assert!(approval_change(Some(2), Some(2)).is_none());
        assert!(approval_change(Some(2), None).is_none());
        let mut w = watch();
        let d = detail("success");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        w.cursor.workflow_approvals_required = Some(0);
        let mut next = cursor(&d, None, Some(&w.cursor)).unwrap();
        next.workflow_approvals_required = Some(2);
        assert!(
            changes(&w, &d, None, &next)
                .unwrap()
                .join("\n")
                .contains("2 workflow runs are awaiting approval")
        );
        w.cursor = next;
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
    }

    #[test]
    fn old_cursor_deserializes_without_ci_transition_fields() {
        let mut old = serde_json::to_value(&watch().cursor).unwrap();
        let fields = old.as_object_mut().unwrap();
        fields.remove("failed_checks");
        fields.remove("workflow_approvals_required");
        let restored: Cursor = serde_json::from_value(old).unwrap();
        assert!(restored.failed_checks.is_none());
        assert!(restored.workflow_approvals_required.is_none());
    }

    #[test]
    fn policy_sorts_checks_and_bot_remarks_and_normalizes_allowlist() {
        use goat2_contracts::PullRequestWatchWakeMode as Mode;
        let mut w = watch();
        let mut d = detail("pending");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        w.cursor.remarks_through = "2026-01-01T00:00:00Z".into();
        d.checks.as_mut().unwrap()[0].status = PullRequestCheckStatus::Failure;
        let mut a = activity();
        a.comments = serde_json::from_value(json!([{"id":"bot", "kind":"issue-comment", "author":{"login":"Build[bot]", "isBot":true, "name":null, "avatarUrl":null}, "body":"coverage", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null}])).unwrap();
        let next = cursor(&d, Some(&a), Some(&w.cursor)).unwrap();
        let mut policy = goat2_contracts::PullRequestWatchPolicy {
            checks_failed: Mode::KeepAsContext,
            ..Default::default()
        };
        let mut next = next;
        next.workflow_approvals_required = Some(2);
        let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
        assert!(events.react.is_empty());
        assert!(
            events
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("2 workflow runs are awaiting approval")
        );
        assert!(
            events
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("Checks failed")
        );
        assert!(
            !events
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("coverage")
        );
        policy.allowed_bot_logins.push("BUILD".into());
        let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
        assert!(events.react.join("\n").contains("coverage"));
        policy.allowed_bot_logins.clear();
        policy.bot_remarks = Mode::KeepAsContext;
        let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
        assert!(
            events
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("coverage")
        );
        policy.checks_failed = Mode::Ignore;
        let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
        assert!(
            !events
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("Checks failed")
        );
        let mut retained = next;
        retained.context = events.context.iter().map(|e| e.text.clone()).collect();
        let restored: Cursor =
            serde_json::from_str(&serde_json::to_string(&retained).unwrap()).unwrap();
        assert!(restored.context.join("\n").contains("coverage"));
    }

    #[test]
    fn conflict_policy_respects_idle_limit() {
        use goat2_contracts::PullRequestWatchWakeMode as Mode;
        let mut w = watch();
        let mut d = detail("success");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        d.summary.mergeability = Some(PullRequestMergeability::Conflicting);
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        let policy = goat2_contracts::PullRequestWatchPolicy {
            conflicts: Mode::KeepAsContext,
            ..Default::default()
        };
        assert!(
            changes_with_policy(&w, &d, None, &next, &policy, false)
                .unwrap()
                .context
                .is_empty()
        );
        assert!(
            changes_with_policy(&w, &d, None, &next, &policy, true)
                .unwrap()
                .context
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                .contains("conflicts")
        );
    }

    #[test]
    fn no_checks_obeys_failed_checks_policy() {
        use goat2_contracts::PullRequestWatchWakeMode as Mode;
        for mode in [Mode::React, Mode::KeepAsContext, Mode::Ignore] {
            let policy = goat2_contracts::PullRequestWatchPolicy {
                checks_failed: mode,
                checks_passed: Mode::Ignore,
                ..Default::default()
            };
            let mut events = WatchChanges::default();
            add_no_checks(
                &mut events,
                &policy,
                &Some("head".into()),
                "- No checks".into(),
            );
            assert_eq!(!events.react.is_empty(), mode == Mode::React);
            assert_eq!(!events.context.is_empty(), mode == Mode::KeepAsContext);
        }
    }

    #[test]
    fn ten_comment_wakes_do_not_reset_for_previously_retained_check_context() {
        let mut count = 0;
        let mut w = watch();
        remember_context(
            &mut w,
            vec![RetainedEvent {
                id: "old-check".into(),
                text: "- Checks failed".into(),
                comment: false,
            }],
        );
        for expected in 1..=10 {
            let (next, comments_only) = comment_wake_count(count, false, true, false, false);
            assert!(comments_only);
            assert_eq!(next, expected);
            count = next;
        }
        assert_eq!(comment_wake_count(count, false, true, false, true).0, 1);
    }

    #[test]
    fn merge_queue_removal_obeys_failed_checks_policy() {
        use goat2_contracts::PullRequestWatchWakeMode as Mode;
        let mut w = watch();
        let d = detail("success");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        let mut raw = serde_json::to_value(&d).unwrap();
        raw["mergeQueueRemoval"] =
            json!({"id":"new", "removedAt":"2026-01-01T00:00:01Z", "reason":"checks failed"});
        let d: PullRequestDetail = serde_json::from_value(raw).unwrap();
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        for mode in [Mode::React, Mode::KeepAsContext, Mode::Ignore] {
            let policy = goat2_contracts::PullRequestWatchPolicy {
                checks_failed: mode,
                ..Default::default()
            };
            let events = changes_with_policy(&w, &d, None, &next, &policy, true).unwrap();
            assert_eq!(!events.react.is_empty(), mode == Mode::React);
            assert_eq!(!events.context.is_empty(), mode == Mode::KeepAsContext);
        }
    }

    #[test]
    fn coderabbit_acknowledgements_do_not_wake_allowed_bots() {
        let mut w = watch();
        let d = detail("success");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        w.cursor.remarks_through = "2026-01-01T00:00:00Z".into();
        let mut a = activity();
        a.comments = serde_json::from_value(json!([{"id":"ack", "kind":"issue-comment", "author":{"login":"coderabbitai[bot]", "isBot":true, "name":null, "avatarUrl":null}, "body":"<!-- This is an auto-generated reply by CodeRabbit --><details><summary>Actions performed</summary><dl><dd><br>Full review triggered.</dd></dl></details>", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null}])).unwrap();
        let next = cursor(&d, Some(&a), Some(&w.cursor)).unwrap();
        let policy = goat2_contracts::PullRequestWatchPolicy {
            allowed_bot_logins: vec!["coderabbitai".into()],
            ..Default::default()
        };
        let events = changes_with_policy(&w, &d, Some(&a), &next, &policy, true).unwrap();
        assert!(events.react.is_empty());
        assert!(events.context.is_empty());
    }

    #[test]
    fn retained_context_has_event_and_byte_bounds() {
        let mut w = watch();
        let mut d = detail("pending");
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        d.checks = Some((0..120).map(|n| serde_json::from_value(json!({"name":format!("{n}{}", "x".repeat(8000)), "status":"failure", "description":null, "url": format!("https://example.com/{}", "y".repeat(8000)), "required":false})).unwrap()).collect());
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        let policy = goat2_contracts::PullRequestWatchPolicy {
            checks_failed: goat2_contracts::PullRequestWatchWakeMode::KeepAsContext,
            ..Default::default()
        };
        let events = changes_with_policy(&w, &d, None, &next, &policy, true).unwrap();
        assert!(events.context.len() <= 100);
        assert!(
            events
                .context
                .iter()
                .map(|e| e.text.len() + e.id.len())
                .sum::<usize>()
                <= 32768
        );
        assert!(context_bytes(&events.context) <= MAX_RETAINED_BYTES);
    }

    #[test]
    fn merge_queue_removal_wakes_once_and_survives_restart() {
        let mut w = watch();
        let initial = detail("success");
        w.cursor = cursor(&initial, Some(&activity()), None).unwrap();
        let mut raw = serde_json::to_value(&initial).unwrap();
        raw["mergeQueueRemoval"] =
            json!({"id":"one", "removedAt":"2026-01-01T00:00:01Z", "reason":"checks failed"});
        let removed: PullRequestDetail = serde_json::from_value(raw.clone()).unwrap();
        let next = cursor(&removed, Some(&activity()), Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &removed, Some(&activity()), &next)
                .unwrap()
                .iter()
                .any(|s| s.contains("checks failed"))
        );
        w.cursor = serde_json::from_str(&serde_json::to_string(&next).unwrap()).unwrap();
        let next = cursor(&removed, Some(&activity()), Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &removed, Some(&activity()), &next)
                .unwrap()
                .is_empty()
        );
        let queued = cursor(&initial, Some(&activity()), Some(&w.cursor)).unwrap();
        w.cursor = queued;
        raw["mergeQueueRemoval"]["id"] = json!("two");
        let removed_again: PullRequestDetail = serde_json::from_value(raw.clone()).unwrap();
        let next = cursor(&removed_again, Some(&activity()), Some(&w.cursor)).unwrap();
        assert_eq!(
            changes(&w, &removed_again, Some(&activity()), &next)
                .unwrap()
                .len(),
            1
        );
        raw["mergeQueueRemoval"]["reason"] = json!("merged");
        let merged: PullRequestDetail = serde_json::from_value(raw).unwrap();
        let next = cursor(&merged, Some(&activity()), Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &merged, Some(&activity()), &next)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rebase_transition_is_baselined_deduplicated_and_rearmed() {
        let mut w = watch();
        let mut d = detail("success");
        d.summary.rebase_required = Some(true);
        w.cursor = cursor(&d, Some(&activity()), None).unwrap();
        let next = cursor(&d, Some(&activity()), Some(&w.cursor)).unwrap();
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
        d.summary.rebase_required = Some(false);
        w.cursor = cursor(&d, None, Some(&w.cursor)).unwrap();
        d.summary.rebase_required = Some(true);
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &d, None, &next)
                .unwrap()
                .iter()
                .any(|line| line.contains("rebase"))
        );
        w.cursor = next;
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
        d.summary.rebase_required = Some(false);
        w.cursor = cursor(&d, None, Some(&w.cursor)).unwrap();
        d.summary.rebase_required = Some(true);
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert!(changes(&w, &d, None, &next).unwrap().is_empty());
        d.head_sha = Some("def".into());
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert_eq!(
            changes(&w, &d, None, &next)
                .unwrap()
                .iter()
                .filter(|line| line.contains("rebase"))
                .count(),
            1
        );
        d.summary.mergeability = Some(PullRequestMergeability::Conflicting);
        let next = cursor(&d, None, Some(&w.cursor)).unwrap();
        assert_eq!(
            changes(&w, &d, None, &next)
                .unwrap()
                .iter()
                .filter(|line| line.contains("branch"))
                .count(),
            1
        );
        let mut persisted = serde_json::to_value(&w.cursor).unwrap();
        persisted.as_object_mut().unwrap().remove("rebase_required");
        let _: Cursor = serde_json::from_value(persisted).unwrap();
    }

    #[tokio::test]
    async fn unregister_waiting_for_caller_fence_does_not_block_actor_stop() {
        use crate::api::Caller;
        use crate::core::HostOptions;
        use crate::core::commands::{NewThread, create_thread};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{ModelSelection, RunId, RuntimeMode, ThreadKind};
        use std::{future::poll_fn, sync::Arc, task::Poll};
        use tokio::time::timeout;

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let host = Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let new_thread = |title: &str| {
            create_thread(
                &host,
                None,
                NewThread {
                    project_id: None,
                    kind: ThreadKind::User,
                    side_chat_of: None,
                    title: title.into(),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    engine: goat2_contracts::EngineConfig {
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-5.3-codex".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::ApprovalRequired,
                        cwd: dir.path().display().to_string(),
                    },
                    bot_work_kind: None,
                },
            )
            .unwrap()
            .id
        };
        let a = new_thread("caller A");
        let b = new_thread("thread B");
        let run_id = RunId::new("active-run");
        host.runtime_update(&a, |rt| rt.active_run = Some(run_id.clone()));
        let caller = Caller {
            process_generation: 1,
            thread_id: a.clone(),
            run_id,
            kind: ThreadKind::User,
        };
        let mut a_watch = watch();
        a_watch.thread_id = a.clone();
        let mut b_watch = watch();
        b_watch.thread_id = b.clone();
        save(&path(&host), &[a_watch, b_watch]).unwrap();

        let fence = host.fence(&caller).await.unwrap();
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let task_host = host.clone();
        let task_a = a.clone();
        let unregister_task = tokio::spawn(async move {
            let mut future = Box::pin(unregister(&task_host, &caller, &task_a, None));
            // A single poll runs unregister until it actually waits on the held fence.
            let first = poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await;
            assert!(first.is_pending(), "unregister unexpectedly completed");
            parked_tx.send(()).unwrap();
            future.await
        });
        timeout(Duration::from_secs(10), parked_rx)
            .await
            .expect("unregister was not polled")
            .expect("unregister task failed before parking");
        assert!(
            host.inner.pr_watch_lock.try_lock().is_ok(),
            "unregister holds pr_watch_lock while waiting for the caller fence"
        );
        let (reply, stopped) = tokio::sync::oneshot::channel();
        host.actor(&b)
            .unwrap()
            .send(Msg::Stop {
                hold: false,
                reply: Some(reply),
            })
            .unwrap();
        timeout(Duration::from_secs(10), stopped)
            .await
            .expect("stopping thread B blocked behind unregister")
            .unwrap()
            .unwrap();
        let remaining = read(&path(&host)).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].thread_id, a);
        drop(fence);
        assert!(
            timeout(Duration::from_secs(10), unregister_task)
                .await
                .expect("unregister did not finish after releasing the fence")
                .unwrap()
                .unwrap()
        );
        assert!(read(&path(&host)).unwrap().is_empty());
    }
    #[test]
    fn cursor_preserves_boundaries_and_rejects_partial_activity() {
        let w = watch();
        let mut a = activity();
        a.comments = serde_json::from_value(json!([
            {"id":"own", "kind":"issue-comment", "author":{"login":"agent", "name":null, "avatarUrl":null}, "body":"mine", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null},
            {"id":"review", "kind":"review", "author":{"login":"reviewer", "name":null, "avatarUrl":null}, "body":"", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":"APPROVED"}
        ])).unwrap();
        let next = cursor(&detail("success"), Some(&a), Some(&w.cursor)).unwrap();
        assert_eq!(next.remark_ids.len(), 2);
        let lines = changes(&w, &detail("success"), Some(&a), &next)
            .unwrap()
            .join("\n");
        assert!(lines.contains("All 1 required check passed"));
        assert!(lines.contains("reviewer: APPROVED"));
        assert!(!lines.contains("agent: mine"));
        let mut updated = w.clone();
        updated.cursor = next;
        let unchanged = cursor(&detail("success"), Some(&a), Some(&updated.cursor)).unwrap();
        assert!(
            changes(&updated, &detail("success"), Some(&a), &unchanged)
                .unwrap()
                .is_empty()
        );
        a.review_threads_truncated = true;
        assert!(cursor(&detail("success"), Some(&a), Some(&updated.cursor)).is_err());
    }

    #[test]
    fn bot_remarks_are_ignored_but_advance_the_cursor() {
        let mut w = watch();
        w.cursor.checks = gate(detail("success").checks.as_ref());
        let mut a = activity();
        a.comments = serde_json::from_value(json!([
            {"id":"typed", "kind":"issue-comment", "author":{"login":"machine", "isBot":true, "name":null, "avatarUrl":null}, "body":"typed", "createdAt":"2026-01-01T00:00:01Z", "editedAt":null, "url":null, "path":null, "reviewState":null},
            {"id":"suffix", "kind":"issue-comment", "author":{"login":"robot[BOT]", "name":null, "avatarUrl":null}, "body":"suffix", "createdAt":"2026-01-01T00:00:02Z", "editedAt":null, "url":null, "path":null, "reviewState":null}
        ])).unwrap();
        let next = cursor(&detail("success"), Some(&a), Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &detail("success"), Some(&a), &next)
                .unwrap()
                .is_empty()
        );
        assert_eq!(next.remarks_through, "2026-01-01T00:00:02Z");
        assert!(next.remark_ids.contains("suffix"));
    }

    #[test]
    fn recorded_github_bot_activity_is_filtered_after_helper_normalization() {
        // The helper driver test verifies this exact output against recorded GitHub responses.
        let activity: PullRequestActivity = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/forge-helper/test/fixtures/pr-watch/github-normalized.json"
        )))
        .unwrap();
        let mut w = watch();
        w.cursor.checks = gate(detail("success").checks.as_ref());
        for kind in ["issue-comment", "review-comment", "review"] {
            assert!(activity.comments.iter().any(
                |r| r.kind == kind && r.author.as_ref().is_some_and(|a| a.is_bot == Some(true))
            ));
        }
        let next = cursor(&detail("success"), Some(&activity), Some(&w.cursor)).unwrap();
        assert!(
            changes(&w, &detail("success"), Some(&activity), &next)
                .unwrap()
                .is_empty()
        );
        assert_eq!(next.remark_ids.len(), 1);
    }

    #[tokio::test]
    async fn register_ui_holds_pr_watch_lock_before_linking_and_mcp_register_rejects_dismissed() {
        use crate::api::Caller;
        use crate::core::HostOptions;
        use crate::core::commands::{NewThread, create_thread};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::forge::host::{ForgeHostConfig, ForgePollCadence};
        use crate::forge::protocol::{
            PullRequestActivity as ProtoActivity, PullRequestCheck as ProtoCheck,
            PullRequestDetail as ProtoDetail,
        };
        use crate::forge::{
            ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef as ForgePrRef,
        };
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{ModelSelection, RunId, RuntimeMode, ThreadKind};
        use std::num::NonZeroU32;
        use std::sync::{Arc, Mutex};
        use tokio::sync::Notify;
        use tokio::time::timeout;

        fn proto_detail() -> ProtoDetail {
            ProtoDetail {
                merge_queue: None,
                merge_queue_removal: None,
                closing_issues: None,
                maintainer_can_modify: None,
                can_edit_maintainer_edits: None,
                summary: detail("pending").summary,
                body: Some(String::new()),
                head_sha: Some("abc".into()),
                reviewers: Some(Vec::new()),
                checks: Some(vec![ProtoCheck {
                    name: "ci".into(),
                    status: "pending".into(),
                    description: None,
                    url: None,
                    required: Some(true),
                    placeholder: None,
                }]),
                merge_state_status: None,
                behind_by: None,
                merge_capabilities: None,
            }
        }

        struct GatedBackend {
            entered: Arc<Notify>,
            release: Arc<Notify>,
            armed: Mutex<bool>,
        }

        #[async_trait::async_trait]
        impl ForgeBackend for GatedBackend {
            async fn read_pull_request(
                &self,
                _req: &ForgePrRef,
            ) -> Result<goat2_contracts::PullRequestSummary, ForgeBackendError> {
                Ok(proto_detail().summary)
            }
            async fn read_detail(
                &self,
                _req: &ForgePrRef,
            ) -> Result<ProtoDetail, ForgeBackendError> {
                let should_wait = {
                    let mut armed = self.armed.lock().unwrap();
                    let was = *armed;
                    *armed = false;
                    was
                };
                if should_wait {
                    self.entered.notify_one();
                    self.release.notified().await;
                }
                Ok(proto_detail())
            }
            async fn read_activity(
                &self,
                _req: &ForgePrRef,
            ) -> Result<ProtoActivity, ForgeBackendError> {
                Ok(ProtoActivity {
                    comments: Vec::new(),
                    check_runs: Vec::new(),
                    viewer: "agent".into(),
                    comments_truncated: false,
                    review_threads_truncated: false,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let backend = Arc::new(GatedBackend {
            entered: entered.clone(),
            release: release.clone(),
            armed: Mutex::new(true),
        });
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        opts.forge = Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend.clone())),
            helper: None,
            pr_driver: None,
            text_generator: None,
            credential_source: None,
            cli_credentials: None,
            azure_credentials: None,
            gitea_credentials: None,
            github_app: None,
            poll: ForgePollCadence {
                open_interval: Duration::from_secs(600),
                checks_pending_interval: Duration::from_secs(600),
                merged_interval: Duration::from_secs(600),
            },
            git: Default::default(),
        });
        let host = Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let tid = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                bot_work_kind: None,
                side_chat_of: None,
                title: "Race test".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
            },
        )
        .unwrap()
        .id;
        let pr = PullRequestRef {
            host: "github.com".into(),
            repository: "acme/repo".into(),
            number: NonZeroU32::new(7).unwrap(),
        };

        // 1. Start register_ui, pause inside snapshot, then hold pr_watch_lock while releasing
        //    snapshot. register_ui MUST NOT call try_link_thread_pr before acquiring pr_watch_lock.
        let reg_host = host.clone();
        let reg_tid = tid.clone();
        let reg_cwd = dir.path().to_path_buf();
        let reg_pr = pr.clone();
        let reg_task =
            tokio::spawn(
                async move { register_ui(&reg_host, reg_tid, reg_cwd, reg_pr, None).await },
            );
        timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("register_ui entered snapshot");

        let lock_guard = host.inner.pr_watch_lock.lock().await;
        release.notify_one();
        // Give register_ui a chance to proceed past snapshot up to pr_watch_lock.
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            host.forge().linked_thread_prs(&tid).is_empty(),
            "register_ui must NOT link the PR before acquiring pr_watch_lock (would race unlink)"
        );
        drop(lock_guard);
        let _ = timeout(Duration::from_secs(5), reg_task)
            .await
            .expect("register_ui finished")
            .unwrap()
            .unwrap();
        assert_eq!(host.forge().linked_thread_prs(&tid).len(), 1);
        assert_eq!(read(&path(&host)).unwrap().len(), 1);

        // 2. MCP register must refuse to create a watch if the PR was unlinked/tombstoned while
        //    snapshot() was in flight!
        let _ = unregister_without_caller(&host, &tid, &pr).await.unwrap();
        let run_id = RunId::new("mcp-watch-run");
        host.runtime_update(&tid, |rt| rt.active_run = Some(run_id.clone()));
        let caller = Caller {
            process_generation: 1,
            thread_id: tid.clone(),
            run_id,
            kind: ThreadKind::User,
        };
        *backend.armed.lock().unwrap() = true;
        let mcp_host = host.clone();
        let mcp_tid = tid.clone();
        let mcp_cwd = dir.path().to_path_buf();
        let mcp_pr = pr.clone();
        let mcp_task = tokio::spawn(async move {
            register(
                &mcp_host,
                &caller,
                mcp_tid,
                mcp_cwd,
                mcp_pr,
                "https://github.com/acme/repo/pull/7".into(),
            )
            .await
        });
        timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("mcp register entered snapshot");
        // Unlink the PR while MCP snapshot() is in flight!
        assert!(host.forge().unlink_thread_pr(&tid, &pr).unwrap());
        release.notify_one();
        let mcp_res = timeout(Duration::from_secs(5), mcp_task)
            .await
            .expect("mcp register finished")
            .unwrap();
        assert!(
            mcp_res.is_err(),
            "MCP watch registration must refuse when PR was unlinked/tombstoned during snapshot"
        );
        assert!(
            read(&path(&host)).unwrap().is_empty(),
            "no hidden live watch may exist for an unlinked/tombstoned PR"
        );
        host.shutdown().await;
    }
}
