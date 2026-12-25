//! The external job frames (capability `external_jobs/1`): `subscribe_external_jobs` (jobs at work and how many are
//! not, sent again after a change), `external_job_list` and `external_job_detail` (reads), and the person's actions on
//! all of a job's threads. An action runs each thread's own command, here or on the machine the thread runs on.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandValue, EXTERNAL_JOBS_ACTIVE_MAX, ExternalJob, ExternalJobActionResult,
    ExternalJobId, ExternalJobListState, HostFrame, ThreadId,
};
use goat2_host_ports::external_jobs::views::{self, ArtifactIndex, JobAction};
use goat2_host_ports::external_jobs::{ExternalJobStore, JobError, JobThread};
use goat2_mesh::cards::CardChange;
use goat2_mesh::remote::RemoteEvent;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use super::{Tx, send};
use crate::api::{ArtifactUpdate, CardUpdate, CommandReply, OrchestrationUi, WsHost};

/// Changes within this time make one frame.
const COALESCE: Duration = Duration::from_millis(250);

/// This host's job store, or why there is none.
pub(super) fn store(ui: Option<&dyn OrchestrationUi>) -> Result<Arc<ExternalJobStore>, JobError> {
    match ui {
        Some(ui) => ui.external_job_store(),
        None => Err(JobError::unavailable("this host keeps no external jobs")),
    }
}

/// Drops the job fields from a thread frame of another machine: a job belongs to the host that keeps it, and what the
/// viewer knows comes from this host's cards.
pub(super) fn strip_relayed(frame: &mut Value) {
    fn clear(object: &mut Value) {
        if let Some(object) = object.as_object_mut() {
            object.remove("originClient");
            object.remove("externalJobId");
        }
    }
    fn line(line: &mut Value) {
        if line["type"] == "thread.changed" {
            clear(line);
        }
        if let Some(card) = line.get_mut("card") {
            clear(card);
        }
    }
    if let Some(card) = frame.get_mut("card") {
        clear(card);
    }
    if let Some(one) = frame.get_mut("line") {
        line(one);
    }
    if let Some(lines) = frame.get_mut("lines").and_then(Value::as_array_mut) {
        lines.iter_mut().for_each(line);
    }
}

/// A read frame taken apart.
pub(super) enum Read {
    List {
        req_id: String,
        state: ExternalJobListState,
        cursor: Option<String>,
        limit: Option<u32>,
    },
    Detail {
        req_id: String,
        job_id: ExternalJobId,
        completed_cursor: Option<String>,
    },
}

/// The frame's read, or the frame back when it is another one.
#[allow(clippy::result_large_err)] // the frame back untouched, as thread_groups::take_frame
pub(super) fn take_frame(frame: ClientFrame) -> Result<Read, ClientFrame> {
    match frame {
        ClientFrame::ExternalJobList {
            req_id,
            state,
            cursor,
            limit,
        } => Ok(Read::List {
            req_id,
            state,
            cursor,
            limit,
        }),
        ClientFrame::ExternalJobDetail {
            req_id,
            job_id,
            completed_cursor,
        } => Ok(Read::Detail {
            req_id,
            job_id,
            completed_cursor,
        }),
        frame => Err(frame),
    }
}

pub(super) async fn serve(
    host: &dyn WsHost,
    ui: Option<&dyn OrchestrationUi>,
    read: Read,
) -> HostFrame {
    let (req_id, answer) = match read {
        Read::List {
            req_id,
            state,
            cursor,
            limit,
        } => (req_id, list(host, ui, &state, cursor, limit).await),
        Read::Detail {
            req_id,
            job_id,
            completed_cursor,
        } => (req_id, detail(host, ui, &job_id, completed_cursor).await),
    };
    match answer {
        Ok(value) => HostFrame::command_ok(req_id, value),
        Err(error) => HostFrame::command_err(req_id, error.into()),
    }
}

async fn list(
    host: &dyn WsHost,
    ui: Option<&dyn OrchestrationUi>,
    state: &ExternalJobListState,
    cursor: Option<String>,
    limit: Option<u32>,
) -> Result<CommandValue, JobError> {
    let store = store(ui)?;
    let artifacts = views::artifact_index(host).await;
    let cursor = cursor.as_deref();
    let page = views::list(host, &store, &artifacts, None, Some(state), cursor, limit)?;
    Ok(CommandValue {
        external_job_list: Some(Box::new(page)),
        ..CommandValue::default()
    })
}

