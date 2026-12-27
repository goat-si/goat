//! Pure reducer for one Claude workflow run: phases, agents, attempts and totals.
//!
//! Claude reports a run as `workflow_progress` entries on `task_progress` frames (and as
//! `workflowProgress` in the run's output file). The rules follow GOAT v1
//! `claudeWorkflowProgress.ts`: a member in state `start` without `startedAt` still waits for a
//! slot, an older attempt never replaces a newer one, and a state never goes backwards.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::workflow_model::{
    Reported, WorkflowAgent, WorkflowAgentState, WorkflowPhaseCounts, count, name, parse_entry,
    phases_summary, preview,
};

/// Members one run may track. Claude's own limit is lower, so only a broken CLI reaches it.
const MAX_AGENTS: usize = 4096;
const MAX_PHASES: usize = 512;

/// How a member is told apart from its siblings: its place in the script, or (for an agent known
/// only from its own `task_*` frames) its task id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum AgentKey {
    Index(u64),
    Task(String),
}

#[derive(Debug, Clone, Default)]
pub(super) struct WorkflowProgress {
    pub(super) phases: BTreeMap<u64, String>,
    pub(super) agents: BTreeMap<AgentKey, WorkflowAgent>,
    pub(super) tokens: Option<u64>,
    pub(super) tool_calls: Option<u64>,
    pub(super) duration_ms: Option<u64>,
    pub(super) last_tool_name: Option<String>,
    pub(super) usage_limit_wait: bool,
    /// When the limit it waits for, or ended at, resets.
    pub(super) usage_limit_resets_at: Option<String>,
    /// Members that had already failed when the user pressed stop. Set by the stop.
    failed_before_stop: Option<BTreeSet<AgentKey>>,
    /// Members with `task_*` frames of their own, by task id.
    own_tasks: BTreeSet<String>,
}

fn merge_agent(prior: WorkflowAgent, next: WorkflowAgent) -> WorkflowAgent {
    let old_attempt = prior.attempt.unwrap_or(1);
    let attempt = next.attempt.unwrap_or(old_attempt);
    if attempt < old_attempt {
        return prior;
    }
    if attempt > old_attempt {
        // A new attempt starts clean and keeps only its place in the script.
        return WorkflowAgent {
            phase_index: next.phase_index.or(prior.phase_index),
            phase_title: next.phase_title.clone().or(prior.phase_title),
            ..next
        };
    }
    let regressed = (prior.state.is_terminal() && next.state != prior.state)
        || (prior.state == WorkflowAgentState::Running && next.state == WorkflowAgentState::Queued);
    if regressed {
        prior.filled_from(next)
    } else {
        next.filled_from(prior)
    }
}

impl WorkflowProgress {
    /// Applies one `task_progress` frame of the run itself.
    pub(super) fn apply_frame(&mut self, message: &Value) {
        if let Some(entries) = message.get("workflow_progress").and_then(Value::as_array) {
            self.apply_entries(entries);
        }
        self.apply_usage(message);
        // Every progress frame restates the wait, so a frame without it means the run moved on.
        self.usage_limit_wait = !matches!(
            message.get("usage_limit_wait"),
            None | Some(Value::Null | Value::Bool(false))
        );
        self.usage_limit_resets_at = message
            .get("usage_limit_wait")
            .and_then(crate::usage::stated_reset);
    }

    /// Totals only grow, whatever order the frames arrive in.
    pub(super) fn apply_usage(&mut self, message: &Value) {
        if let Some(tool) = name(message.get("last_tool_name")) {
            self.last_tool_name = Some(tool);
        }
        let Some(usage) = message.get("usage") else {
            return;
        };
        self.tokens = self.tokens.max(count(usage.get("total_tokens")));
        self.tool_calls = self.tool_calls.max(count(usage.get("tool_uses")));
        self.duration_ms = self.duration_ms.max(count(usage.get("duration_ms")));
    }

