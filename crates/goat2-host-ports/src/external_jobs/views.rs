//! Jobs as clients see them: the stored record with live counts, a job's detail, and actions on all its threads.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::BoxFuture;
use futures_util::{FutureExt as _, StreamExt as _};
use goat2_contracts::{
    ArtifactRecord, CommandError, EXTERNAL_JOB_ACTIVE_THREADS_MAX, EXTERNAL_JOB_LINKS_MAX,
    EXTERNAL_JOB_PAGE_DEFAULT, EXTERNAL_JOB_PAGE_MAX, ExternalJob, ExternalJobActionFailure,
    ExternalJobActionResult, ExternalJobDetail, ExternalJobId, ExternalJobListPage,
    ExternalJobListState, ExternalJobPullRequest, LatestRunOutcome, MachineRef, ThreadCard,
    ThreadId, ThreadStatus,
};
use goat2_mesh::cards::{is_active_card, is_inbox_card};

use super::{ExternalJobStore, JobError, JobRow, JobThread};
use crate::api::{Command, CommandReply, WsHost};
use crate::util::{new_id, rfc3339_from_ms};

/// Most artifact pages one count reads (100 a page).
const ARTIFACT_PAGES_MAX: usize = 50;
/// Most threads one job action changes at a time.
const ACTION_CONCURRENCY: usize = 8;

/// Artifacts of this machine by the thread that made them, newest first.
pub type ArtifactIndex = HashMap<ThreadId, Vec<ArtifactRecord>>;

/// The job store of `host`. The first call records jobs again that a card names and the file does not hold, and puts
/// this host's job threads on other machines under their jobs in the remote cards.
pub fn open(host: &dyn WsHost, data_dir: &Path) -> Result<Arc<ExternalJobStore>, JobError> {
    let store = ExternalJobStore::shared(data_dir)?;
    if store.first_use() {
        store.recover(&host.store().cards(), now_ms())?;
    }
    if let Some(hub) = host.remote_cards() {
        let labels = store.clone();
        hub.set_card_labels(Arc::new(move |node, card| {
            let thread = JobThread {
                machine: Some(node.to_owned()),
                thread_id: card.id.clone(),
            };
            if let Some(binding) = labels.binding(&thread) {
                card.external_job_id = Some(binding.job_id);
                card.origin_client = Some(binding.origin);
            }
        }));
    }
    Ok(store)
}

pub fn now_ms() -> i64 {
    goat2_host_kit::primitives::now_ms_i64()
}

fn wire_time(ms: i64) -> String {
    rfc3339_from_ms(u64::try_from(ms).unwrap_or_default())
}

impl From<JobError> for CommandError {
    fn from(error: JobError) -> Self {
        use crate::api::ErrorCode;
        let code = match error.reason {
            "invalid_params" => ErrorCode::InvalidRequest,
            "job_not_found" => ErrorCode::NotFound,
            "limit_reached" => ErrorCode::ResourceExhausted,
            _ => ErrorCode::Unavailable,
        };
        CommandError {
            retryable: code == ErrorCode::Unavailable,
            code,
            reason: error.reason.to_owned(),
            message: error.message,
            details: None,
        }
    }
}

/// Whether a thread of this host still exists. One on another machine counts as existing: only that machine knows.
pub fn thread_exists(host: &dyn WsHost, thread: &JobThread) -> bool {
    thread.machine.is_some() || host.store().card(&thread.thread_id).is_some()
}

fn waits(card: &ThreadCard) -> bool {
    is_inbox_card(card)
}

fn active(card: &ThreadCard) -> bool {
    is_active_card(card) || waits(card)
}

fn failed(card: &ThreadCard) -> bool {
    card.status == ThreadStatus::Failed || card.latest_run_outcome == Some(LatestRunOutcome::Failed)
}

