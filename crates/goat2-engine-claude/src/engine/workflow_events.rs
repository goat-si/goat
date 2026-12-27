//! What the host sees of a workflow run: updates for the run and each of its agents, the finished
//! item, and the snapshot of every run.

use super::workflow_model::{
    WorkflowAgent, WorkflowAgentState, WorkflowSnapshot, name, scrub_texts,
};
use super::workflow_progress::AgentKey;
use super::workflow_transcript::transcript_path;
use super::*;
use goat2_engine_api::SubagentUpdateDetail;

const MAX_LISTED_AGENTS: usize = 200;

/// What the host last heard under one member's id.
#[derive(Debug, Clone)]
pub(super) struct Announced {
    pub(super) member: AgentKey,
    attempt: u64,
    status: TurnItemStatus,
    progress: Option<String>,
    detail: SubagentUpdateDetail,
    /// Looked up until it is found.
    transcript_path: Option<String>,
}

/// The id the host knows a member by: its own agent, else (until Claude names one) its place in the
/// script and its attempt.
fn public_id(workflow: &str, key: &AgentKey, agent: &WorkflowAgent) -> String {
    match (&agent.agent_id, key) {
        (Some(id), _) | (None, AgentKey::Task(id)) => id.clone(),
        (None, AgentKey::Index(index)) => {
            format!("{workflow}:agent:{index}:{}", agent.attempt.unwrap_or(1))
        }
    }
}

impl Inner {
    /// The row of a `Workflow` call before or without a run.
    pub(super) fn workflow_call_body(
        &self,
        tool_id: &str,
        call: &ToolCall,
        result: Option<String>,
    ) -> TurnItemBody {
        self.workflow_body(tool_id, &call.input, None, result)
    }

    fn workflow_body(
        &self,
        subagent_id: &str,
        input: &Value,
        workflow: Option<&LiveWorkflow>,
        result: Option<String>,
    ) -> TurnItemBody {
        const MAX_PROMPT_CHARS: usize = 4_000;
        let scrub = |text: &str| self.redact_secrets(&self.tool_redaction.scrub_output_text(text));
        let prompt = ["script", "name", "description", "scriptPath"]
            .iter()
            .find_map(|field| {
                input
                    .get(*field)
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
            })
            .map(|text| items::truncate(&scrub(text), MAX_PROMPT_CHARS))
            .unwrap_or_default();
        TurnItemBody::Subagent {
            subagent_id: subagent_id.to_owned(),
            origin: SubagentOrigin::ProviderNative,
            driver: DRIVER.to_string(),
            provider_instance_id: self.provider_instance_id.clone(),
            child_thread_id: None,
            child_session_id: None,
            model: None,
            duration_ms: workflow.and_then(|w| w.progress.duration_ms),
            prompt,
            progress: workflow
                .and_then(|w| w.launch.name.clone().or_else(|| w.progress.summary()))
                .or_else(|| {
                    let given = input.get("name").and_then(Value::as_str)?;
                    name(Some(&json!(scrub(given))))
                }),
            result: result.map(|text| scrub(&text)),
            workflow: workflow.map(|workflow| Box::new(workflow.run_snapshot())),
        }
    }

    /// `message` with every text Claude wrote in it redacted, so nothing is cut to size, kept or
    /// shown before that. Ids, states and paths stay as they are.
    pub(super) fn scrub_workflow_frame(&self, mut message: Value) -> Value {
        scrub_texts(&mut message, &|text| {
            self.redact_secrets(&self.tool_redaction.scrub_output_text(text))
        });
        message
    }

    pub(super) fn complete_workflow_item(&self, state: &mut State, workflow: &mut LiveWorkflow) {
        let (Some(turn_id), Some(tool_id)) =
            (workflow.turn_id.clone(), workflow.tool_use_id.clone())
        else {
            return;
        };
        let Some(call) = workflow.call.take() else {
            return;
        };
        let end = workflow.end.clone();
        let mut result: Vec<String> = Vec::new();
        if let Some(end) = &end {
            result.extend(end.reason.clone());
            result.extend(end.summary.clone());
            if end.status == TurnItemStatus::Interrupted
                && let Some(run) = &workflow.launch.run_id
            {
                result.push(format!("Workflow run {run} can be resumed."));
            }
        }
        let body = self.workflow_body(
            &workflow.subagent_id,
            &call.input,
            Some(workflow),
            (!result.is_empty()).then(|| result.join("\n")),
        );
        let status = workflow.status();
        let mut item = self.item(state, &turn_id, &tool_id, Some(&tool_id), status, body);
        call.keep_start(&mut item);
        self.complete(state, &turn_id, item, Some(&tool_id));
    }