    /// Merges `workflow_progress` entries (a frame's, or the output file's `workflowProgress`).
    pub(super) fn apply_entries(&mut self, entries: &[Value]) {
        let mut reported = Vec::new();
        for entry in entries {
            match entry.get("type").and_then(Value::as_str) {
                Some("workflow_phase") => {
                    if let (Some(index), Some(title)) =
                        (count(entry.get("index")), name(entry.get("title")))
                        && (self.phases.len() < MAX_PHASES || self.phases.contains_key(&index))
                    {
                        self.phases.insert(index, title);
                    }
                }
                Some("workflow_agent") => reported.extend(parse_entry(entry)),
                _ => {}
            }
        }
        // A snapshot that names the members the stop ended vouches for the failures it leaves out.
        let marks_stopped = reported.iter().any(|(_, r)| r.ended_with_run.is_some());
        for (index, reported) in reported {
            self.merge(AgentKey::Index(index), reported, marks_stopped);
        }
    }

    /// Applies a `task_*` frame of one agent of this run that has a task of its own.
    pub(super) fn apply_agent_task(&mut self, task_id: &str, subtype: &str, message: &Value) {
        self.own_tasks.insert(task_id.to_owned());
        let patch = message.get("patch");
        let reported = match subtype {
            "task_notification" => message.get("status"),
            "task_updated" => patch.and_then(|p| p.get("status")),
            _ => None,
        };
        let state = match reported.and_then(Value::as_str) {
            Some("completed") => WorkflowAgentState::Completed,
            Some("failed") => WorkflowAgentState::Failed,
            Some("killed" | "stopped" | "cancelled" | "deleted") => WorkflowAgentState::Stopped,
            Some("pending") => WorkflowAgentState::Queued,
            _ => WorkflowAgentState::Running,
        };
        let key = self.key_of(task_id);
        let known = self.agents.get(&key).map(|agent| agent.label.clone());
        let usage = message.get("usage");
        let usage = |field: &str| count(usage.and_then(|u| u.get(field)));
        let text = |field: &str| message.get(field);
        let agent = WorkflowAgent {
            label: known
                .or_else(|| name(text("description")))
                .unwrap_or_else(|| "Workflow agent".to_owned()),
            state,
            agent_id: Some(task_id.to_owned()),
            phase_index: None,
            phase_title: None,
            model: None,
            attempt: None,
            tokens: usage("total_tokens"),
            tool_calls: usage("tool_uses"),
            duration_ms: usage("duration_ms"),
            started_at_ms: None,
            last_tool_name: name(text("last_tool_name")),
            last_tool_summary: (subtype == "task_progress")
                .then(|| name(text("summary")).or_else(|| name(text("description"))))
                .flatten(),
            prompt_preview: preview(text("prompt")),
            result_preview: (subtype == "task_notification")
                .then(|| preview(text("summary")))
                .flatten(),
            error: preview(text("error")).or_else(|| preview(patch?.get("error"))),
            cached: false,
        };
        let reported = Reported {
            agent,
            ended_with_run: None,
        };
        self.merge(key, reported, false);
    }

    fn merge(&mut self, key: AgentKey, reported: Reported, marks_stopped: bool) {
        let Reported {
            mut agent,
            ended_with_run,
        } = reported;
        if agent.state == WorkflowAgentState::Failed {
            let failed_first = self
                .failed_before_stop
                .as_ref()
                .is_some_and(|failed| failed.contains(&key));
            let by_stop = match ended_with_run.as_deref() {
                Some(end) => end == "stopped",
                None => self.failed_before_stop.is_some() && !marks_stopped,
            };
            if by_stop && !failed_first {
                agent.state = WorkflowAgentState::Stopped;
            }
        }
        // A member first seen through its own task frames takes its place in the script here.
        if let (AgentKey::Index(_), Some(id)) = (&key, agent.agent_id.as_ref())
            && let Some(known) = self.agents.remove(&AgentKey::Task(id.clone()))
            && !self.agents.contains_key(&key)
        {
            self.agents.insert(key.clone(), known);
        }
        let merged = match self.agents.remove(&key) {
            Some(prior) => merge_agent(prior, agent),
            None if self.agents.len() >= MAX_AGENTS => return,
            None => agent,
        };
        self.agents.insert(key, merged);
    }