/// This host's cards of `threads`, from the card index: a feed and a list count threads whose logs nobody opened since
/// the start, and must not fold them.
fn local_cards<'a>(
    host: &dyn WsHost,
    threads: impl IntoIterator<Item = &'a JobThread>,
) -> HashMap<ThreadId, ThreadCard> {
    let ids: HashSet<&ThreadId> = threads
        .into_iter()
        .filter(|thread| thread.machine.is_none())
        .map(|thread| &thread.thread_id)
        .collect();
    if ids.is_empty() {
        return HashMap::new();
    }
    host.store()
        .cards_where(&mut |card| ids.contains(&card.id))
        .into_iter()
        .map(|card| (card.id.clone(), card))
        .collect()
}

/// The served cards of a job's threads, and how many run on another machine whose card is not held here. A thread
/// deleted on this host is in neither.
fn cards(host: &dyn WsHost, threads: &[JobThread]) -> (Vec<ThreadCard>, u32) {
    served_cards(host, &local_cards(host, threads), threads)
}

fn served_cards(
    host: &dyn WsHost,
    local: &HashMap<ThreadId, ThreadCard>,
    threads: &[JobThread],
) -> (Vec<ThreadCard>, u32) {
    let hub = host.remote_cards();
    let mut unavailable = 0;
    let mut found = Vec::with_capacity(threads.len());
    for thread in threads {
        match &thread.machine {
            None => {
                if let Some(card) = local.get(&thread.thread_id) {
                    found.push(host.serve_snapshot_card(card.clone()).0);
                }
            }
            Some(node) => match hub.as_ref().and_then(|h| h.card(node, &thread.thread_id)) {
                Some(card) => found.push((*card).clone()),
                None => unavailable += 1,
            },
        }
    }
    (found, unavailable)
}

fn pull_requests(cards: &[ThreadCard]) -> Vec<ExternalJobPullRequest> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for card in cards {
        for pr in card.pull_requests.iter().flatten() {
            let id = (
                pr.host.to_ascii_lowercase(),
                pr.repository.to_ascii_lowercase(),
                pr.number,
            );
            if seen.insert(id) {
                found.push(ExternalJobPullRequest {
                    thread_id: card.id.clone(),
                    machine: card.machine.clone(),
                    pull_request: pr.clone(),
                });
            }
        }
    }
    found
}

fn counted(
    row: &JobRow,
    cards: &[ThreadCard],
    unavailable: u32,
    artifacts: &ArtifactIndex,
) -> ExternalJob {
    let count = |test: &dyn Fn(&ThreadCard) -> bool| {
        u32::try_from(cards.iter().filter(|card| test(card)).count()).unwrap_or(u32::MAX)
    };
    let running = count(&is_active_card);
    let needs_you = count(&waits);
    let artifact_count: usize = cards
        .iter()
        .filter(|card| card.machine.is_none())
        .filter_map(|card| artifacts.get(&card.id))
        .map(Vec::len)
        .sum();
    ExternalJob {
        job_id: row.job_id.clone(),
        job_key: row.job_key.clone(),
        grouping: row.grouping.clone(),
        title: row.title.clone(),
        origin_client: row.origin.clone(),
        project_id: row.project_id.clone(),
        repo: row.repo.clone(),
        branch: row.branch.clone(),
        created_at: wire_time(row.created_ms),
        updated_at: wire_time(row.updated_ms),
        archived_at: row.archived_ms.map(wire_time),
        active: running > 0 || needs_you > 0,
        total_threads: count(&|_| true).saturating_add(unavailable),
        running_threads: running,
        needs_you_threads: needs_you,
        done_threads: count(&|card| !active(card) && !failed(card)),
        failed_threads: count(&|card| !active(card) && failed(card)),
        unavailable_threads: unavailable,
        unread_threads: count(&|card| card.unread),
        pr_count: u32::try_from(pull_requests(cards).len()).unwrap_or(u32::MAX),
        artifact_count: u32::try_from(artifact_count).unwrap_or(u32::MAX),
    }
}

