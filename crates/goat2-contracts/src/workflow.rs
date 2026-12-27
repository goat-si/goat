//! A background workflow run: one engine task that starts many agents in phases.
//!
//! A driver fills [WorkflowRunSnapshot] with every agent it knows and calls
//! [WorkflowRunSnapshot::normalize] before sending it. That counts the agents of each phase first and
//! only then shortens the agent list, so a count never describes a shortened list.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::text::clamp_chars;

/// Agents kept on one snapshot. The counts cover all of them.
pub const WORKFLOW_AGENTS_MAX: usize = 64;
/// Phases kept on one snapshot. The agents of later phases are counted in `unphasedCounts`.
pub const WORKFLOW_PHASES_MAX: usize = 64;
/// Characters of a name, label, title or tool name.
pub const WORKFLOW_NAME_MAX_CHARS: usize = 200;
/// Characters of an agent's error, a tool summary or an interruption reason.
pub const WORKFLOW_TEXT_MAX_CHARS: usize = 500;
/// Characters of a path or an id.
pub const WORKFLOW_PATH_MAX_CHARS: usize = 1024;

crate::open_enum! {
    /// How a workflow run is going.
    pub enum WorkflowRunStatus {
        Queued => "queued",
        Running => "running",
        Completed => "completed",
        Failed => "failed",
        Interrupted => "interrupted",
        Cancelled => "cancelled",
    }
}

impl WorkflowRunStatus {
    /// Nothing more happens in this run.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Interrupted | Self::Cancelled
        )
    }
}

crate::open_enum! {
    /// How one agent of a workflow is going.
    pub enum WorkflowAgentState {
        Queued => "queued",
        Running => "running",
        Completed => "completed",
        Failed => "failed",
        /// Ended without a result and without failing: a person stopped it, its run ended first, or
        /// the run never needed it.
        Stopped => "stopped",
    }
}

impl WorkflowAgentState {
    /// Display order: failed, running, queued, completed, stopped, then states of a newer build.
    pub fn priority(&self) -> u8 {
        match self {
            Self::Failed => 0,
            Self::Running => 1,
            Self::Queued => 2,
            Self::Completed => 3,
            Self::Stopped => 4,
            Self::Unknown(_) => 5,
        }
    }
}

/// Agents by state. `total` also counts agents that were stopped and ones in a state this build does not
/// know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkflowAgentCounts {
    pub total: u32,
    pub queued: u32,
    pub running: u32,
    pub completed: u32,
    pub failed: u32,
}

impl WorkflowAgentCounts {
    pub fn note(&mut self, state: &WorkflowAgentState) {
        let slot = match state {
            WorkflowAgentState::Queued => Some(&mut self.queued),
            WorkflowAgentState::Running => Some(&mut self.running),
            WorkflowAgentState::Completed => Some(&mut self.completed),
            WorkflowAgentState::Failed => Some(&mut self.failed),
            WorkflowAgentState::Stopped | WorkflowAgentState::Unknown(_) => None,
        };
        if let Some(slot) = slot {
            *slot = slot.saturating_add(1);
        }
        self.total = self.total.saturating_add(1);
    }

    pub fn add(&mut self, other: &Self) {
        self.total = self.total.saturating_add(other.total);
        self.queued = self.queued.saturating_add(other.queued);
        self.running = self.running.saturating_add(other.running);
        self.completed = self.completed.saturating_add(other.completed);
        self.failed = self.failed.saturating_add(other.failed);
    }

    /// Counts read from an agent list replace stated ones unless that list was already shortened.
    fn update_from(&mut self, listed: Self) {
        if listed.total >= self.total {
            *self = listed;
        }
    }
}

/// One phase of a workflow, in the order the workflow runs them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPhaseSnapshot {
    /// The id agents name in `phaseIndex`. Unique in one run.
    pub index: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// Every agent of the phase, also the ones left out of `agents`.
    #[serde(default)]
    pub counts: WorkflowAgentCounts,
}

/// One agent of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAgentSnapshot {
    /// Position in start order. Unique in one run.
    pub index: u32,
    pub label: String,
    pub state: WorkflowAgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<String>,
    /// The phase it belongs to. Absent when the workflow names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phase_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Why it failed, redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_summary: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_calls: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
}

/// What a workflow used so far, over all its agents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowUsage {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_calls: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
}

/// One workflow run, whole: a newer snapshot replaces an older one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunSnapshot {
    /// The engine's id of the run. Absent until the engine names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<String>,
    /// The engine task that runs the workflow.
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_name: Option<String>,
    pub status: WorkflowRunStatus,
    #[serde(default)]
    #[schemars(length(max = 64))]
    pub phases: Vec<WorkflowPhaseSnapshot>,
    /// At most [WORKFLOW_AGENTS_MAX], in display order (failed, running, queued, completed).
    #[serde(default)]
    #[schemars(length(max = 64))]
    pub agents: Vec<WorkflowAgentSnapshot>,
    /// Agents outside the listed phases.
    #[serde(default)]
    pub unphased_counts: WorkflowAgentCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage: Option<WorkflowUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_summary: Option<String>,
    /// When the usage limit that stopped the run ends, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage_limit_resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub script_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transcript_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_file: Option<String>,
    /// Set when the engine can continue this run, with the id to continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resumable_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub interruption_reason: Option<String>,
}

impl WorkflowRunSnapshot {
    pub fn new(task_id: impl Into<String>, status: WorkflowRunStatus) -> Self {
        Self {
            run_id: None,
            task_id: task_id.into(),
            workflow_name: None,
            status,
            phases: Vec::new(),
            agents: Vec::new(),
            unphased_counts: WorkflowAgentCounts::default(),
            usage: None,
            last_tool_name: None,
            last_tool_summary: None,
            usage_limit_resets_at: None,
            script_path: None,
            transcript_dir: None,
            output_file: None,
            resumable_run_id: None,
            interruption_reason: None,
        }
    }

