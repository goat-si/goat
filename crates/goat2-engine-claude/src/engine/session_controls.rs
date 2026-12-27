//! What GOAT asks a live Claude session outside its turns: background work, task stop and output,
//! file rewind, context usage and telemetry.

use super::*;

/// The end of a background command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutput {
    pub output: String,
    pub total_bytes: Option<u64>,
    /// `output` holds only the end of a longer output.
    pub truncated: bool,
}

impl ClaudeSession {
    /// Prompt-cache miss telemetry records observed in this Claude session (bounded ring buffer,
    /// deduplicated by non-empty `message_id`).
    pub fn cache_miss_telemetry(&self) -> Vec<crate::usage::CacheMissTelemetry> {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        state.cache_misses.iter().cloned().collect()
    }

    /// Whether this live Claude process still has background commands, async subagents, live
    /// subagent tasks, workflow runs, or a held (or awaited) wake turn running inside it.
    pub fn has_pending_background_work(&self) -> bool {
        self.inner.has_pending_background_work()
    }

    /// Claude's background commands and subagents are bound to the CLI process lifetime and die
    /// when the process exits (`#49438` parity).
    pub fn background_tasks_end_with_process(&self) -> bool {
        true
    }

    /// `#49438` parity: idle cleanup must keep a Claude session pinned while process-bound
    /// background work is still running, even past the 4-hour `max_idle_pin` cap, because closing
    /// the process would kill work that ends with it.
    pub fn should_defer_idle_cleanup(
        &self,
        idle_pin_elapsed: Duration,
        max_idle_pin: Duration,
    ) -> bool {
        if !self.has_pending_background_work() {
            return false;
        }
        self.background_tasks_end_with_process() || idle_pin_elapsed < max_idle_pin
    }

