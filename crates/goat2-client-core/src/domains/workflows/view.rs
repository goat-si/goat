//! One workflow run as a card shows it.

use goat2_contracts::{
    EngineDriver, StopAgentTarget, TurnItem, TurnItemBody, WorkflowAgentCounts,
    WorkflowAgentSnapshot, WorkflowAgentState, WorkflowPhaseSnapshot, WorkflowRunSnapshot,
    WorkflowRunStatus, WorkflowUsage,
};

use super::errors::clean_failure;

/// Agents a card lists. The rest is `hidden_count`.
pub const VISIBLE_AGENTS: usize = 5;
/// Failures a card spells out.
pub const INLINE_FAILURES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowPhaseState {
    /// No agent of it started.
    Waiting,
    /// Agents of it work or still have to start.
    Running,
    /// Every agent ended and none failed. Stopped ones are in `total` only.
    Completed,
    /// Every agent ended and some failed.
    Failed,
}

/// One phase. `position` of `count` is how a person counts it, from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowPhaseView {
    pub index: u32,
    pub position: u32,
    pub count: u32,
    pub title: String,
    pub detail: Option<String>,
    pub state: WorkflowPhaseState,
    /// Agents that completed. Failed ones are in `failed`.
    pub done: u32,
    pub failed: u32,
    pub running: u32,
    pub queued: u32,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowAgentView {
    pub index: u32,
    pub label: String,
    pub state: WorkflowAgentState,
    /// `subagentId` of the item that recorded its work. None until the engine names the agent.
    pub agent_id: Option<String>,
    pub phase_index: Option<u32>,
    pub model: Option<String>,
    /// Why it failed, as [WorkflowFailureView::message].
    pub error: Option<String>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFailureView {
    pub index: u32,
    pub label: String,
    /// One line without a stack trace. None when the agent gave no reason.
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunViewModel {
    pub task_id: String,
    pub run_id: Option<String>,
    pub name: Option<String>,
    pub status: WorkflowRunStatus,
    /// The run has not ended. When false, no agent works, whatever its last known state.
    pub is_active: bool,
    pub current_phase: Option<WorkflowPhaseView>,
    pub phases: Vec<WorkflowPhaseView>,
    /// Every agent, also the ones the snapshot left out.
    pub counts: WorkflowAgentCounts,
    /// Show the card open: the run is going or it failed.
    pub auto_open: bool,
    /// At most [VISIBLE_AGENTS]: failed, running, queued, then completed.
    pub visible_agents: Vec<WorkflowAgentView>,
    /// The agents of the snapshot after the visible ones, in the same order. `hidden_count` also counts
    /// the ones the snapshot left out.
    pub more_agents: Vec<WorkflowAgentView>,
    pub hidden_count: u32,
    pub failure_count: u32,
    /// At most [INLINE_FAILURES].
    pub inline_failures: Vec<WorkflowFailureView>,
    /// What to send in `stop_agents`. None when nothing can be stopped.
    pub stop_target: Option<StopAgentTarget>,
    /// The run ended early and the engine can go on from it.
    pub can_resume: bool,
    pub resumable_run_id: Option<String>,
    pub usage_limit_resets_at: Option<String>,
    pub interruption_reason: Option<String>,
    pub usage: Option<WorkflowUsage>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
}

/// `stop` names the run for `stop_agents`. It is dropped once the run ended.
pub fn project_workflow_run(
    workflow: &WorkflowRunSnapshot,
    stop: Option<StopAgentTarget>,
) -> WorkflowRunViewModel {
    // Counts and order as the host makes them, also for a snapshot that skipped that step.
    let mut run = workflow.clone();
    run.limit_lists();
    let is_active = !run.status.is_terminal();
    let phases: Vec<_> = (1u32..)
        .zip(&run.phases)
        .map(|(position, phase)| phase_view(phase, position, run.phases.len()))
        .collect();
    let counts = run.counts();
    let mut visible_agents: Vec<_> = run.agents.iter().map(agent_view).collect();
    let more_agents = visible_agents.split_off(visible_agents.len().min(VISIBLE_AGENTS));
    let shown = u32::try_from(visible_agents.len()).unwrap_or(u32::MAX);
    let inline_failures = run
        .agents
        .iter()
        .filter(|agent| agent.state == WorkflowAgentState::Failed)
        .take(INLINE_FAILURES)
        .map(|agent| WorkflowFailureView {
            index: agent.index,
            label: agent.label.clone(),
            message: agent.error.as_deref().and_then(clean_failure),
        })
        .collect();
    let resumable_run_id = run.resumable_run_id.filter(|id| !id.trim().is_empty());
    WorkflowRunViewModel {
        current_phase: current_phase(&phases, &run.status).cloned(),
        phases,
        auto_open: is_active || run.status == WorkflowRunStatus::Failed,
        hidden_count: counts.total.saturating_sub(shown),
        failure_count: counts.failed,
        counts,
        visible_agents,
        more_agents,
        inline_failures,
        stop_target: stop.filter(|_| is_active),
        can_resume: !is_active
            && run.status != WorkflowRunStatus::Completed
            && resumable_run_id.is_some(),
        resumable_run_id,
        interruption_reason: run.interruption_reason.as_deref().and_then(clean_failure),
        task_id: run.task_id,
        run_id: run.run_id,
        name: run.workflow_name.filter(|name| !name.trim().is_empty()),
        status: run.status,
        is_active,
        usage_limit_resets_at: run.usage_limit_resets_at,
        usage: run.usage,
        last_tool_name: run.last_tool_name,
        last_tool_summary: run.last_tool_summary,
    }
}

/// The workflow of a thread's turn item. None when the item is no workflow.
pub fn project_workflow_item(item: &TurnItem) -> Option<WorkflowRunViewModel> {
    let TurnItemBody::Subagent {
        subagent_id,
        driver,
        workflow: Some(workflow),
        ..
    } = &item.body
    else {
        return None;
    };
    let driver = serde_json::from_value::<EngineDriver>(driver.as_str().into()).ok();
    let stop = driver
        .zip(item.run_id.clone())
        .map(|(driver, expected_run_id)| StopAgentTarget::Native {
            driver,
            subagent_id: subagent_id.clone(),
            expected_run_id,
        });
    Some(project_workflow_run(workflow, stop))
}

fn phase_view(phase: &WorkflowPhaseSnapshot, position: u32, count: usize) -> WorkflowPhaseView {
    let counts = phase.counts;
    let state = if counts.total == counts.queued {
        WorkflowPhaseState::Waiting
    } else if counts.running > 0 || counts.queued > 0 {
        WorkflowPhaseState::Running
    } else if counts.failed > 0 {
        WorkflowPhaseState::Failed
    } else {
        WorkflowPhaseState::Completed
    };
    WorkflowPhaseView {
        index: phase.index,
        position,
        count: u32::try_from(count).unwrap_or(u32::MAX),
        title: phase.title.clone(),
        detail: phase.detail.clone(),
        state,
        done: counts.completed,
        failed: counts.failed,
        running: counts.running,
        queued: counts.queued,
        total: counts.total,
    }
}

/// Where the run is: the furthest phase with a working agent, else the furthest one begun and not
/// done, else the next one with agents to start, else the furthest one begun, else the first. A
/// completed run is at its last phase.
fn current_phase<'a>(
    phases: &'a [WorkflowPhaseView],
    status: &WorkflowRunStatus,
) -> Option<&'a WorkflowPhaseView> {
    if *status == WorkflowRunStatus::Completed {
        return phases.last();
    }
    let furthest = |test: fn(&WorkflowPhaseView) -> bool| phases.iter().rev().find(|p| test(p));
    furthest(|phase| phase.running > 0)
        .or_else(|| furthest(|phase| phase.state == WorkflowPhaseState::Running))
        .or_else(|| {
            phases
                .iter()
                .find(|phase| phase.queued > 0 && !status.is_terminal())
        })
        .or_else(|| furthest(|phase| phase.state != WorkflowPhaseState::Waiting))
        .or(phases.first())
}

fn agent_view(agent: &WorkflowAgentSnapshot) -> WorkflowAgentView {
    WorkflowAgentView {
        index: agent.index,
        label: agent.label.clone(),
        state: agent.state.clone(),
        agent_id: agent.agent_id.clone().filter(|id| !id.trim().is_empty()),
        phase_index: agent.phase_index,
        model: agent.model.clone(),
        error: agent.error.as_deref().and_then(clean_failure),
        last_tool_name: agent.last_tool_name.clone(),
        last_tool_summary: agent.last_tool_summary.clone(),
        tokens: agent.tokens,
        tool_calls: agent.tool_calls,
        duration_ms: agent.duration_ms,
    }
}
