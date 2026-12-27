//! A workflow run of Claude in the contract's words: the snapshot people see, what an update says besides
//! its text, and what a turn of Claude's own answers.
//!
//! The texts were redacted as they arrived. They stay whole here, since the host redacts them again and
//! cuts them last.

use goat2_contracts::{
    ContinuationTrigger, TurnItemStatus, WorkflowAgentSnapshot, WorkflowPhaseSnapshot,
    WorkflowRunSnapshot, WorkflowRunStatus, WorkflowUsage, limits::MAX_SAFE_WIRE_INTEGER,
};
use goat2_engine_api::SubagentUpdateDetail;
use serde_json::Value;

use super::workflow_model::{WorkflowAgent, WorkflowAgentState, count, name};
use super::workflow_progress::AgentKey;
use super::workflows::LiveWorkflow;
use super::{Inner, State};

fn safe(number: Option<u64>) -> Option<u64> {
    number.map(|number| number.min(MAX_SAFE_WIRE_INTEGER))
}

fn small(number: u64) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

fn run_status(status: &TurnItemStatus) -> WorkflowRunStatus {
    match status {
        TurnItemStatus::Completed => WorkflowRunStatus::Completed,
        TurnItemStatus::Failed => WorkflowRunStatus::Failed,
        TurnItemStatus::Cancelled => WorkflowRunStatus::Cancelled,
        TurnItemStatus::Interrupted => WorkflowRunStatus::Interrupted,
        // A paused run too: the task's own status says that it waits.
        _ => WorkflowRunStatus::Running,
    }
}

/// The end of work that Claude answers with a turn of its own. None for work that was stopped.
pub(super) fn answered_end(status: &TurnItemStatus) -> Option<WorkflowRunStatus> {
    matches!(status, TurnItemStatus::Completed | TurnItemStatus::Failed).then(|| run_status(status))
}

/// The `usage` of a task frame.
pub(super) fn usage_of(message: &Value) -> WorkflowUsage {
    let usage = message.get("usage");
    let field = |field: &str| count(usage.and_then(|usage| usage.get(field)));
    WorkflowUsage {
        total_tokens: safe(field("total_tokens")),
        tool_calls: field("tool_uses").map(small),
        duration_ms: safe(field("duration_ms")),
    }
}

fn agent_state(state: WorkflowAgentState) -> goat2_contracts::WorkflowAgentState {
    use goat2_contracts::WorkflowAgentState as Shown;
    match state {
        WorkflowAgentState::Failed => Shown::Failed,
        WorkflowAgentState::Running => Shown::Running,
        WorkflowAgentState::Queued => Shown::Queued,
        WorkflowAgentState::Completed => Shown::Completed,
        WorkflowAgentState::Stopped | WorkflowAgentState::Interrupted => Shown::Stopped,
    }
}

fn agent_snapshot(index: u32, agent: &WorkflowAgent) -> WorkflowAgentSnapshot {
    let failed = agent.state == WorkflowAgentState::Failed;
    let error = agent.error.as_ref().or(agent.result_preview.as_ref());
    WorkflowAgentSnapshot {
        index,
        label: agent.label.clone(),
        state: agent_state(agent.state),
        agent_id: agent.agent_id.clone(),
        phase_index: agent.phase_index.and_then(|index| index.try_into().ok()),
        model: agent.model.clone(),
        error: error.filter(|_| failed).cloned(),
        last_tool_name: agent.last_tool_name.clone(),
        last_tool_summary: agent.last_tool_summary.clone(),
        tokens: safe(agent.tokens),
        tool_calls: agent.tool_calls.map(small),
        duration_ms: safe(agent.duration_ms),
    }
}

impl LiveWorkflow {
    fn agent_snapshots(&self) -> Vec<WorkflowAgentSnapshot> {
        let agents = &self.progress.agents;
        // A member known only from its own frames has no place in the script yet: it comes last.
        let places = agents.keys().filter_map(|key| match key {
            AgentKey::Index(index) => u32::try_from(*index).ok(),
            AgentKey::Task(_) => None,
        });
        let mut next = places.max().map_or(0, |last| last.saturating_add(1));
        let place = |key: &AgentKey| {
            if let AgentKey::Index(index) = key
                && let Ok(index) = u32::try_from(*index)
            {
                return index;
            }
            let own = next;
            next = next.saturating_add(1);
            own
        };
        let places: Vec<u32> = agents.keys().map(place).collect();
        let listed = places.into_iter().zip(agents.values());
        listed
            .map(|(index, agent)| agent_snapshot(index, agent))
            .collect()
    }

