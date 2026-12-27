//! What GOAT knows about one Claude workflow run's members: states, metrics and phase counts.

use goat2_contracts::TurnItemStatus;
use serde_json::Value;

use super::sanitize_subagent_name;

/// The contract's one-line name rule.
const MAX_NAME_UTF16: usize = 200;
const MAX_PREVIEW_CHARS: usize = 2_000;

/// Where one workflow agent is. The order is the display priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkflowAgentState {
    Failed,
    Running,
    Queued,
    Completed,
    /// Ended by a user stop, or never needed by a run that completed.
    Stopped,
    /// The Claude process ended under it.
    Interrupted,
}

impl WorkflowAgentState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running | Self::Queued)
    }

    pub fn status(self) -> TurnItemStatus {
        match self {
            Self::Failed => TurnItemStatus::Failed,
            Self::Running => TurnItemStatus::Running,
            Self::Queued => TurnItemStatus::Pending,
            Self::Completed => TurnItemStatus::Completed,
            Self::Stopped => TurnItemStatus::Cancelled,
            Self::Interrupted => TurnItemStatus::Interrupted,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowAgent {
    pub label: String,
    pub state: WorkflowAgentState,
    pub agent_id: Option<String>,
    pub phase_index: Option<u64>,
    pub phase_title: Option<String>,
    pub model: Option<String>,
    pub attempt: Option<u64>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u64>,
    pub duration_ms: Option<u64>,
    pub started_at_ms: Option<u64>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub prompt_preview: Option<String>,
    pub result_preview: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
    /// The answer was replayed from an earlier run's journal.
    pub cached: bool,
}

/// One phase with its members counted before any list cap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowPhaseCounts {
    pub index: Option<u64>,
    pub title: Option<String>,
    pub queued: usize,
    pub running: usize,
    pub completed: usize,
    pub failed: usize,
    /// Stopped or interrupted.
    pub stopped: usize,
}

impl WorkflowPhaseCounts {
    pub fn total(&self) -> usize {
        self.queued + self.running + self.completed + self.failed + self.stopped
    }

    pub(super) fn add(&mut self, state: WorkflowAgentState) {
        *match state {
            WorkflowAgentState::Failed => &mut self.failed,
            WorkflowAgentState::Running => &mut self.running,
            WorkflowAgentState::Queued => &mut self.queued,
            WorkflowAgentState::Completed => &mut self.completed,
            WorkflowAgentState::Stopped | WorkflowAgentState::Interrupted => &mut self.stopped,
        } += 1;
    }
}

impl WorkflowAgent {
    /// This member with its gaps filled from `other`.
    pub(super) fn filled_from(self, other: Self) -> Self {
        WorkflowAgent {
            label: self.label,
            state: self.state,
            agent_id: self.agent_id.or(other.agent_id),
            phase_index: self.phase_index.or(other.phase_index),
            phase_title: self.phase_title.or(other.phase_title),
            model: self.model.or(other.model),
            attempt: self.attempt.or(other.attempt),
            tokens: self.tokens.or(other.tokens),
            tool_calls: self.tool_calls.or(other.tool_calls),
            duration_ms: self.duration_ms.or(other.duration_ms),
            started_at_ms: self.started_at_ms.or(other.started_at_ms),
            last_tool_name: self.last_tool_name.or(other.last_tool_name),
            last_tool_summary: self.last_tool_summary.or(other.last_tool_summary),
            prompt_preview: self.prompt_preview.or(other.prompt_preview),
            result_preview: self.result_preview.or(other.result_preview),
            error: self.error.or(other.error),
            cached: self.cached || other.cached,
        }
    }

    /// One line on this member: its result, else what it does now and what it has used.
    pub(super) fn summary(&self) -> Option<String> {
        if self.state.is_terminal()
            && let Some(result) = &self.result_preview
        {
            return sanitize_subagent_name(result, MAX_NAME_UTF16);
        }
        let mut parts = Vec::new();
        match (&self.last_tool_name, &self.last_tool_summary) {
            (Some(tool), Some(summary)) => parts.push(format!("{tool}: {summary}")),
            (one, other) => parts.extend(one.clone().or_else(|| other.clone())),
        }
        if let Some(calls) = self.tool_calls.filter(|calls| *calls > 0) {
            parts.push(format!("{calls} tool calls"));
        }
        if let Some(tokens) = self.tokens.filter(|tokens| *tokens > 0) {
            parts.push(format!("{tokens} tokens"));
        }
        if self.cached {
            parts.push("cached".to_owned());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

pub(super) fn count(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

pub(super) fn name(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .and_then(|text| sanitize_subagent_name(text, MAX_NAME_UTF16))
}

pub(super) fn preview(value: Option<&Value>) -> Option<String> {
    let text = value.and_then(Value::as_str)?.trim();
    (!text.is_empty()).then(|| crate::items::truncate(text, MAX_PREVIEW_CHARS))
}

/// The fields of a workflow frame, launch answer or output file that hold free text.
const TEXT_FIELDS: [&str; 16] = [
    "description",
    "summary",
    "prompt",
    "error",
    "reason",
    "label",
    "title",
    "phaseTitle",
    "lastToolName",
    "lastToolSummary",
    "last_tool_name",
    "promptPreview",
    "resultPreview",
    "model",
    "workflow_name",
    "workflowName",
];

/// Applies `scrub` to every free text in `value`.
pub(super) fn scrub_texts(value: &mut Value, scrub: &dyn Fn(&str) -> String) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| scrub_texts(item, scrub)),
        Value::Object(fields) => {
            for (key, field) in fields {
                match field {
                    Value::String(text) if TEXT_FIELDS.contains(&key.as_str()) => {
                        *text = scrub(text);
                    }
                    Value::String(_) => {}
                    nested => scrub_texts(nested, scrub),
                }
            }
        }
        _ => {}
    }
}

/// A member as one entry or frame states it, with whether the run's own end ended it.
pub(super) struct Reported {
    pub(super) agent: WorkflowAgent,
    pub(super) ended_with_run: Option<String>,
}

pub(super) fn parse_entry(entry: &Value) -> Option<(u64, Reported)> {
    let index = count(entry.get("index"))?;
    let label = name(entry.get("label"))?;
    let started_at_ms = count(entry.get("startedAt"));
    let state = match entry.get("state").and_then(Value::as_str) {
        Some("queued") => WorkflowAgentState::Queued,
        // Claude marks a member `start` when it is scheduled; it runs once `startedAt` is set.
        Some("start") if started_at_ms.is_none() => WorkflowAgentState::Queued,
        Some("done") => WorkflowAgentState::Completed,
        Some("error") => WorkflowAgentState::Failed,
        Some("stopped" | "killed" | "cancelled") => WorkflowAgentState::Stopped,
        // An unknown state is still running, never settled.
        _ => WorkflowAgentState::Running,
    };
    let agent = WorkflowAgent {
        label,
        state,
        agent_id: name(entry.get("agentId")),
        phase_index: count(entry.get("phaseIndex")),
        phase_title: name(entry.get("phaseTitle")),
        model: name(entry.get("model")),
        attempt: count(entry.get("attempt")),
        tokens: count(entry.get("tokens")),
        tool_calls: count(entry.get("toolCalls")),
        duration_ms: count(entry.get("durationMs")),
        started_at_ms,
        last_tool_name: name(entry.get("lastToolName")),
        last_tool_summary: name(entry.get("lastToolSummary")),
        prompt_preview: preview(entry.get("promptPreview")),
        result_preview: preview(entry.get("resultPreview")),
        error: preview(entry.get("error")),
        cached: entry.get("cached").and_then(Value::as_bool) == Some(true),
    };
    let ended_with_run = entry
        .get("endedWithRun")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((
        index,
        Reported {
            agent,
            ended_with_run,
        },
    ))
}

/// How far the run is, what it is at, and what failed or still waits.
pub(super) fn phases_summary(phases: &[WorkflowPhaseCounts]) -> Vec<String> {
    let sum = |field: fn(&WorkflowPhaseCounts) -> usize| phases.iter().map(field).sum::<usize>();
    let total = sum(WorkflowPhaseCounts::total);
    if total == 0 {
        return Vec::new();
    }
    let (failed, running, queued) = (sum(|p| p.failed), sum(|p| p.running), sum(|p| p.queued));
    let done = format!("{}/{total}", total - running - queued);
    let current = phases.iter().find(|phase| phase.running + phase.queued > 0);
    let mut parts = vec![match current.and_then(|phase| phase.title.as_ref()) {
        Some(title) => format!("{title} {done}"),
        None => done,
    }];
    for (number, word) in [(failed, "failed"), (running, "running"), (queued, "queued")] {
        if number > 0 {
            parts.push(format!("{number} {word}"));
        }
    }
    parts
}

/// One workflow run as this session knows it. Counts cover every member; `agents` is a list with a
/// limit, failed members first.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowSnapshot {
    pub task_id: String,
    /// The id of the run in `SubagentUpdate` events and in its finished item.
    pub subagent_id: String,
    pub parent_task_id: Option<String>,
    pub name: Option<String>,
    /// What `Workflow` takes as `resumeFromRunId`.
    pub run_id: Option<String>,
    /// What `Workflow` takes as `scriptPath`: the path as Claude needs it, not a text to show.
    pub script_path: Option<String>,
    pub status: TurnItemStatus,
    pub end_reason: Option<String>,
    pub stopped_by_user: bool,
    pub usage_limit_wait: bool,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u64>,
    pub duration_ms: Option<u64>,
    pub phases: Vec<WorkflowPhaseCounts>,
    pub agent_total: usize,
    pub agents: Vec<WorkflowAgent>,
}
