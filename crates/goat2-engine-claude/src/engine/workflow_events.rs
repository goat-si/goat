//! What the host sees of a workflow run: updates for the run and each of its agents, the finished
//! item, and the snapshot of every run.

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;

use super::workflow_model::{
    WorkflowAgent, WorkflowAgentState, WorkflowSnapshot, name, scrub_texts,
};
use super::workflow_progress::AgentKey;
use super::workflow_transcript::transcript_path;
use super::*;
use goat2_engine_api::SubagentUpdateDetail;

const MAX_LISTED_AGENTS: usize = 200;

/// Two-lane 128-bit digest of a `SubagentUpdate` payload (status, progress, and detail) used to
/// suppress duplicate emissions without cloning `SubagentUpdateDetail` / `WorkflowRunSnapshot`
/// trees back into session state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UpdateFingerprint(u64, u64);

/// Whether a run update has been emitted, and its digest when available (`Unknown` still marks
/// the run as announced so `subagent_id` and `title` stay fixed, without suppressing future emits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SentRun {
    Fingerprinted(UpdateFingerprint),
    Unknown,
}

struct DualHasher {
    primary: DefaultHasher,
    secondary: DefaultHasher,
}

impl DualHasher {
    fn new() -> Self {
        let mut primary = DefaultHasher::new();
        let mut secondary = DefaultHasher::new();
        0x517c_c1b7_2722_0a95u64.hash(&mut primary);
        0x9e37_79b9_7f4a_7c15u64.hash(&mut secondary);
        Self { primary, secondary }
    }

    fn write_tag(&mut self, tag: u8) {
        tag.hash(&mut self.primary);
        (tag ^ 0xA5).hash(&mut self.secondary);
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        bytes.len().hash(&mut self.primary);
        self.primary.write(bytes);
        bytes.len().hash(&mut self.secondary);
        for &byte in bytes {
            self.secondary.write_u8(byte ^ 0xA5);
        }
    }

    fn write_opt_str(&mut self, value: Option<&str>) {
        match value {
            Some(text) => {
                self.write_tag(1);
                self.write_bytes(text.as_bytes());
            }
            None => self.write_tag(0),
        }
    }

    fn write_opt_u64(&mut self, value: Option<u64>) {
        value.hash(&mut self.primary);
        value
            .map(|v| v ^ 0xA5A5_A5A5_A5A5_A5A5)
            .hash(&mut self.secondary);
    }

    fn write_opt_u32(&mut self, value: Option<u32>) {
        value.hash(&mut self.primary);
        value.map(|v| v ^ 0xA5A5_A5A5).hash(&mut self.secondary);
    }

    fn finish(self) -> UpdateFingerprint {
        UpdateFingerprint(self.primary.finish(), self.secondary.finish())
    }
}