/// One job with its counts now.
pub fn job(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    row: &JobRow,
    artifacts: &ArtifactIndex,
) -> ExternalJob {
    let (cards, unavailable) = cards(host, &store.threads(&row.job_id));
    counted(row, &cards, unavailable, artifacts)
}

/// Several jobs with their counts now, from one read of the card index.
pub fn jobs(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    rows: &[JobRow],
    artifacts: &ArtifactIndex,
) -> Vec<ExternalJob> {
    let threads: Vec<Vec<JobThread>> = rows.iter().map(|row| store.threads(&row.job_id)).collect();
    let local = local_cards(host, threads.iter().flatten());
    rows.iter()
        .zip(&threads)
        .map(|(row, threads)| {
            let (cards, unavailable) = served_cards(host, &local, threads);
            counted(row, &cards, unavailable, artifacts)
        })
        .collect()
}

/// The list a job belongs in: work first, then whether the person archived it.
pub fn list_state(job: &ExternalJob) -> ExternalJobListState {
    if job.active {
        ExternalJobListState::Active
    } else if job.archived_at.is_some() {
        ExternalJobListState::Archived
    } else {
        ExternalJobListState::Past
    }
}

/// Every artifact this host lists, by thread. Empty when artifacts are off.
pub async fn artifact_index(host: &dyn WsHost) -> ArtifactIndex {
    let mut index = ArtifactIndex::new();
    let mut cursor = None;
    for _ in 0..ARTIFACT_PAGES_MAX {
        let answer = host
            .command(Command::ArtifactList {
                req_id: new_id("jobs"),
                client_request_id: new_id("jobs"),
                project_id: None,
                thread_id: None,
                kind: None,
                limit: Some(100),
                cursor: cursor.take(),
                machine: None,
            })
            .await;
        let Some(page) = answer.ok().and_then(|value| value.artifact_list) else {
            break;
        };
        for artifact in page.artifacts {
            if let Some(thread) = artifact.thread_id.clone() {
                index.entry(thread).or_default().push(artifact);
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    index
}

fn encode<T: serde::Serialize>(value: &T) -> Option<String> {
    serde_json::to_vec(value)
        .ok()
        .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
}

fn decode<T: serde::de::DeserializeOwned>(cursor: &str) -> Result<T, JobError> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| JobError {
            reason: "invalid_params",
            message: "The cursor is not one this host made.".to_owned(),
        })
}

/// One page of jobs in `state` (None: every job), all or one client's, latest launch first.
pub fn list(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    artifacts: &ArtifactIndex,
    origin_key: Option<&str>,
    state: Option<&ExternalJobListState>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<ExternalJobListPage, JobError> {
    let limit = limit.unwrap_or(EXTERNAL_JOB_PAGE_DEFAULT);
    if limit == 0 || limit > EXTERNAL_JOB_PAGE_MAX {
        return Err(JobError {
            reason: "invalid_params",
            message: format!("limit must be 1 to {EXTERNAL_JOB_PAGE_MAX}."),
        });
    }
    let after: Option<(i64, ExternalJobId)> = cursor.map(decode).transpose()?;
    let rows = store.jobs(origin_key);
    let served = jobs(host, store, &rows, artifacts);
    let rows: Vec<(JobRow, ExternalJob)> = rows
        .into_iter()
        .zip(served)
        .filter(|(_, served)| state.is_none_or(|state| list_state(served) == *state))
        .collect();
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    let mut left = rows.into_iter().filter(|(row, _)| {
        after
            .as_ref()
            .is_none_or(|after| (row.updated_ms, &row.job_id) < (after.0, &after.1))
    });
    let page: Vec<(JobRow, ExternalJob)> = left.by_ref().take(limit as usize).collect();
    let next_cursor = match (left.next(), page.last()) {
        (Some(_), Some((row, _))) => encode(&(row.updated_ms, &row.job_id)),
        _ => None,
    };
    Ok(ExternalJobListPage {
        jobs: page.into_iter().map(|(_, served)| served).collect(),
        total,
        next_cursor,
    })
}

type ThreadKey = (Reverse<i64>, String, ThreadId);

/// Newest activity first; the machine and id make the order total.
fn thread_key(card: &ThreadCard) -> ThreadKey {
    let at = card.last_activity_at.as_deref().unwrap_or(&card.updated_at);
    let ms = chrono::DateTime::parse_from_rfc3339(at).map_or(0, |t| t.timestamp_millis());
    let machine = card
        .machine
        .as_ref()
        .map(|m| m.node_id.clone())
        .unwrap_or_default();
    (Reverse(ms), machine, card.id.clone())
}

/// A job's dashboard. With `completed_cursor`, the next page of completed threads and nothing else but the job.
pub fn detail(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    artifacts: &ArtifactIndex,
    id: &ExternalJobId,
    origin_key: Option<&str>,
    completed_cursor: Option<&str>,
) -> Result<ExternalJobDetail, JobError> {
    let row = store.job(id, origin_key)?;
    let after: Option<(i64, String, ThreadId)> = completed_cursor.map(decode).transpose()?;
    let (mut cards, unavailable) = cards(host, &store.threads(id));
    cards.sort_by_cached_key(thread_key);
    let served = counted(&row, &cards, unavailable, artifacts);
    let first_page = after.is_none();
    let after = after.map(|(ms, machine, id)| (Reverse(ms), machine, id));
    let mut links = Vec::new();
    let mut made = Vec::new();
    if first_page {
        links = pull_requests(&cards);
        links.truncate(EXTERNAL_JOB_LINKS_MAX);
        made = cards
            .iter()
            .filter(|card| card.machine.is_none())
            .filter_map(|card| artifacts.get(&card.id))
            .flatten()
            .cloned()
            .collect();
        made.sort_by_key(|artifact| Reverse(artifact.updated_at_ms));
        made.truncate(EXTERNAL_JOB_LINKS_MAX);
    }
    let (mut running, completed): (Vec<ThreadCard>, Vec<ThreadCard>) =
        cards.into_iter().partition(active);
    let mut left = completed
        .into_iter()
        .filter(|card| after.as_ref().is_none_or(|after| thread_key(card) > *after));
    let page: Vec<ThreadCard> = left
        .by_ref()
        .take(EXTERNAL_JOB_PAGE_DEFAULT as usize)
        .collect();
    let completed_next_cursor = match (left.next(), page.last()) {
        (Some(_), Some(last)) => {
            let (Reverse(ms), machine, id) = thread_key(last);
            encode(&(ms, machine, id))
        }
        _ => None,
    };
    let active_truncated = first_page && running.len() > EXTERNAL_JOB_ACTIVE_THREADS_MAX;
    running.truncate(if first_page {
        EXTERNAL_JOB_ACTIVE_THREADS_MAX
    } else {
        0
    });
    Ok(ExternalJobDetail {
        job: served,
        active_threads: running,
        active_truncated,
        completed_threads: page,
        completed_next_cursor,
        pull_requests: links,
        artifacts: made,
    })
}

/// What a person does to every thread of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobAction {
    MarkRead,
    StopRunning,
}

impl JobAction {
    fn applies(self, card: &ThreadCard) -> bool {
        match self {
            Self::MarkRead => card.unread,
            Self::StopRunning => is_active_card(card),
        }
    }

    fn command(self, client_request_id: &str, card: &ThreadCard) -> Command {
        let machine: Option<MachineRef> = card.machine.clone();
        let node = machine.as_ref().map_or("", |m| m.node_id.as_str());
        let key = action_key(client_request_id, node, &card.id);
        match self {
            Self::MarkRead => Command::MarkRead {
                req_id: key.clone(),
                client_request_id: key,
                thread_id: card.id.clone(),
                machine,
                seq: card.applied_seq,
                attended: None,
            },
            Self::StopRunning => Command::StopThread {
                req_id: key.clone(),
                client_request_id: key,
                thread_id: card.id.clone(),
                machine,
                expected_run_id: None,
            },
        }
    }
}

/// The threads an action applies to now, on any machine.
pub fn action_threads(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    id: &ExternalJobId,
    action: JobAction,
) -> Vec<ThreadCard> {
    let mut found = cards(host, &store.threads(id)).0;
    found.retain(|card| action.applies(card));
    found
}

/// The threads of a job that a stop cannot judge, as failures of it: they run on another machine and this host holds no
/// card of them now, so whether they run is unknown.
pub fn unseen_threads(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    id: &ExternalJobId,
) -> Vec<ExternalJobActionFailure> {
    let hub = host.remote_cards();
    store
        .threads(id)
        .into_iter()
        .filter_map(|thread| {
            let node = thread.machine?;
            if hub
                .as_ref()
                .is_some_and(|hub| hub.card(&node, &thread.thread_id).is_some())
            {
                return None;
            }
            let known = hub.as_ref().and_then(|hub| {
                hub.thread_machines(&thread.thread_id)
                    .into_iter()
                    .find(|(machine, _)| machine.node_id == node)
            });
            let machine = known.map_or_else(
                || MachineRef {
                    node_id: node.clone(),
                    name: node.clone(),
                },
                |(machine, _)| (*machine).clone(),
            );
            Some(ExternalJobActionFailure {
                thread_id: thread.thread_id,
                message: format!(
                    "This host does not see the thread on {} now, so it was not stopped. Try again when that machine is connected.",
                    machine.name
                ),
                machine: Some(machine),
            })
        })
        .collect()
}

/// Each thread's own key, so a repeat of the job call repeats no thread's command.
fn action_key(client_request_id: &str, node: &str, thread: &ThreadId) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(
        serde_json::json!([client_request_id, node, thread])
            .to_string()
            .as_bytes(),
    );
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("job-{hex}")
}