    /// Non-chat `control_request` (`stop_task`, public Claude `2.1.337` / SDK `0.3.337`):
    /// stops a running background task without injecting a chat message. `task_id` is Claude's
    /// task id or the id GOAT shows the task under. A workflow stopped here ends as stopped by the
    /// user: its members' failures from before the stop stay failures, and the process is not kept
    /// for a summary turn.
    pub async fn stop_task(&self, task_id: &str) -> Result<Value, EngineError> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return Err(EngineError::Unavailable("task_id must not be empty".into()));
        }
        let task_id = self.inner.note_user_stop(task_id)?;
        let answer = self
            .inner
            .control(
                protocol::stop_task_request(&task_id),
                self.inner.options.control_timeout,
            )
            .await;
        match answer {
            Ok(response) => Ok(self.inner.redact_control_response(response)),
            Err(error) => {
                // Claude refused, so nothing was stopped. Without an answer it may still stop.
                if !error.starts_with("Control request timeout") {
                    self.inner.forget_user_stop(&task_id);
                }
                Err(EngineError::Transport(error))
            }
        }
    }

    /// Non-chat `control_request` (`get_task_output`): the end of a background command's output
    /// (Claude keeps the last 8 KiB), redacted. Claude refuses it for an agent or a workflow. `task_id`
    /// is Claude's task id or the id GOAT shows the task under.
    pub async fn get_task_output(&self, task_id: &str) -> Result<TaskOutput, EngineError> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return Err(EngineError::Unavailable("task_id must not be empty".into()));
        }
        let task_id = match self.inner.state.lock() {
            Ok(state) => state.claude_task_id(task_id),
            Err(_) => return Err(EngineError::Transport("state poisoned".into())),
        };
        let task_id = task_id.as_str();
        let response = match self
            .inner
            .control(
                protocol::get_task_output_request(task_id),
                self.inner.options.control_timeout,
            )
            .await
        {
            Ok(response) => response,
            Err(error) if is_unsupported_control_error(&error) => {
                return Err(EngineError::Unsupported(error));
            }
            Err(error) => return Err(EngineError::Transport(error)),
        };
        if protocol::str_field(&response, "task_id").is_some_and(|answered| answered != task_id) {
            return Err(EngineError::Transport(
                "Claude answered for another task".into(),
            ));
        }
        let Some(output) = response.get("output").and_then(Value::as_str) else {
            return Err(EngineError::Transport(
                "Claude answered without the task's output".into(),
            ));
        };
        let scrubbed = self.inner.tool_redaction.scrub_output_text(output);
        Ok(TaskOutput {
            output: self.inner.redact_secrets(&scrubbed),
            total_bytes: response.get("total_bytes").and_then(Value::as_u64),
            truncated: response.get("truncated").and_then(Value::as_bool) == Some(true),
        })
    }

    /// The workflow runs of this session, live ones first, then the last ended ones.
    pub fn workflows(&self) -> Vec<WorkflowSnapshot> {
        self.inner.workflow_snapshots()
    }

    /// What the running CLI said about itself in its newest `system:init`.
    pub fn cli_facts(&self) -> ClaudeCliFacts {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        state.cli_facts.clone()
    }

    /// Non-chat `control_request` (`rewind_files`, public Claude `2.1.337` / SDK `0.3.337`):
    /// rewinds workspace files to the checkpoint at `user_message_id` (optionally `dry_run`).
    ///
    /// Claude's rewind leaves its own auto-memory files alone (they live outside the workspace), so
    /// the auto-memory writes of the rewound turns (the one `user_message_id` started and every
    /// later one) are undone here once Claude accepted the rewind ([crate::auto_memory]); with
    /// `dry_run` they are only counted. The answer carries the counts as `goatAutoMemory` when the
    /// session traced that turn.
    pub async fn rewind_files(
        &self,
        user_message_id: &str,
        dry_run: Option<bool>,
    ) -> Result<Value, EngineError> {
        let user_message_id = user_message_id.trim();
        if user_message_id.is_empty() {
            return Err(EngineError::Unavailable(
                "user_message_id must not be empty".into(),
            ));
        }
        let response = self
            .inner
            .control(
                protocol::rewind_files_request(user_message_id, dry_run),
                self.inner.options.control_timeout,
            )
            .await
            .map_err(EngineError::Transport)?;
        let mut response = self.inner.redact_control_response(response);
        // Memory changes only once Claude said it rewound; anything else is a count.
        let rewound = dry_run != Some(true)
            && response.get("canRewind").and_then(Value::as_bool) == Some(true);
        let plan = self
            .inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.auto_memory.plan(user_message_id));
        if let Some((dir, files)) = plan {
            let settled = tokio::task::spawn_blocking(move || {
                crate::auto_memory::apply(&dir, &files, !rewound)
            })
            .await;
            let (summary, settled) = settled.unwrap_or_default();
            // Settled files are forgotten; a kept one (changed since, or a write failed) stays, so
            // a later rewind tries it again.
            if rewound && let Ok(mut state) = self.inner.state.lock() {
                state
                    .auto_memory
                    .forget_settled_from(user_message_id, &settled);
            }
            if let Some(object) = response.as_object_mut() {
                object.insert("goatAutoMemory".into(), summary.to_json(!rewound));
            }
        }
        Ok(response)
    }

    /// Non-chat `control_request` (`get_context_usage`, public Claude `2.1.337` / SDK `0.3.337`):
    /// queries the CLI's current context-window breakdown (`summary` or `full`).
    pub async fn get_context_usage(
        &self,
        detail: Option<protocol::ContextUsageDetail>,
    ) -> Result<Value, EngineError> {
        let response = self
            .inner
            .control(
                protocol::get_context_usage_request(detail),
                self.inner.options.control_timeout,
            )
            .await
            .map_err(EngineError::Transport)?;
        Ok(self.inner.redact_control_response(response))
    }

    /// Non-chat `control_request` (`set_proactivity_level`): defensively gated undocumented /
    /// internal Claude `2.1.337` CLI extension (absent from published
    /// `@anthropic-ai/claude-agent-sdk@0.3.337`). Unsupported CLI rejections map cleanly to
    /// [EngineError::Unsupported] without tearing down the live session.
    pub async fn set_proactivity_level(
        &self,
        level: &str,
        offer_bypass: Option<bool>,
    ) -> Result<Value, EngineError> {
        let level = level.trim();
        if level.is_empty() {
            return Err(EngineError::Unavailable(
                "proactivity level must not be empty".into(),
            ));
        }
        let _gate = self.inner.stop_gate.lock().await;
        match self
            .inner
            .control(
                protocol::set_proactivity_level_request(level, offer_bypass),
                self.inner.options.control_timeout,
            )
            .await
        {
            Ok(response) => Ok(self.inner.redact_control_response(response)),
            Err(error) if is_unsupported_control_error(&error) => {
                Err(EngineError::Unsupported(error))
            }
            Err(error) => {
                self.inner.abandon_if_unconfirmed(&error).await;
                Err(EngineError::Transport(error))
            }
        }
    }
}

pub(super) fn is_unsupported_control_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unsupported control request subtype")
        || lower.contains("unknown control request subtype")
        || lower.contains("unknown subtype")
        || lower.contains("not supported")
        || lower.contains("unrecognized")
}