impl io::Write for DualHasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.primary.write(buf);
        for &byte in buf {
            self.secondary.write_u8(byte ^ 0xA5);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn update_fingerprint(
    status: Option<&TurnItemStatus>,
    progress: Option<&str>,
    detail: &SubagentUpdateDetail,
) -> Option<UpdateFingerprint> {
    let mut hasher = DualHasher::new();
    hasher.write_opt_str(status.map(TurnItemStatus::as_str));
    hasher.write_opt_str(progress);
    let SubagentUpdateDetail {
        parent_task_id,
        workflow,
        last_tool_name,
        last_tool_summary,
        tokens,
        tool_calls,
        duration_ms,
        transcript_path: _,
    } = detail;
    hasher.write_opt_str(parent_task_id.as_deref());
    match workflow {
        Some(snapshot) => {
            hasher.write_tag(1);
            serde_json::to_writer(&mut hasher, snapshot).ok()?;
        }
        None => hasher.write_tag(0),
    }
    hasher.write_opt_str(last_tool_name.as_deref());
    hasher.write_opt_str(last_tool_summary.as_deref());
    hasher.write_opt_u64(*tokens);
    hasher.write_opt_u32(*tool_calls);
    hasher.write_opt_u64(*duration_ms);
    Some(hasher.finish())
}

/// What the host last heard under one member's id.
#[derive(Debug, Clone)]
pub(super) struct Announced {
    pub(super) member: AgentKey,
    attempt: u64,
    state: WorkflowAgentState,
    fingerprint: Option<UpdateFingerprint>,
    /// Looked up until it is found.
    transcript_path: Option<String>,
}

/// The id the host knows a member by: its own agent, else (until Claude names one) its place in the
/// script and its attempt.
fn public_id<'a>(workflow: &str, key: &'a AgentKey, agent: &'a WorkflowAgent) -> Cow<'a, str> {
    match (&agent.agent_id, key) {
        (Some(id), _) | (None, AgentKey::Task(id)) => Cow::Borrowed(id.as_str()),
        (None, AgentKey::Index(index)) => Cow::Owned(format!(
            "{workflow}:agent:{index}:{}",
            agent.attempt.unwrap_or(1)
        )),
    }
}

impl Inner {
    fn emit_subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: String,
        status: TurnItemStatus,
        title: Option<String>,
        progress: Option<String>,
        detail: Option<Box<SubagentUpdateDetail>>,
    ) {
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: turn_id.map(str::to_owned),
            subagent_id,
            status,
            title,
            progress,
            detail,
        });
    }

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
                    name(Some(&Value::String(scrub(given))))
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
            (workflow.turn_id.as_deref(), workflow.tool_use_id.as_deref())
        else {
            return;
        };
        let Some(call) = workflow.call.take() else {
            return;
        };
        let mut result: Vec<Cow<'_, str>> = Vec::new();
        if let Some(end) = &workflow.end {
            result.extend(end.reason.as_deref().map(Cow::Borrowed));
            result.extend(end.summary.as_deref().map(Cow::Borrowed));
            if end.status == TurnItemStatus::Interrupted
                && let Some(run) = &workflow.launch.run_id
            {
                result.push(Cow::Owned(format!("Workflow run {run} can be resumed.")));
            }
        }
        let body = self.workflow_body(
            &workflow.subagent_id,
            &call.input,
            Some(workflow),
            (!result.is_empty()).then(|| result.join("\n")),
        );
        let status = workflow.status();
        let mut item = self.item(state, turn_id, tool_id, Some(tool_id), status, body);
        call.keep_start(&mut item);
        self.complete(state, turn_id, item, Some(tool_id));
    }

    /// Tells the host what changed: each member under its own id, then the run. Every id told as
    /// open is told as ended, also one its member no longer goes by.
    pub(super) fn publish_workflow(&self, workflow: &mut LiveWorkflow) {
        let scrub = |text: &str| self.tool_redaction.scrub_output_text(text);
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
            if !unnamed || workflow.announced.contains_key(id.as_ref()) {
                members.push((id, key, agent));
            }
        }
        let current: BTreeSet<&str> = members.iter().map(|(id, ..)| id.as_ref()).collect();
        for (id, old) in &mut workflow.announced {
            let open = matches!(
                old.state,
                WorkflowAgentState::Running | WorkflowAgentState::Queued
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
            old.state = if retried {
                WorkflowAgentState::Failed
            } else {
                WorkflowAgentState::Stopped
            };
            self.emit_subagent_update(
                workflow.turn_id.as_deref(),
                id.clone(),
                old.state.status(),
                None,
                None,
                None,
            );
        }
        for (id, key, agent) in members {
            let status = agent.state.status();
            let progress = agent.summary().map(|text| scrub(&text));
            let mut detail = workflow.agent_detail(agent);
            let fingerprint = update_fingerprint(None, progress.as_deref(), &detail);
            let resolve_transcript = || {
                workflow
                    .launch
                    .transcript_dir
                    .as_deref()
                    .zip(agent.agent_id.as_deref())
                    .and_then(|(dir, agent_id)| transcript_path(dir, agent_id))
            };
            let title = if let Some(old) = workflow.announced.get_mut(id.as_ref()) {
                if old.state == agent.state
                    && fingerprint.is_some()
                    && old.fingerprint == fingerprint
                {
                    continue;
                }
                if old.transcript_path.is_none() {
                    old.transcript_path = resolve_transcript();
                }
                detail.transcript_path = old.transcript_path.clone();
                if old.member != *key {
                    old.member = key.clone();
                }
                old.attempt = agent.attempt.unwrap_or(1);
                old.state = agent.state;
                old.fingerprint = fingerprint;
                None
            } else {
                let transcript = resolve_transcript();
                detail.transcript_path = transcript.clone();
                workflow.announced.insert(
                    id.as_ref().to_owned(),
                    Announced {
                        member: key.clone(),
                        attempt: agent.attempt.unwrap_or(1),
                        state: agent.state,
                        fingerprint,
                        transcript_path: transcript,
                    },
                );
                Some(scrub(&agent.label))
            };
            self.emit_subagent_update(
                workflow.turn_id.as_deref(),
                id.into_owned(),
                status,
                title,
                progress,
                Some(Box::new(detail)),
            );
        }

        let status = workflow.status();
        let progress = workflow
            .end
            .as_ref()
            .and_then(|end| end.reason.as_deref())
            .map(scrub)
            .or_else(|| workflow.progress.summary().map(|text| scrub(&text)));
        let detail = workflow.run_detail();
        let fingerprint = update_fingerprint(Some(&status), progress.as_deref(), &detail);
        if let Some(fp) = fingerprint
            && workflow.sent == Some(SentRun::Fingerprinted(fp))
        {
            return;
        }
        let title = workflow
            .sent
            .is_none()
            .then(|| workflow.launch.name.as_deref().map(scrub))
            .flatten();
        workflow.sent = Some(fingerprint.map_or(SentRun::Unknown, SentRun::Fingerprinted));
        self.emit_subagent_update(
            workflow.turn_id.as_deref(),
            workflow.subagent_id.clone(),
            status,
            title,
            progress,
            Some(Box::new(detail)),
        );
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