    /// The run as it is now. Every agent is counted, then the lists are cut to their bounds.
    pub(super) fn run_snapshot(&self) -> WorkflowRunSnapshot {
        let status = run_status(&self.status());
        let ended = |wanted: WorkflowRunStatus| self.end.is_some() && status == wanted;
        let progress = &self.progress;
        let usage = WorkflowUsage {
            total_tokens: safe(progress.tokens),
            tool_calls: progress.tool_calls.map(small),
            duration_ms: safe(progress.duration_ms),
        };
        let phases = progress.phase_counts().into_iter().filter_map(|phase| {
            let index = u32::try_from(phase.index?).ok()?;
            Some(WorkflowPhaseSnapshot {
                index,
                title: phase.title.unwrap_or_else(|| format!("Phase {index}")),
                detail: None,
                counts: Default::default(),
            })
        });
        let completed = ended(WorkflowRunStatus::Completed);
        let mut run = WorkflowRunSnapshot {
            run_id: self.launch.run_id.clone(),
            workflow_name: self.launch.name.clone(),
            phases: phases.collect(),
            agents: self.agent_snapshots(),
            usage: (usage != WorkflowUsage::default()).then_some(usage),
            last_tool_name: progress.last_tool_name.clone(),
            usage_limit_resets_at: (progress.usage_limit_resets_at.clone()).filter(|_| !completed),
            script_path: self.launch.script_path.clone(),
            transcript_dir: self.launch.transcript_dir.clone(),
            output_file: self.output_file.clone(),
            resumable_run_id: (self.launch.run_id.clone())
                .filter(|_| ended(WorkflowRunStatus::Interrupted)),
            interruption_reason: (self.end.as_ref())
                .filter(|_| !completed)
                .and_then(|end| end.reason.clone()),
            ..WorkflowRunSnapshot::new(self.task_id.clone(), status.clone())
        };
        run.limit_lists();
        run
    }

    /// What an update of the run says besides its text.
    pub(super) fn run_detail(&self) -> SubagentUpdateDetail {
        let progress = &self.progress;
        SubagentUpdateDetail {
            parent_task_id: self.parent_id.clone(),
            workflow: Some(self.run_snapshot()),
            last_tool_name: progress.last_tool_name.clone(),
            last_tool_summary: None,
            tokens: safe(progress.tokens),
            tool_calls: progress.tool_calls.map(small),
            duration_ms: safe(progress.duration_ms),
            transcript_path: None,
        }
    }

    /// The same for one of its agents.
    pub(super) fn agent_detail(&self, agent: &WorkflowAgent) -> SubagentUpdateDetail {
        SubagentUpdateDetail {
            parent_task_id: Some(self.subagent_id.clone()),
            workflow: None,
            last_tool_name: agent.last_tool_name.clone(),
            last_tool_summary: agent.last_tool_summary.clone(),
            tokens: safe(agent.tokens),
            tool_calls: agent.tool_calls.map(small),
            duration_ms: safe(agent.duration_ms),
            transcript_path: None,
        }
    }

    /// This run as the reason of the turn Claude starts after it.
    pub(super) fn wake_trigger(&self) -> ContinuationTrigger {
        let counted = |state: WorkflowAgentState| {
            let agents = self.progress.agents.values();
            let number = agents.filter(|agent| agent.state == state).count();
            Some(u32::try_from(number).unwrap_or(u32::MAX))
        };
        ContinuationTrigger {
            task_id: self.subagent_id.clone(),
            workflow_name: self.launch.name.clone(),
            status: run_status(&self.status()),
            completed_agents: counted(WorkflowAgentState::Completed),
            failed_agents: counted(WorkflowAgentState::Failed),
            duration_ms: safe(self.progress.duration_ms),
        }
    }
}

impl Inner {
    /// What a `task_*` frame of an ordinary subagent says besides its text. None when nothing.
    pub(super) fn task_detail(
        &self,
        state: &State,
        message: &Value,
    ) -> Option<Box<SubagentUpdateDetail>> {
        let scrubbed = |field: &str| {
            let text = message.get(field).and_then(Value::as_str)?;
            let text = self.redact_secrets(&self.tool_redaction.scrub_output_text(text));
            name(Some(&Value::String(text)))
        };
        let usage = usage_of(message);
        let progress = message.get("subtype").and_then(Value::as_str) == Some("task_progress");
        let detail = SubagentUpdateDetail {
            parent_task_id: (message.get("parent_task_id").and_then(Value::as_str))
                .map(|id| state.shown_id(id)),
            workflow: None,
            last_tool_name: scrubbed("last_tool_name"),
            last_tool_summary: progress.then(|| scrubbed("summary")).flatten(),
            tokens: usage.total_tokens,
            tool_calls: usage.tool_calls,
            duration_ms: usage.duration_ms,
            transcript_path: None,
        };
        (detail != SubagentUpdateDetail::default()).then(|| Box::new(detail))
    }
}