    /// Every agent of the run, also the ones left out of `agents`.
    pub fn counts(&self) -> WorkflowAgentCounts {
        let mut all = self.unphased_counts;
        for phase in &self.phases {
            all.add(&phase.counts);
        }
        all
    }

    /// Count, then shorten: fills the counts from the whole agent list, puts the agents in display
    /// order and applies every bound. Repeating it changes nothing.
    pub fn normalize(&mut self) {
        self.limit_lists();
        self.limit_text();
    }

    /// The first half of [Self::normalize]: counts, then shortens the lists. The texts stay whole,
    /// for a host that redacts them before they are cut. The ids are no such texts and are cut here.
    pub fn limit_lists(&mut self) {
        self.count_agents();
        self.limit_agents(WORKFLOW_AGENTS_MAX);
        self.limit_ids();
    }

    /// Cuts what [Self::for_each_text] leaves out.
    fn limit_ids(&mut self) {
        let id = |text: &mut String| clamp(text, WORKFLOW_PATH_MAX_CHARS);
        id(&mut self.task_id);
        for text in [
            &mut self.run_id,
            &mut self.usage_limit_resets_at,
            &mut self.resumable_run_id,
        ] {
            text.iter_mut().for_each(id);
        }
        for agent in &mut self.agents {
            agent.agent_id.iter_mut().for_each(id);
        }
    }

    /// Keeps the first `max` agents in display order. The counts stay as they are, so call it only
    /// after [Self::limit_lists].
    pub fn limit_agents(&mut self, max: usize) {
        self.agents
            .sort_by_key(|agent| (agent.state.priority(), agent.index));
        self.agents.truncate(max);
    }

    fn count_agents(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.phases.retain(|phase| seen.insert(phase.index));
        let mut listed = std::collections::HashMap::<u32, WorkflowAgentCounts>::new();
        let mut unphased = WorkflowAgentCounts::default();
        for agent in &self.agents {
            match agent.phase_index.filter(|index| seen.contains(index)) {
                Some(index) => listed.entry(index).or_default().note(&agent.state),
                None => unphased.note(&agent.state),
            }
        }
        for phase in &mut self.phases {
            phase
                .counts
                .update_from(listed.remove(&phase.index).unwrap_or_default());
        }
        self.unphased_counts.update_from(unphased);
        if self.phases.len() > WORKFLOW_PHASES_MAX {
            for phase in self.phases.split_off(WORKFLOW_PHASES_MAX) {
                self.unphased_counts.add(&phase.counts);
            }
        }
    }

    fn limit_text(&mut self) {
        let name = |text: &mut String| clamp(text, WORKFLOW_NAME_MAX_CHARS);
        let long = |text: &mut String| clamp(text, WORKFLOW_TEXT_MAX_CHARS);
        let path = |text: &mut String| clamp(text, WORKFLOW_PATH_MAX_CHARS);
        for text in [&mut self.workflow_name, &mut self.last_tool_name] {
            text.iter_mut().for_each(name);
        }
        for text in [&mut self.last_tool_summary, &mut self.interruption_reason] {
            text.iter_mut().for_each(long);
        }
        for text in [
            &mut self.script_path,
            &mut self.transcript_dir,
            &mut self.output_file,
        ] {
            text.iter_mut().for_each(path);
        }
        for phase in &mut self.phases {
            name(&mut phase.title);
            phase.detail.iter_mut().for_each(long);
        }
        for agent in &mut self.agents {
            name(&mut agent.label);
            for text in [&mut agent.model, &mut agent.last_tool_name] {
                text.iter_mut().for_each(name);
            }
            for text in [&mut agent.error, &mut agent.last_tool_summary] {
                text.iter_mut().for_each(long);
            }
        }
    }

    /// Every free-form text of the run, for redaction. The ids used to address the run are left out.
    pub fn for_each_text(&mut self, mut edit: impl FnMut(&mut String)) {
        for text in [
            &mut self.workflow_name,
            &mut self.last_tool_name,
            &mut self.last_tool_summary,
            &mut self.script_path,
            &mut self.transcript_dir,
            &mut self.output_file,
            &mut self.interruption_reason,
        ] {
            text.iter_mut().for_each(&mut edit);
        }
        for phase in &mut self.phases {
            edit(&mut phase.title);
            phase.detail.iter_mut().for_each(&mut edit);
        }
        for agent in &mut self.agents {
            edit(&mut agent.label);
            for text in [
                &mut agent.model,
                &mut agent.error,
                &mut agent.last_tool_name,
                &mut agent.last_tool_summary,
            ] {
                text.iter_mut().for_each(&mut edit);
            }
        }
    }
}

pub(crate) fn clamp(text: &mut String, max: usize) {
    if text.len() > max && text.chars().nth(max).is_some() {
        *text = clamp_chars(text, max);
    }
}

/// What started a turn the engine began on its own (`input.accepted` of a continuation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContinuationTrigger {
    pub task_id: String,
    /// Absent when the work was no workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_name: Option<String>,
    pub status: WorkflowRunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completed_agents: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failed_agents: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
}

impl ContinuationTrigger {
    /// `redact` sees the free-form text whole. Then every bound is applied.
    pub fn clean(&mut self, redact: impl FnOnce(&mut String)) {
        clamp(&mut self.task_id, WORKFLOW_PATH_MAX_CHARS);
        if let Some(name) = &mut self.workflow_name {
            redact(name);
            clamp(name, WORKFLOW_NAME_MAX_CHARS);
        }
    }
}
