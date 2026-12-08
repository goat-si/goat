//! Home-side Settings > Storage feed for another machine (`MESH_CAP_UI_REMOTE_STORAGE`): a UI
//! socket's `subscribe_storage_cleanup` with a remote `machine` reads that machine's cleanup feed
//! as filtered snapshots over `PeerRpcBody::UiSettings` (the target runs its own secret filter over
//! every string) and turns them into the same `storage_cleanup_report` / `storage_cleanup_run`
//! frames a local subscription sends.
//!
//! Each snapshot carries every run state the target keeps (the runs that ended last, then the
//! latest run), so a run's end is never lost between two reads, after a missed read, or when a
//! later run starts first. Frames go out in the local feed's order: the report (when it changed)
//! before the runs, so the report a run made precedes that run's end.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::storage_cleanup::{
    StorageCleanupReport, StorageCleanupRun, StorageCleanupRunState,
};
use goat2_contracts::{ClientFrame, CommandError, CommandValue, HostFrame, MachineRef};
use serde::Deserialize;
use serde_json::Value;

use crate::api::{Reason, WsHost, command_error};
use crate::ws::{Tx, error, send};

/// Read interval while a run is going on the target (its progress and end show within a second).
const RUNNING_INTERVAL: Duration = Duration::from_secs(1);
/// Read interval while no run is going (a run another window or the schedule starts shows up).
const IDLE_INTERVAL: Duration = Duration::from_secs(5);
/// Consecutive unreachable reads tolerated (retried after [RETRY_INTERVAL]) before the feed ends.
const MAX_UNREACHABLE_READS: u32 = 3;
const RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// Run ids remembered for deduplication; the target keeps at most 9 run states per snapshot.
const MAX_REMEMBERED_RUNS: usize = 64;

/// Per UI connection: wakes its remote cleanup feeds when a forwarded run is answered, and keeps
/// the run each machine accepted from this connection until a feed sees it end.
#[derive(Default)]
pub(crate) struct RemoteStorageShared {
    wake: tokio::sync::Notify,
    expected: std::sync::Mutex<HashMap<String, String>>,
}

