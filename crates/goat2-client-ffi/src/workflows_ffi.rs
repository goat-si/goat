//! UniFFI facade for running native work and workflow runs (`goat2_client_core::domains::workflows`).
//! The apps pass host JSON and draw the records. Every rule about order, limits and phases is in the core.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::domains::workflows as core;
use goat2_contracts::{
    HostFrame, LiveWorkKind, StopAgentTarget, TurnItem, TurnItemStatus, WorkflowAgentCounts,
    WorkflowAgentState, WorkflowRunSnapshot, WorkflowRunStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkflowRunStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    /// A status of a newer host.
    Unknown,
}

impl From<&WorkflowRunStatus> for FfiWorkflowRunStatus {
    fn from(status: &WorkflowRunStatus) -> Self {
        match status {
            WorkflowRunStatus::Queued => Self::Queued,
            WorkflowRunStatus::Running => Self::Running,
            WorkflowRunStatus::Completed => Self::Completed,
            WorkflowRunStatus::Failed => Self::Failed,
            WorkflowRunStatus::Interrupted => Self::Interrupted,
            WorkflowRunStatus::Cancelled => Self::Cancelled,
            WorkflowRunStatus::Unknown(_) => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkflowAgentState {
    Queued,
    Running,
    Completed,
    Failed,
    Stopped,
    Unknown,
}

impl From<&WorkflowAgentState> for FfiWorkflowAgentState {
    fn from(state: &WorkflowAgentState) -> Self {
        match state {
            WorkflowAgentState::Queued => Self::Queued,
            WorkflowAgentState::Running => Self::Running,
            WorkflowAgentState::Completed => Self::Completed,
            WorkflowAgentState::Failed => Self::Failed,
            WorkflowAgentState::Stopped => Self::Stopped,
            WorkflowAgentState::Unknown(_) => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkflowPhaseState {
    Waiting,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkflowAgentCounts {
    pub total: u32,
    pub queued: u32,
    pub running: u32,
    pub completed: u32,
    pub failed: u32,
}

impl From<WorkflowAgentCounts> for FfiWorkflowAgentCounts {
    fn from(counts: WorkflowAgentCounts) -> Self {
        Self {
            total: counts.total,
            queued: counts.queued,
            running: counts.running,
            completed: counts.completed,
            failed: counts.failed,
        }
    }
}

/// `position` of `count` is how a person counts the phase, from 1.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkflowPhase {
    pub index: u32,
    pub position: u32,
    pub count: u32,
    pub title: String,
    pub detail: Option<String>,
    pub state: FfiWorkflowPhaseState,
    pub done: u32,
    pub failed: u32,
    pub running: u32,
    pub queued: u32,
    pub total: u32,
}

impl From<core::WorkflowPhaseView> for FfiWorkflowPhase {
    fn from(phase: core::WorkflowPhaseView) -> Self {
        Self {
            index: phase.index,
            position: phase.position,
            count: phase.count,
            title: phase.title,
            detail: phase.detail,
            state: match phase.state {
                core::WorkflowPhaseState::Waiting => FfiWorkflowPhaseState::Waiting,
                core::WorkflowPhaseState::Running => FfiWorkflowPhaseState::Running,
                core::WorkflowPhaseState::Completed => FfiWorkflowPhaseState::Completed,
                core::WorkflowPhaseState::Failed => FfiWorkflowPhaseState::Failed,
            },
            done: phase.done,
            failed: phase.failed,
            running: phase.running,
            queued: phase.queued,
            total: phase.total,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkflowAgent {
    pub index: u32,
    pub label: String,
    pub state: FfiWorkflowAgentState,
    /// `subagentId` of the item that recorded its work.
    pub agent_id: Option<String>,
    pub phase_index: Option<u32>,
    pub model: Option<String>,
    /// One line without a stack trace.
    pub error: Option<String>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
}

impl From<core::WorkflowAgentView> for FfiWorkflowAgent {
    fn from(agent: core::WorkflowAgentView) -> Self {
        Self {
            index: agent.index,
            label: agent.label,
            state: (&agent.state).into(),
            agent_id: agent.agent_id,
            phase_index: agent.phase_index,
            model: agent.model,
            error: agent.error,
            last_tool_name: agent.last_tool_name,
            last_tool_summary: agent.last_tool_summary,
            tokens: agent.tokens,
            tool_calls: agent.tool_calls,
            duration_ms: agent.duration_ms,
        }
    }
}

/// `message` is one line without a stack trace, absent when the agent gave no reason.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkflowFailure {
    pub index: u32,
    pub label: String,
    pub message: Option<String>,
}

/// One native entry for `stop_agents`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNativeStopTarget {
    /// The whole entry of `targets`, ready to send.
    pub target_json: String,
    pub subagent_id: String,
    pub expected_run_id: String,
}

fn stop_target(target: StopAgentTarget) -> Option<FfiNativeStopTarget> {
    let target_json = serde_json::to_string(&target).ok()?;
    match target {
        StopAgentTarget::Native {
            subagent_id,
            expected_run_id,
            ..
        } => Some(FfiNativeStopTarget {
            target_json,
            subagent_id,
            expected_run_id: expected_run_id.as_str().to_owned(),
        }),
        StopAgentTarget::Thread { .. } => None,
    }
}

/// One workflow run as a card shows it (`WorkflowRunViewModel`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWorkflowRunView {
    pub task_id: String,
    pub run_id: Option<String>,
    pub name: Option<String>,
    pub status: FfiWorkflowRunStatus,
    /// False once the run ended. No agent works then, whatever its last known state.
    pub is_active: bool,
    pub current_phase: Option<FfiWorkflowPhase>,
    pub phases: Vec<FfiWorkflowPhase>,
    pub counts: FfiWorkflowAgentCounts,
    pub auto_open: bool,
    pub visible_agents: Vec<FfiWorkflowAgent>,
    /// The listed agents after `visible_agents`. `hidden_count` also counts the ones no list names.
    pub more_agents: Vec<FfiWorkflowAgent>,
    pub hidden_count: u32,
    pub failure_count: u32,
    pub inline_failures: Vec<FfiWorkflowFailure>,
    pub stop_target: Option<FfiNativeStopTarget>,
    pub can_resume: bool,
    pub resumable_run_id: Option<String>,
    pub usage_limit_resets_at: Option<String>,
    pub interruption_reason: Option<String>,
    pub total_tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
}

impl From<core::WorkflowRunViewModel> for FfiWorkflowRunView {
    fn from(run: core::WorkflowRunViewModel) -> Self {
        let usage = run.usage.unwrap_or_default();
        Self {
            task_id: run.task_id,
            run_id: run.run_id,
            name: run.name,
            status: (&run.status).into(),
            is_active: run.is_active,
            current_phase: run.current_phase.map(Into::into),
            phases: run.phases.into_iter().map(Into::into).collect(),
            counts: run.counts.into(),
            auto_open: run.auto_open,
            visible_agents: run.visible_agents.into_iter().map(Into::into).collect(),
            more_agents: run.more_agents.into_iter().map(Into::into).collect(),
            hidden_count: run.hidden_count,
            failure_count: run.failure_count,
            inline_failures: run
                .inline_failures
                .into_iter()
                .map(|failure| FfiWorkflowFailure {
                    index: failure.index,
                    label: failure.label,
                    message: failure.message,
                })
                .collect(),
            stop_target: run.stop_target.and_then(stop_target),
            can_resume: run.can_resume,
            resumable_run_id: run.resumable_run_id,
            usage_limit_resets_at: run.usage_limit_resets_at,
            interruption_reason: run.interruption_reason,
            total_tokens: usage.total_tokens,
            tool_calls: usage.tool_calls,
            duration_ms: usage.duration_ms,
            last_tool_name: run.last_tool_name,
            last_tool_summary: run.last_tool_summary,
        }
    }
}

/// One native subagent or workflow that runs now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveWork {
    pub task_id: String,
    pub is_workflow: bool,
    /// The engine has not started it yet.
    pub is_pending: bool,
    pub item_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub title: Option<String>,
    pub progress: Option<String>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
    pub started_at: String,
    pub stop_target: Option<FfiNativeStopTarget>,
    pub workflow: Option<FfiWorkflowRunView>,
}

impl From<core::LiveWorkView> for FfiLiveWork {
    fn from(work: core::LiveWorkView) -> Self {
        Self {
            is_workflow: work.kind == LiveWorkKind::Workflow,
            is_pending: work.status == TurnItemStatus::Pending,
            task_id: work.task_id,
            item_id: work.item_id,
            parent_task_id: work.parent_task_id,
            title: work.title,
            progress: work.progress,
            last_tool_name: work.last_tool_name,
            last_tool_summary: work.last_tool_summary,
            tokens: work.tokens,
            tool_calls: work.tool_calls,
            duration_ms: work.duration_ms,
            started_at: work.started_at,
            stop_target: work.stop_target.and_then(stop_target),
            workflow: work.workflow.map(Into::into),
        }
    }
}

/// The workflow of a turn item (`item` of an `item.completed` line or an `item_started` frame). None when
/// it is no workflow or cannot be read.
#[uniffi::export]
pub fn workflow_item_view_json(item_json: String) -> Option<FfiWorkflowRunView> {
    let item: TurnItem = serde_json::from_str(&item_json).ok()?;
    core::project_workflow_item(&item).map(Into::into)
}

/// A bare `workflow` object, without a way to stop it.
#[uniffi::export]
pub fn workflow_run_view_json(workflow_json: String) -> Option<FfiWorkflowRunView> {
    let workflow: WorkflowRunSnapshot = serde_json::from_str(&workflow_json).ok()?;
    Some(core::project_workflow_run(&workflow, None).into())
}

/// The native work that runs in one open thread. Call `subscribed` with every `subscribe_thread`.
#[derive(uniffi::Object)]
pub struct LiveWorkHandle {
    inner: Mutex<core::ThreadLiveWorkState>,
}

impl LiveWorkHandle {
    fn lock(&self) -> MutexGuard<'_, core::ThreadLiveWorkState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl LiveWorkHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    pub fn subscribed(&self, sub_id: String) {
        self.lock().subscribed(&sub_id);
    }

    pub fn disconnected(&self) {
        self.lock().disconnected();
    }

    /// Takes a `thread_live_work` frame. False when it was not taken: draw nothing new.
    pub fn apply_frame_json(&self, frame_json: String) -> bool {
        match serde_json::from_str(&frame_json) {
            Ok(HostFrame::ThreadLiveWork { sub_id, work, .. }) => self.lock().apply(&sub_id, work),
            _ => false,
        }
    }

    /// In start order.
    pub fn items(&self) -> Vec<FfiLiveWork> {
        self.lock().views().into_iter().map(Into::into).collect()
    }

    /// Running tasks the host left out of `items`.
    pub fn hidden_count(&self) -> u32 {
        self.lock().hidden_count()
    }
}

#[cfg(test)]
#[path = "workflows_ffi_tests.rs"]
mod tests;