    /// Tells the host what changed: each member under its own id, then the run. Every id told as
    /// open is told as ended, also one its member no longer goes by.
    pub(super) fn publish_workflow(&self, workflow: &mut LiveWorkflow) {
        let scrub = |text: String| self.tool_redaction.scrub_output_text(&text);
        let mut members = Vec::new();
        for (key, agent) in &workflow.progress.agents {
            let id = public_id(&workflow.task_id, key, agent);
            // Claude names a waiting member's agent when it starts. The run counts it till then,
            // and one that never started has nothing to end.
            let unnamed = agent.agent_id.is_none()
                && matches!(key, AgentKey::Index(_))
                && matches!(
                    agent.state,
                    WorkflowAgentState::Queued
                        | WorkflowAgentState::Stopped
                        | WorkflowAgentState::Interrupted
                );
            if !unnamed || workflow.announced.contains_key(&id) {
                members.push((id, key, agent));
            }
        }
        let current: BTreeSet<&str> = members.iter().map(|(id, ..)| id.as_str()).collect();
        for (id, old) in &mut workflow.announced {
            let open = matches!(
                old.status,
                TurnItemStatus::Running | TurnItemStatus::Pending
            );
            if !open || current.contains(id.as_str()) {
                continue;
            }
            // A retry runs as another agent; otherwise the member goes on under its agent's id.
            let retried = workflow
                .progress
                .agents
                .get(&old.member)
                .is_some_and(|agent| agent.attempt.unwrap_or(1) > old.attempt);
            old.status = if retried {
                TurnItemStatus::Failed
            } else {
                TurnItemStatus::Cancelled
            };
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: workflow.turn_id.clone(),
                subagent_id: id.clone(),
                status: old.status.clone(),
                title: None,
                progress: None,
                detail: None,
            });
        }
        for (id, key, agent) in members {
            let status = agent.state.status();
            let progress = agent.summary().map(scrub);
            let before = workflow.announced.get(&id);
            let detail = workflow.agent_detail(agent);
            if before.is_some_and(|old| {
                old.status == status && old.progress == progress && old.detail == detail
            }) {
                continue;
            }
            let known = before.and_then(|old| old.transcript_path.clone());
            let transcript_path = known.or_else(|| {
                let dir = workflow.launch.transcript_dir.as_deref()?;
                transcript_path(dir, agent.agent_id.as_deref()?)
            });
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: workflow.turn_id.clone(),
                subagent_id: id.clone(),
                status: status.clone(),
                title: before.is_none().then(|| scrub(agent.label.clone())),
                progress: progress.clone(),
                detail: Some(Box::new(SubagentUpdateDetail {
                    transcript_path: transcript_path.clone(),
                    ..detail.clone()
                })),
            });
            let told = Announced {
                member: key.clone(),
                attempt: agent.attempt.unwrap_or(1),
                status,
                progress,
                detail,
                transcript_path,
            };
            workflow.announced.insert(id, told);
        }
        let progress = match &workflow.end {
            Some(end) => end.reason.clone().or_else(|| workflow.progress.summary()),
            None => workflow.progress.summary(),
        };
        let now = (
            workflow.status(),
            progress.map(scrub),
            workflow.run_detail(),
        );
        if workflow.sent.as_ref() == Some(&now) {
            return;
        }
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: workflow.turn_id.clone(),
            subagent_id: workflow.subagent_id.clone(),
            status: now.0.clone(),
            title: (workflow.sent.is_none())
                .then(|| workflow.launch.name.clone().map(scrub))
                .flatten(),
            progress: now.1.clone(),
            detail: Some(Box::new(now.2.clone())),
        });
        workflow.sent = Some(now);
    }

    /// Every run of this session, live ones first, with its members and resume handles.
    pub(super) fn workflow_snapshots(&self) -> Vec<WorkflowSnapshot> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        // Every text was redacted as it arrived ([Self::scrub_workflow_frame]).
        state
            .active_workflows
            .values()
            .chain(state.finished_workflows.iter().rev())
            .map(|w| WorkflowSnapshot {
                task_id: w.task_id.clone(),
                subagent_id: w.subagent_id.clone(),
                parent_task_id: w.parent_task_id.clone(),
                name: w.launch.name.clone(),
                run_id: w.launch.run_id.clone(),
                script_path: w.launch.script_path.clone(),
                status: w.status(),
                end_reason: w.end.as_ref().and_then(|e| e.reason.clone()),
                stopped_by_user: w.stopped_by_user,
                usage_limit_wait: w.progress.usage_limit_wait,
                tokens: w.progress.tokens,
                tool_calls: w.progress.tool_calls,
                duration_ms: w.progress.duration_ms,
                phases: w.progress.phase_counts(),
                agent_total: w.progress.agents.len(),
                agents: w.progress.listed_agents(MAX_LISTED_AGENTS),
            })
            .collect()
    }
}
