//! Wire types for queued-turn RPC snapshots (`thread.queue.{hold,reorder,edit,cancel,list}`)
//! with monotonic `queueRevision` compare-and-swap (CAS) tracking.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;
use crate::log::QueuedInput;

/// Snapshot of a thread's pending input queue, hold flag, and monotonic CAS revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadQueueSnapshot {
    pub thread_id: ThreadId,
    /// Monotonically increasing queue revision used for optimistic CAS (`expectedQueueRevision`).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub queue_revision: u64,
    /// Whether the thread's input queue is currently held (paused).
    pub held: bool,
    /// Pending queued inputs in execution order (excluding inputs carried by the active run).
    pub queued_inputs: Vec<QueuedInput>,
}