    fn key_of(&self, agent_id: &str) -> AgentKey {
        self.agents
            .iter()
            .find(|(_, agent)| agent.agent_id.as_deref() == Some(agent_id))
            .map(|(key, _)| key.clone())
            .unwrap_or_else(|| AgentKey::Task(agent_id.to_owned()))
    }

    pub(super) fn agent(&self, agent_id: &str) -> Option<&WorkflowAgent> {
        self.agents.get(&self.key_of(agent_id))
    }

    pub(super) fn has_own_task(&self, agent_id: &str) -> bool {
        self.own_tasks.contains(agent_id)
    }

    /// The finished run as its output file lists it, which is where a member's last state is
    /// certain. What the file leaves out comes from the frames seen live.
    pub(super) fn rehydrated(&self, members: &[Value]) -> Self {
        let mut full = Self {
            agents: BTreeMap::new(),
            ..self.clone()
        };
        full.apply_entries(members);
        for (key, seen) in &self.agents {
            let agent = match full.agents.remove(key) {
                Some(agent) => agent.filled_from(seen.clone()),
                None => seen.clone(),
            };
            full.agents.insert(key.clone(), agent);
        }
        full
    }

    /// The user asked to stop the run: what has failed by now failed on its own.
    pub(super) fn note_user_stop(&mut self) {
        let failed = self
            .agents
            .iter()
            .filter(|(_, agent)| agent.state == WorkflowAgentState::Failed)
            .map(|(key, _)| key.clone())
            .collect();
        self.failed_before_stop.get_or_insert(failed);
    }

    /// Claude refused the stop.
    pub(super) fn forget_user_stop(&mut self) {
        self.failed_before_stop = None;
    }

    /// The run ended: every member still open gets `running` or `queued` as its end.
    pub(super) fn settle(&mut self, running: WorkflowAgentState, queued: WorkflowAgentState) {
        self.usage_limit_wait = false;
        for agent in self.agents.values_mut() {
            match agent.state {
                WorkflowAgentState::Running => agent.state = running,
                WorkflowAgentState::Queued => agent.state = queued,
                _ => {}
            }
        }
    }

    /// Every member by phase, in script order; members without a phase come last.
    pub(super) fn phase_counts(&self) -> Vec<WorkflowPhaseCounts> {
        let mut phases: BTreeMap<u64, WorkflowPhaseCounts> = BTreeMap::new();
        for (index, title) in &self.phases {
            let phase = phases.entry(*index).or_default();
            phase.index = Some(*index);
            phase.title = Some(title.clone());
        }
        let mut loose = WorkflowPhaseCounts::default();
        for agent in self.agents.values() {
            let Some(index) = agent.phase_index else {
                loose.add(agent.state);
                continue;
            };
            let phase = phases.entry(index).or_default();
            phase.index = Some(index);
            if phase.title.is_none() {
                phase.title.clone_from(&agent.phase_title);
            }
            phase.add(agent.state);
        }
        let mut counts: Vec<_> = phases.into_values().collect();
        if loose.total() > 0 {
            counts.push(loose);
        }
        counts
    }

    /// At most `cap` members, failed first, then running, queued and done.
    pub(super) fn listed_agents(&self, cap: usize) -> Vec<WorkflowAgent> {
        let mut agents: Vec<_> = self.agents.values().collect();
        // Stable, so members of one state stay in script order.
        agents.sort_by_key(|agent| agent.state);
        agents.into_iter().take(cap).cloned().collect()
    }

    /// One line on the whole run, such as `Review 3/8 · 1 failed · 2 running · 2 queued`.
    pub(super) fn summary(&self) -> Option<String> {
        let mut parts = phases_summary(&self.phase_counts());
        if self.usage_limit_wait {
            parts.push("waiting for the usage limit".to_owned());
        }
        if parts.is_empty() {
            parts.extend(self.last_tool_name.clone());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}