impl RemoteStorageShared {
    fn expected(&self, node_id: &str) -> Option<String> {
        self.expected
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(node_id)
            .cloned()
    }
    fn set_expected(&self, node_id: &str, run_id: String) {
        self.expected
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(node_id.to_owned(), run_id);
    }
    fn clear_expected(&self, node_id: &str, run_id: &str) {
        let mut expected = self.expected.lock().unwrap_or_else(|p| p.into_inner());
        if expected.get(node_id).map(String::as_str) == Some(run_id) {
            expected.remove(node_id);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    report: Option<StorageCleanupReport>,
    runs: Vec<StorageCleanupRun>,
}

/// What a snapshot changes for this subscriber: the report when it differs from the last one
/// sent, then each run state not sent yet, in the target's order.
#[derive(Default)]
pub(super) struct FeedState {
    report: Option<Option<Value>>,
    runs: HashMap<String, (u64, Value)>,
    /// The highest run number sent and the run last sent as running: a target that restarted
    /// numbers its runs afresh and forgets that run, so its next snapshot lacks it.
    highest: u64,
    running: Option<String>,
}

/// Why a snapshot ends the feed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FeedEnd {
    /// The answer does not decode.
    Invalid,
    /// The target restarted since the last read (its run feed starts over), or no longer has the
    /// run this connection's Delete now started: that run can no longer end there, so the
    /// subscriber learns the feed ended and asks again.
    Restarted,
}

impl FeedState {
    pub(super) fn frames(
        &mut self,
        sub_id: &str,
        snapshot: Value,
        expected: Option<&str>,
    ) -> Result<(Vec<HostFrame>, bool), FeedEnd> {
        let snapshot: Snapshot = serde_json::from_value(snapshot).map_err(|_| FeedEnd::Invalid)?;
        let newest = snapshot
            .runs
            .iter()
            .map(|run| run.number)
            .max()
            .unwrap_or(0);
        let lost_running = self
            .running
            .as_deref()
            .into_iter()
            .chain(expected)
            .any(|id| !snapshot.runs.iter().any(|run| run.run_id.0 == id));
        if newest < self.highest || lost_running {
            return Err(FeedEnd::Restarted);
        }
        let mut frames = Vec::new();
        let report_json = match snapshot.report.as_ref() {
            Some(report) => Some(serde_json::to_value(report).map_err(|_| FeedEnd::Invalid)?),
            None => None,
        };
        if self.report.as_ref() != Some(&report_json) {
            self.report = Some(report_json);
            frames.push(HostFrame::StorageCleanupReport {
                sub_id: sub_id.to_owned(),
                report: snapshot.report,
            });
        }
        let latest_running = snapshot
            .runs
            .last()
            .filter(|run| run.state == StorageCleanupRunState::Running)
            .map(|run| run.run_id.0.clone());
        let running = latest_running.is_some();
        self.highest = newest;
        self.running = latest_running;
        for run in snapshot.runs {
            let json = serde_json::to_value(&run).map_err(|_| FeedEnd::Invalid)?;
            if self.runs.get(&run.run_id.0).map(|(_, v)| v) == Some(&json) {
                continue;
            }
            self.runs.insert(run.run_id.0.clone(), (run.number, json));
            frames.push(HostFrame::StorageCleanupRun {
                sub_id: sub_id.to_owned(),
                run,
            });
        }
        if self.runs.len() > MAX_REMEMBERED_RUNS {
            let mut numbers: Vec<u64> = self.runs.values().map(|(n, _)| *n).collect();
            numbers.sort_unstable();
            let cutoff = numbers[numbers.len() - MAX_REMEMBERED_RUNS];
            self.runs.retain(|_, (n, _)| *n >= cutoff);
        }
        Ok((frames, running))
    }
}

fn snapshot_request(sub_id: &str) -> ClientFrame {
    ClientFrame::SubscribeStorageCleanup {
        sub_id: sub_id.to_owned(),
        machine: None,
    }
}

fn end_feed(tx: &Tx, sub_id: &str, err: &CommandError) {
    error(tx, Some(sub_id.to_owned()), None, &err.reason, &err.message);
}

/// Serves one remote cleanup subscription until it is unsubscribed (the task is aborted), the
/// target refuses it (`remote_outdated`, `not_allowed`, `not_available`), restarted
/// (`remote_restarted`), or stays unreachable for [MAX_UNREACHABLE_READS] reads in a row; each
/// ends with an `error` frame. `wake` cuts a wait short (a cleanup run this connection forwarded
/// was answered).
pub(super) async fn forward_cleanup_feed(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
    shared: Arc<RemoteStorageShared>,
) {
    let label = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.trim().to_owned()
    };
    let mut state = FeedState::default();
    let mut unreachable = 0u32;
    loop {
        let read = Box::pin(host.remote_settings_rpc(&machine, snapshot_request(&sub_id))).await;
        let wait = match read {
            Ok((value, _)) => {
                match state.frames(&sub_id, value, shared.expected(&machine.node_id).as_deref()) {
                    Ok((frames, running)) => {
                        unreachable = 0;
                        for frame in &frames {
                            if let HostFrame::StorageCleanupRun { run, .. } = frame
                                && run.state == StorageCleanupRunState::Finished
                            {
                                shared.clear_expected(&machine.node_id, &run.run_id.0);
                            }
                        }
                        if !frames.is_empty() {
                            tx.wait_drained().await;
                            for frame in frames {
                                send(&tx.unbounded(), frame);
                            }
                            tx.burst_done();
                        }
                        if running {
                            RUNNING_INTERVAL
                        } else {
                            IDLE_INTERVAL
                        }
                    }
                    Err(end) => {
                        if let Some(run_id) = shared.expected(&machine.node_id) {
                            shared.clear_expected(&machine.node_id, &run_id);
                        }
                        let (code, message) = match end {
                            FeedEnd::Invalid => (
                                "internal",
                                format!("{label} returned an invalid storage cleanup response"),
                            ),
                            FeedEnd::Restarted => (
                                "remote_restarted",
                                format!("{label} restarted; its storage cleanup feed starts over"),
                            ),
                        };
                        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message);
                        return;
                    }
                }
            }
            Err(err)
                if err.reason == "remote_unreachable"
                    && unreachable + 1 < MAX_UNREACHABLE_READS =>
            {
                unreachable += 1;
                RETRY_INTERVAL
            }
            Err(err) => {
                end_feed(&tx.unbounded(), &sub_id, &err);
                return;
            }
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = shared.wake.notified() => {}
        }
    }
}

