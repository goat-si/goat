//! What agents report about the subagents they start themselves.

use goat2_contracts::TurnItemStatus;

/// v1 `AcpAdapterV2SubagentUpdate`: what a tool call says about an agent-native subagent.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentUpdate {
    pub native_task_id: String,
    /// The ACP session the child's updates arrive on, when the agent streams them.
    pub child_session_id: Option<String>,
    pub prompt: String,
    pub title: Option<String>,
    pub model: Option<String>,
    /// v1 subagent status (`running`, `completed`, `failed`, ...).
    pub status: TurnItemStatus,
    pub result: Option<String>,
}

/// v1 `AcpSubagentSessionEvent`: a child-session event of agents that report child state
/// (claude-agent-acp `subagent_update` / `session_message`).
#[derive(Debug, Clone, PartialEq)]
pub enum SubagentSessionEvent {
    State {
        child_session_id: String,
        parent_session_id: Option<String>,
        status: TurnItemStatus,
        result: Option<String>,
    },
    /// Optional title/description metadata update (with optional status transition) from a
    /// `subagent_update` frame where `title`/`description` is present or `state` is omitted/null.
    Metadata {
        child_session_id: String,
        parent_session_id: Option<String>,
        status: Option<TurnItemStatus>,
        title: Option<String>,
        result: Option<String>,
    },
    /// The parent handed the child its prompt; `delegation_id` is the parent's Agent/Task tool id.
    Delegation {
        child_session_id: String,
        parent_session_id: Option<String>,
        delegation_id: String,
        prompt: String,
    },
}

/// A text notice that a subagent ended (v1 `extractSubagentEndNotice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentEndNotice {
    pub child_session_id: String,
    pub status: TurnItemStatus,
}

/// How the driver watches agent-native subagents that end by going idle without any terminal
/// wire frame (agy 1.5: a child reports with `send_message` and idles; its `SubagentState` has
/// no completed value, so `invoke_subagent` never reports the child's end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubagentIdleWatch {
    /// How often the running children of the active turn are checked.
    pub poll_interval: std::time::Duration,
    /// A child is checked only once its own wire activity has been quiet this long.
    pub quiet: std::time::Duration,
}

/// A child session the agent's own record shows idle (its latest step is a finished model
/// response without tool calls).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildIdle {
    /// That last response's text, scrubbed and bounded.
    pub final_response: Option<String>,
    /// The model reported on that last step, when valid and secret-free.
    pub model: Option<String>,
    /// Where that response's line starts in the record: a record only grows, so a line that starts
    /// at or after a length taken earlier was written after it.
    pub step_offset: u64,
    /// The child ended as stopped/cancelled (`TurnItemStatus::Cancelled`).
    pub stopped: bool,
    /// The parent permanently killed the child (`SUBAGENT_STATE_KILLED`): it can never wake again,
    /// so this stop supersedes any concurrent activity or wake floor. False for a transcript-only
    /// `CANCELED` step, which must still respect `seen_activity` and `idle_floor`.
    pub permanent_stop: bool,
}

/// Identity shared by the workers of one native launch. Each worker has a separate task id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentBatch {
    pub tool_call_id: String,
    pub swarm: bool,
}

/// An active native subagent whose `child_session_id` has not arrived on the ACP wire yet,
/// handed to [AcpFlavor::resolve_subagent_children](super::AcpFlavor::resolve_subagent_children) off the session lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnboundSubagent {
    pub batch: Option<SubagentBatch>,
    pub native_task_id: String,
    pub role: String,
    pub prompt: String,
    pub seen_activity: u64,
    pub quiet_ready: bool,
}
