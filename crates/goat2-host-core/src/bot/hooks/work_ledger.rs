//! Host-core's side of `crate::bot::work_ledger` (goat2-host-bot): the lane holds a start keeps across
//! its calls, and the admissions and reports of the bot work ledger.

use goat2_contracts::{ThreadCard, ThreadId};

use crate::api::{OriginReportStatus, SurfaceResult};
use crate::bot::runtime::{ChildLane, RemoteLane};
use crate::core::Host;

/// A lane of the bot work ledger held for a local child start ([admit_child_start]). Dropped
/// unsettled, the runtime's drop rule runs (`goat2_host_bot::bot::work_ledger::LaneHold`).
pub struct LaneHold(Box<dyn ChildLane>);

impl LaneHold {
    pub fn new(lane: Box<dyn ChildLane>) -> Self {
        Self(lane)
    }

    /// The worker exists (made, not yet sent its task).
    pub fn bind(&mut self, child: &ThreadId) {
        self.0.bind(child)
    }

    /// The worker's task is about to be queued for it.
    pub fn sending(&mut self) {
        self.0.sending()
    }

    /// The worker accepted its task: the lane is its own.
    pub fn started(self) {
        self.0.started()
    }

    /// The start failed for certain.
    pub fn failed(self) {
        self.0.failed()
    }
}

/// A lane of the bot work ledger held for a start on another machine ([admit_remote_start]).
/// Dropped unsettled, the runtime's drop rule runs (`goat2_host_bot::bot::work_ledger::RemoteLaneHold`).
pub struct RemoteLaneHold(Box<dyn RemoteLane>);

impl RemoteLaneHold {
    pub fn new(lane: Box<dyn RemoteLane>) -> Self {
        Self(lane)
    }

    /// The launch frame `correlation_id` is about to leave (Err: it must not leave).
    pub fn sending(&mut self, correlation_id: &str) -> Result<(), String> {
        self.0.sending(correlation_id)
    }

    /// The peer started the work.
    pub fn started(self, correlation_id: &str, thread: Option<&ThreadId>) {
        self.0.started(correlation_id, thread)
    }

    /// Nothing started on the peer for this call.
    pub fn failed(self) {
        self.0.failed()
    }
}

fn start_ticket(
    host: &Host,
    caller: &ThreadId,
) -> Result<Option<crate::bot::runtime::BotWrite>, Box<SurfaceResult>> {
    if !host.is_bot_conversation(caller) {
        return Ok(None);
    }
    crate::bot::runtime::BotWrite::admit(host)
        .map(Some)
        .map_err(|error| {
            Box::new(SurfaceResult::err(
                crate::api::ErrorCode::FailedPrecondition,
                "brain_fenced",
                error,
                false,
            ))
        })
}

pub fn admit_child_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
    let _ticket = start_ticket(host, caller_thread)?;
    host.bot_runtime()
        .admit_child_start(host, caller_thread, title, task, client_request_id)
}

pub fn admit_replayed_child(
    host: &Host,
    caller_thread: &ThreadId,
    child: &ThreadCard,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
    let _ticket = start_ticket(host, caller_thread)?;
    host.bot_runtime()
        .admit_replayed_child(host, caller_thread, child, task, client_request_id)
}

pub fn admit_remote_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
    remote_host: &str,
) -> Result<Option<RemoteLaneHold>, Box<SurfaceResult>> {
    let _ticket = start_ticket(host, caller_thread)?;
    host.bot_runtime().admit_remote_start(
        host,
        caller_thread,
        title,
        task,
        client_request_id,
        remote_host,
    )
}

pub fn remote_reported(
    host: &Host,
    correlation_id: &str,
    remote_thread: &ThreadId,
    status: OriginReportStatus,
) {
    host.bot_runtime()
        .remote_reported(host, correlation_id, remote_thread, status)
}