/// Read interval of another machine's memory status (Settings > Memory there).
const MEMORY_STATUS_INTERVAL: Duration = Duration::from_secs(3);

/// Serves one remote `subscribe_memory` (Settings > Memory for another machine) until it is
/// unsubscribed: reads that machine's memory status as filtered snapshots and sends a `memory_status`
/// frame whenever it changed. Ends with an `error` frame when the target refuses it or stays
/// unreachable for [MAX_UNREACHABLE_READS] reads in a row.
pub(super) async fn forward_memory_status(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
) {
    let mut last: Option<Value> = None;
    let mut unreachable = 0u32;
    loop {
        let request = ClientFrame::SubscribeMemory {
            sub_id: sub_id.clone(),
            machine: None,
        };
        let wait = match Box::pin(host.remote_settings_rpc(&machine, request)).await {
            Ok((value, _)) => {
                unreachable = 0;
                let status = value.get("status").cloned().unwrap_or(Value::Null);
                if last.as_ref() != Some(&status) {
                    match serde_json::from_value::<goat2_contracts::MemoryStatusSnapshot>(
                        status.clone(),
                    ) {
                        Ok(snapshot) => {
                            last = Some(status);
                            send(
                                &tx.unbounded(),
                                HostFrame::MemoryStatus {
                                    sub_id: sub_id.clone(),
                                    status: snapshot,
                                },
                            );
                        }
                        Err(_) => {
                            error(
                                &tx.unbounded(),
                                Some(sub_id.clone()),
                                None,
                                "internal",
                                "the machine returned an invalid memory status",
                            );
                            return;
                        }
                    }
                }
                MEMORY_STATUS_INTERVAL
            }
            Err(err)
                if err.reason == "remote_unreachable"
                    && unreachable + 1 < MAX_UNREACHABLE_READS =>
            {
                unreachable += 1;
                RETRY_INTERVAL
            }
            Err(err) => {
                end_feed(&tx.unbounded(), &sub_id, &err);
                return;
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// Forwards a Delete now to `machine` and answers it; the run it started is remembered until a
/// feed of this connection sees it end, and this connection's feeds read again at once.
pub(super) async fn forward_run(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    req_id: String,
    frame: Box<ClientFrame>,
    shared: Arc<RemoteStorageShared>,
) {
    match Box::pin(host.remote_settings_rpc(&machine, *frame)).await {
        Ok((value, _)) => match serde_json::from_value::<CommandValue>(value) {
            Ok(value) => {
                if let Some(run) = value.storage_cleanup_run.as_ref()
                    && run.state != StorageCleanupRunState::Finished
                {
                    shared.set_expected(&machine.node_id, run.run_id.0.clone());
                }
                send(&tx, HostFrame::command_ok(req_id, value));
            }
            Err(_) => send(
                &tx,
                HostFrame::command_err(
                    req_id,
                    command_error(
                        Reason::Internal,
                        "the machine returned an invalid cleanup answer",
                    ),
                ),
            ),
        },
        Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
    }
    shared.wake.notify_waiters();
}

#[cfg(test)]
#[path = "remote_storage_tests.rs"]
mod tests;