async fn detail(
    host: &dyn WsHost,
    ui: Option<&dyn OrchestrationUi>,
    job_id: &ExternalJobId,
    completed_cursor: Option<String>,
) -> Result<CommandValue, JobError> {
    let store = store(ui)?;
    store.job(job_id, None)?;
    let artifacts = views::artifact_index(host).await;
    let cursor = completed_cursor.as_deref();
    let detail = views::detail(host, &store, &artifacts, job_id, None, cursor)?;
    Ok(CommandValue {
        external_job_detail: Some(Box::new(detail)),
        ..CommandValue::default()
    })
}

/// Whether [command] answers this frame.
pub(super) fn is_action(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ExternalJobMarkRead { .. }
            | ClientFrame::ExternalJobStopRunning { .. }
            | ClientFrame::ExternalJobArchive { .. }
    )
}

/// The connection an action came from: its threads' commands run as commands of that connection.
pub(super) struct From {
    pub conn_id: u64,
    pub conn_alive: Arc<AtomicBool>,
    pub phone: bool,
}

pub(super) async fn command(
    host: &dyn WsHost,
    ui: Option<&dyn OrchestrationUi>,
    from: From,
    frame: ClientFrame,
) -> CommandReply {
    let store = store(ui)?;
    let run = |command| {
        let alive = from.conn_alive.clone();
        if from.phone {
            host.command_from_phone_connection(from.conn_id, alive, command)
        } else {
            host.command_from_connection(from.conn_id, alive, command)
        }
    };
    let (job_id, key, action) = match frame {
        ClientFrame::ExternalJobMarkRead {
            job_id,
            client_request_id,
            ..
        } => (job_id, client_request_id, JobAction::MarkRead),
        ClientFrame::ExternalJobStopRunning {
            job_id,
            client_request_id,
            ..
        } => (job_id, client_request_id, JobAction::StopRunning),
        ClientFrame::ExternalJobArchive {
            job_id, archived, ..
        } => {
            let changed = store.set_archived(&job_id, archived, views::now_ms())?;
            return Ok(done(ExternalJobActionResult {
                job_id,
                affected: u32::from(changed),
                failed: Vec::new(),
            }));
        }
        _ => return Err(JobError::unavailable("not an external job action").into()),
    };
    let result = views::act(host, &store, &job_id, &key, action, &run).await?;
    Ok(done(result))
}

fn done(result: ExternalJobActionResult) -> CommandValue {
    CommandValue {
        external_job_action: Some(Box::new(result)),
        ..CommandValue::default()
    }
}

/// What one subscription last knew of every job.
struct Known {
    jobs: HashMap<ExternalJobId, ExternalJob>,
    artifacts: ArtifactIndex,
    /// Jobs to count again; None: all of them.
    stale: Option<HashSet<ExternalJobId>>,
}

impl Known {
    fn all(&mut self) {
        self.stale = None;
    }

    fn thread(&mut self, store: &ExternalJobStore, machine: Option<&str>, id: &ThreadId) {
        let thread = JobThread {
            machine: machine.map(str::to_owned),
            thread_id: id.clone(),
        };
        if let Some(stale) = &mut self.stale
            && let Some(binding) = store.binding(&thread)
        {
            stale.insert(binding.job_id);
        }
    }

    fn artifact(&mut self, store: &ExternalJobStore, update: ArtifactUpdate) {
        let Some(thread) = update.artifact.thread_id.clone() else {
            // Its thread was deleted for good, which the card's removal says too.
            return;
        };
        let made = self.artifacts.entry(thread.clone()).or_default();
        made.retain(|a| a.artifact_id != update.artifact.artifact_id);
        if !update.deleted {
            made.insert(0, update.artifact);
        }
        self.thread(store, None, &thread);
    }

    /// Counts the stale jobs again and answers the ones that changed.
    fn refresh(&mut self, host: &dyn WsHost, store: &ExternalJobStore) -> Vec<ExternalJobId> {
        let rows = store.jobs(None);
        let mut changed = Vec::new();
        let stale: Vec<_> = rows
            .iter()
            .filter(|row| {
                self.stale
                    .as_ref()
                    .is_none_or(|stale| stale.contains(&row.job_id))
            })
            .cloned()
            .collect();
        for now in views::jobs(host, store, &stale, &self.artifacts) {
            if self.jobs.get(&now.job_id) != Some(&now) {
                changed.push(now.job_id.clone());
                self.jobs.insert(now.job_id.clone(), now);
            }
        }
        if self.jobs.len() > rows.len() {
            let kept: HashSet<&ExternalJobId> = rows.iter().map(|row| &row.job_id).collect();
            self.jobs.retain(|id, _| {
                let keep = kept.contains(id);
                if !keep {
                    changed.push(id.clone());
                }
                keep
            });
        }
        self.stale = Some(HashSet::new());
        changed.sort();
        changed
    }

