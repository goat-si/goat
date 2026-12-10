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
    pub(crate) fn bind(&mut self, child: &ThreadId) {
        self.0.bind(child)
    }

    /// The worker's task is about to be queued for it.
    pub(crate) fn sending(&mut self) {
        self.0.sending()
    }

    /// The worker accepted its task: the lane is its own.
    pub(crate) fn started(self) {
        self.0.started()
    }

    /// The start failed for certain.
    pub(crate) fn failed(self) {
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
    pub(crate) fn sending(&mut self, correlation_id: &str) -> Result<(), String> {
        self.0.sending(correlation_id)
    }

    /// The peer started the work.
    pub(crate) fn started(self, correlation_id: &str, thread: Option<&ThreadId>) {
        self.0.started(correlation_id, thread)
    }

    /// Nothing started on the peer for this call.
    pub(crate) fn failed(self) {
        self.0.failed()
    }
}

pub(crate) fn admit_child_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
    host.bot_runtime()
        .admit_child_start(host, caller_thread, title, task, client_request_id)
}

pub(crate) fn admit_replayed_child(
    host: &Host,
    caller_thread: &ThreadId,
    child: &ThreadCard,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
    host.bot_runtime()
        .admit_replayed_child(host, caller_thread, child, task, client_request_id)
}

pub(crate) fn admit_remote_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
    remote_host: &str,
) -> Result<Option<RemoteLaneHold>, Box<SurfaceResult>> {
    host.bot_runtime().admit_remote_start(
        host,
        caller_thread,
        title,
        task,
        client_request_id,
        remote_host,
    )
}

pub(crate) fn remote_reported(
    host: &Host,
    correlation_id: &str,
    remote_thread: &ThreadId,
    status: OriginReportStatus,
) {
    host.bot_runtime()
        .remote_reported(host, correlation_id, remote_thread, status)
}
