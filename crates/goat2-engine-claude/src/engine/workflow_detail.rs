//! `read_subagent_detail` for a workflow run and for each of its agents.

use super::contained_file::is_in_projects;
use super::workflow_model::{WorkflowAgent, scrub_texts};
use super::workflow_progress::{AgentKey, WorkflowProgress};
use super::workflow_transcript::{read_agent_transcript, read_output_members};
use super::*;
use goat2_contracts::SubagentStepKind;

/// What a read needs of a run, taken under the state lock so the files are read outside it.
struct DetailSource {
    progress: WorkflowProgress,
    /// The member asked for; None for the run as a whole.
    member: Option<AgentKey>,
    transcript_dir: Option<String>,
    /// Only a finished run's output is complete.
    output_file: Option<String>,
    result: Option<String>,
}

impl DetailSource {
    fn read(self, scrub: &dyn Fn(&str) -> String) -> Option<goat2_engine_api::SubagentDetail> {
        let progress = match self.output_file.as_deref().and_then(read_output_members) {
            Some(mut members) => {
                for member in &mut members {
                    scrub_texts(member, scrub);
                }
                self.progress.rehydrated(&members)
            }
            None => self.progress,
        };
        let Some(key) = self.member else {
            return Some(run_trace(&progress, self.result).to_detail(scrub));
        };
        let agent = progress.agents.get(&key)?;
        let transcript = self
            .transcript_dir
            .as_deref()
            .zip(agent.agent_id.as_deref())
            .and_then(|(dir, id)| read_agent_transcript(dir, id, scrub));
        let mut trace = transcript.unwrap_or_else(|| preview_trace(agent));
        if trace.result.is_none() {
            trace.result.clone_from(&agent.result_preview);
        }
        if trace.model.is_none() {
            trace.model.clone_from(&agent.model);
        }
        let mut detail = trace.to_detail(scrub);
        detail.duration_ms = detail.duration_ms.or(agent.duration_ms);
        Some(detail)
    }
}

fn step(kind: SubagentStepKind, at_ms: i64, text: String, error: bool) -> SubagentTraceStep {
    let (text, _) = cut_subagent_step_text(&text);
    SubagentTraceStep {
        kind,
        at_ms,
        model: None,
        text: Some(text),
        tools: Vec::new(),
        error,
    }
}

/// An agent without a readable transcript: what Claude's own previews say.
fn preview_trace(agent: &WorkflowAgent) -> SubagentTrace {
    let at = agent
        .started_at_ms
        .and_then(|ms| i64::try_from(ms).ok())
        .unwrap_or(0);
    let mut trace = SubagentTrace::new(at, agent.model.clone(), None);
    for (kind, text) in [
        (SubagentStepKind::Input, &agent.prompt_preview),
        (SubagentStepKind::Model, &agent.result_preview),
    ] {
        if let Some(text) = text {
            trace.push_step(step(kind, at, text.clone(), false));
        }
    }
    trace
}

/// The run as a whole: one step for each member, in display order.
fn run_trace(progress: &WorkflowProgress, result: Option<String>) -> SubagentTrace {
    let listed = progress.listed_agents(MAX_SUBAGENT_STEPS);
    let mut trace = SubagentTrace::new(0, None, None);
    trace.truncated = listed.len() < progress.agents.len();
    for agent in listed {
        let at = agent
            .started_at_ms
            .and_then(|ms| i64::try_from(ms).ok())
            .unwrap_or(0);
        let mut line = match &agent.phase_title {
            Some(phase) => format!("{phase} / {}", agent.label),
            None => agent.label.clone(),
        };
        line.push_str(&format!(": {}", agent.state.status().as_str()));
        if let Some(summary) = agent.summary() {
            line.push_str(&format!(" ({summary})"));
        }
        let failed = agent.state == super::workflow_model::WorkflowAgentState::Failed;
        trace.push_step(step(SubagentStepKind::Model, at, line, failed));
    }
    trace.last_ms = trace.started_ms;
    trace.result = result;
    trace
}

impl Inner {
    /// None when `item_id` names no workflow run or agent of this session.
    pub(super) async fn read_workflow_detail(
        self: &Arc<Self>,
        item_id: &str,
    ) -> Option<goat2_engine_api::SubagentDetail> {
        let source = {
            let state = self.state.lock().ok()?;
            let (workflow, member) = state.workflow_by_subagent(item_id)?;
            DetailSource {
                progress: workflow.progress.clone(),
                member,
                transcript_dir: workflow.launch.transcript_dir.clone(),
                output_file: workflow
                    .output_file
                    .clone()
                    .filter(|_| workflow.end.is_some()),
                result: workflow.end.as_ref().and_then(|end| {
                    let parts: Vec<String> = [end.reason.clone(), end.summary.clone()]
                        .into_iter()
                        .flatten()
                        .collect();
                    (!parts.is_empty()).then(|| parts.join("\n"))
                }),
            }
        };
        let inner = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let home = crate::launch::resolve_claude_config_dir(
                &inner.launch.env,
                Some(std::path::Path::new(&inner.cwd)),
            );
            let mut source = source;
            source.transcript_dir = source
                .transcript_dir
                .zip(home)
                .filter(|(dir, home)| is_in_projects(dir, home))
                .map(|(dir, _)| dir);
            let scrub =
                |text: &str| inner.redact_secrets(&inner.tool_redaction.scrub_output_text(text));
            let mut detail = source.read(&scrub)?;
            if detail.duration_ms == Some(0) {
                detail.duration_ms = None;
            }
            Some(detail)
        })
        .await
        .ok()
        .flatten()
    }
}
