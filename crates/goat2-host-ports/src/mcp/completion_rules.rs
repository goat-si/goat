//! The state-free rules of the launch completion gate (goat2-host-core `mcp/completion_gate.rs`, lane OW):
//! which run ends and reports wake the launching thread, and the records kept for it. Moved out of
//! goat2-host-core (B-14) so host-core keeps only the parts that read the host.

use std::collections::HashSet;
use std::time::Duration;

use goat2_contracts::{LogEvent, RunId, RunOutcome, ThreadId};
use goat2_host_peer::rpc::OriginReportSource;
use serde::{Deserialize, Serialize};

use crate::api::{OriginReportStatus, ReportDeliveryMode};

/// Whether a thread was busy at the run end at log position seq, judged from its whole log as it stood then (the
/// launch watchers and the bot watchdog).
pub fn busy_in_lines(lines: &[goat2_contracts::LogLine], seq: u64) -> bool {
    let mut children: HashSet<ThreadId> = HashSet::new();
    let mut goal_active = false;
    let mut accepted: HashSet<goat2_contracts::InputId> = HashSet::new();
    for line in lines {
        if line.seq < seq {
            match &line.event {
                LogEvent::ChildStarted(started) => {
                    children.insert(started.child_thread_id.clone());
                }
                LogEvent::ChildReported(reported) => {
                    children.remove(&reported.child_thread_id);
                }
                LogEvent::GoalUpdated(update) => {
                    goal_active = update.goal.as_ref().is_some_and(|goal| {
                        goal.status == goat2_contracts::ProviderGoalStatus::Active
                    });
                }
                LogEvent::InputAccepted(input) => {
                    accepted.insert(input.input_id.clone());
                }
                _ => {}
            }
        } else if line.seq > seq
            && let LogEvent::RunStarted(next) = &line.event
        {
            let went_on = next.input_ids.iter().any(|id| accepted.contains(id));
            return went_on || !children.is_empty() || goal_active;
        }
    }
    !children.is_empty() || goal_active
}

/// How long a remote machine keeps trying to deliver a completion wake.
pub const COMPLETION_WAKE_DEADLINE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a launch or dispatch keeps the thread that waits on it busy without a result: as long
/// as a remote machine keeps trying to deliver one ([COMPLETION_WAKE_DEADLINE]). A worker that
/// vanished (its machine gone, its thread deleted) never holds its launcher's own wake for good.
pub const AWAITED_RESULT_MAX: Duration = COMPLETION_WAKE_DEADLINE;

/// How many self-reported runs a watched thread remembers: enough for every run a watcher behind
/// the log (lag, a restart) may still have to decide.
pub const REPORTED_RUNS_KEPT: usize = 64;

/// One watched thread's held run end and self-reported runs, kept with the dispatch state so a
/// restart neither sends a wake it held nor drops the one still owed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionGate {
    /// The newest completed run end whose wake waits for the thread to go idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<goat2_contracts::RunFinished>,
    /// Runs that delivered a terminal `origin.report` (completed or failed) themselves, oldest
    /// first, at most [REPORTED_RUNS_KEPT].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reported_runs: Vec<RunId>,
}

impl CompletionGate {
    pub fn is_empty(&self) -> bool {
        self.held.is_none() && self.reported_runs.is_empty()
    }
}

/// A launch or remote dispatch whose result the launching thread waits on (it asked for a
/// completion wake). Settled by its first completed or failed report or run-end wake. A settled
/// entry stays (up to twice [AWAITED_RESULT_MAX]) so a watcher behind the waiting thread's log can
/// still tell that it was pending at an older run end.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaitedResult {
    pub waiting_thread_id: ThreadId,
    /// The launched thread on this machine; none for a remote dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_thread_id: Option<ThreadId>,
    pub since_ms: i64,
    /// The waiting thread's log end when it started waiting.
    #[serde(default)]
    pub since_seq: u64,
    /// The waiting thread's log end once the result reached it (its wake appended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_seq: Option<u64>,
}

impl AwaitedResult {
    pub fn counts(&self, now_ms: i64) -> bool {
        let max_ms = i64::try_from(AWAITED_RESULT_MAX.as_millis()).unwrap_or(i64::MAX);
        now_ms.saturating_sub(self.since_ms) < max_ms
    }

    /// Pending at log position `seq` of the waiting thread.
    pub fn pending_at(&self, seq: u64) -> bool {
        self.since_seq < seq && self.settled_seq.is_none_or(|settled| settled > seq)
    }
}

/// What a watcher does with one run end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEndDecision {
    /// Wake the origin now.
    Deliver,
    /// The thread still has work in flight: wake once it goes idle.
    Hold,
    /// The run already delivered its own terminal report: nothing more to send.
    Settled,
}

/// The rule, free of state: a run that delivered its own terminal report is settled whatever its
/// outcome (one terminal delivery per run); otherwise only a completed run end may wait.
pub fn decide_run_end(outcome: &RunOutcome, reported_terminal: bool, busy: bool) -> RunEndDecision {
    if reported_terminal {
        RunEndDecision::Settled
    } else if *outcome != RunOutcome::Completed {
        RunEndDecision::Deliver
    } else if busy {
        RunEndDecision::Hold
    } else {
        RunEndDecision::Deliver
    }
}

pub fn is_terminal_report(status: OriginReportStatus) -> bool {
    matches!(
        status,
        OriginReportStatus::Completed | OriginReportStatus::Failed
    )
}

/// Whether a launch asked to be woken by its completed run ends. Without that (Defect C of
/// #4182) its watcher still wakes it for failed, interrupted and unknown run ends, questions and
/// failed workspace preparations, and drops only the completed run ends.
pub fn completion_wakes(notify_on_completion: bool, delivery: ReportDeliveryMode) -> bool {
    notify_on_completion && delivery == ReportDeliveryMode::Wake
}

/// Whether a launch's completed run ends are delivered at all: woken for (`wake`) or posted to
/// the launcher's board (`inbox`, B-14). The launch watchers send them only then.
pub fn completion_delivered(notify_on_completion: bool, delivery: ReportDeliveryMode) -> bool {
    notify_on_completion && delivery != ReportDeliveryMode::None
}

/// Whether the origin takes a report although the launch asked for no report delivery: only
/// what GOAT observed going wrong (a failed run end or preparation, an open question), never the
/// agent's own reports or a completed run end.
pub fn wakes_without_delivery(source: OriginReportSource, status: OriginReportStatus) -> bool {
    source == OriginReportSource::Runtime
        && matches!(
            status,
            OriginReportStatus::Failed | OriginReportStatus::NeedsInput
        )
}