    fn frame(&self, sub_id: &str, changed_job_ids: Vec<ExternalJobId>) -> HostFrame {
        let count = |state: ExternalJobListState| {
            let jobs = self.jobs.values().filter(|j| views::list_state(j) == state);
            u32::try_from(jobs.count()).unwrap_or(u32::MAX)
        };
        let mut active: Vec<ExternalJob> =
            self.jobs.values().filter(|j| j.active).cloned().collect();
        active.sort_by(|a, b| (&b.updated_at, &b.job_id).cmp(&(&a.updated_at, &a.job_id)));
        active.truncate(EXTERNAL_JOBS_ACTIVE_MAX);
        HostFrame::ExternalJobs {
            sub_id: sub_id.to_owned(),
            active,
            active_total: count(ExternalJobListState::Active),
            past_total: count(ExternalJobListState::Past),
            archived_total: count(ExternalJobListState::Archived),
            changed_job_ids,
        }
    }
}

/// The next event of a receiver that may be missing; a missing or closed one never answers.
async fn next<T: Clone>(
    rx: &mut Option<tokio::sync::broadcast::Receiver<T>>,
) -> Result<T, RecvError> {
    let Some(open) = rx else {
        return std::future::pending().await;
    };
    match open.recv().await {
        Err(RecvError::Closed) => {
            *rx = None;
            std::future::pending().await
        }
        event => event,
    }
}

/// `subscribe_external_jobs`: the jobs now, then again after each change of a job or of a thread of one.
pub(super) async fn feed(
    host: Arc<dyn WsHost>,
    store: Arc<ExternalJobStore>,
    tx: Tx,
    sub_id: String,
) {
    // Everything is watched before it is read, so no change is missed.
    let mut rows = store.subscribe();
    let mut cards = Some(host.watch_cards());
    let mut remote = host.remote_cards().map(|hub| hub.subscribe());
    let mut artifacts = host.watch_artifacts();
    let mut known = Known {
        jobs: HashMap::new(),
        artifacts: views::artifact_index(&*host).await,
        stale: None,
    };
    known.refresh(&*host, &store);
    send(&tx.unbounded(), known.frame(&sub_id, Vec::new()));
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let flush = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = flush => {
                due = None;
                let changed = known.refresh(&*host, &store);
                if !changed.is_empty() {
                    send(&tx.unbounded(), known.frame(&sub_id, changed));
                }
                continue;
            }
            open = rows.changed() => match open {
                Ok(()) => known.all(),
                Err(_) => return,
            },
            event = next(&mut cards) => match event {
                Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card)) => {
                    known.thread(&store, None, &card.id);
                }
                Ok(CardUpdate::Removed { thread_id, .. }) => known.thread(&store, None, &thread_id),
                Ok(CardUpdate::Reset(_)) | Err(_) => known.all(),
                Ok(_) => {}
            },
            event = next(&mut remote) => match event {
                Ok(RemoteEvent::Changes { machine, changes, .. }) => {
                    for change in changes.iter() {
                        let id = match change {
                            CardChange::Changed(card) => &card.id,
                            CardChange::Removed { thread_id, .. } => thread_id,
                        };
                        known.thread(&store, Some(&machine.node_id), id);
                    }
                }
                Ok(RemoteEvent::Left { .. }) | Err(_) => known.all(),
                Ok(RemoteEvent::Reachable { .. } | RemoteEvent::Watched { .. }) => {}
            },
            event = next(&mut artifacts) => match event {
                Ok(update) => known.artifact(&store, update),
                Err(_) => {
                    known.artifacts = views::artifact_index(&*host).await;
                    known.all();
                }
            },
        }
        if due.is_none() && known.stale.as_ref().is_none_or(|stale| !stale.is_empty()) {
            due = Some(tokio::time::Instant::now() + COALESCE);
        }
    }
}

#[cfg(test)]
#[path = "external_jobs_tests.rs"]
mod tests;