/// Run `action` for every thread it applies to, each as the person's own command through `run`.
pub async fn act<'a>(
    host: &dyn WsHost,
    store: &ExternalJobStore,
    id: &ExternalJobId,
    client_request_id: &str,
    action: JobAction,
    run: &(dyn Fn(Command) -> BoxFuture<'a, CommandReply> + Send + Sync),
) -> Result<ExternalJobActionResult, JobError> {
    store.job(id, None)?;
    let threads = action_threads(host, store, id, action);
    // Boxed before the stream: a borrowing closure inside it would not be Send for every lifetime.
    let sent: Vec<BoxFuture<'_, (usize, CommandReply)>> = threads
        .iter()
        .enumerate()
        .map(|(i, card)| {
            let answer = run(action.command(client_request_id, card));
            async move { (i, answer.await) }.boxed()
        })
        .collect();
    let done: BTreeMap<usize, CommandReply> = futures_util::stream::iter(sent)
        .buffer_unordered(ACTION_CONCURRENCY)
        .collect()
        .await;
    let mut result = ExternalJobActionResult {
        job_id: id.clone(),
        affected: 0,
        failed: Vec::new(),
    };
    for (i, answer) in done {
        match answer {
            Ok(_) => result.affected += 1,
            Err(error) => result.failed.push(ExternalJobActionFailure {
                thread_id: threads[i].id.clone(),
                machine: threads[i].machine.clone(),
                message: error.message,
            }),
        }
    }
    if action == JobAction::StopRunning {
        result.failed.extend(unseen_threads(host, store, id));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine from before the member refuses a command that has it.
    #[test]
    fn marking_a_job_read_sends_nothing_an_older_machine_does_not_know() {
        let mut card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.machine = Some(MachineRef {
            node_id: "node-b".into(),
            name: "Studio".into(),
        });
        let sent = serde_json::to_value(JobAction::MarkRead.command("c", &card)).unwrap();
        assert_eq!(sent["machine"]["nodeId"], "node-b");
        assert!(sent.get("attended").is_none(), "{sent}");
    }
}
