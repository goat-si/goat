//! System frames, background commands, tasks, subagent traces and stream events.

use super::*;

impl Inner {
    pub(super) fn on_system(&self, state: &mut State, message: &Value) {
        let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
        // A new CLI turn after a held or absorbed result is the queued steer running (v1 keeps the
        // steered turn open across Claude's own result, ClaudeSteerLifecycle.ts). Which steer runs
        // is told by its own `started` or echo (v1 markSteersAccepted).
        if subtype == "init"
            && let Some(turn) = state.turn.as_mut()
            && turn.absorbed_result
        {
            turn.absorbed_result = false;
            turn.held_result = None;
        }
        // Every init names Claude's auto-memory folder (`memory_paths.auto`).
        if subtype == "init" {
            state.auto_memory.on_init(message);
        }
        if self.on_workflow_system(state, subtype, message) {
            return;
        }
        self.track_background_commands(state, subtype, message);
        match subtype {
            "task_started" | "task_progress" | "task_updated" | "task_notification" => {
                self.on_task(state, subtype, message)
            }
            "status" if compaction_taxonomy::is_status_compaction_frame(message) => {
                self.on_compaction_system(state, subtype, message);
            }
            "compact_boundary"
            | "compaction_failed"
            | "auto_compaction_failed"
            | "auto_compact_failed" => {
                self.on_compaction_system(state, subtype, message);
            }
            // Claude retries the API for the running turn (v1 ClaudeAdapterV2.ts:7119): the host
            // shows the wait and gives up when its budget runs out.
            "api_retry" => {
                let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
                    return;
                };
                self.report_turn_started(state);
                let (mut failure, retry) = api_retry(message);
                let is_billing = failure.code.as_deref() == Some("billing_error")
                    && failure.retryable == Some(false);
                if is_billing && let Some(turn) = state.turn.as_mut() {
                    turn.billing_failure = true;
                    turn.billing_spend_limit |= results::has_enforced_spend_limit(message);
                }
                let is_usage_limit = !is_billing
                    && failure.class == goat2_contracts::ProviderFailureClass::UsageLimit;
                let stated_reset = failure.reset_at.clone().flatten();
                let already_reported = state.turn.as_ref().is_some_and(|t| t.usage_limit_emitted);
                let reset_at = if is_usage_limit {
                    let resolved = failure
                        .reset_at
                        .clone()
                        .flatten()
                        .or_else(|| {
                            state
                                .turn
                                .as_ref()
                                .and_then(|t| t.usage_limit_reset_at.clone())
                        })
                        .or_else(|| self.cached_usage_limit_reset_at());
                    if failure.reset_at.is_none() && resolved.is_some() {
                        failure.reset_at = Some(resolved.clone());
                    }
                    if let Some(turn) = state.turn.as_mut() {
                        turn.usage_limit = true;
                        if turn.usage_limit_reset_at.is_none() {
                            turn.usage_limit_reset_at = resolved.clone();
                        }
                        turn.usage_limit_emitted = true;
                    }
                    resolved
                } else {
                    None
                };
                let usage_msg = is_usage_limit.then(|| failure.message.clone());
                self.emit(EngineEvent::ProviderRetry {
                    turn_id: turn_id.clone(),
                    failure,
                    retry,
                });
                if is_usage_limit && !already_reported {
                    // Claude is still trying: a short pause unless a limit of the account is used up.
                    let signal = goat2_engine_api::AccountSignal::of(
                        goat2_engine_api::AccountErrorCode::RateLimit,
                    )
                    .with_reset_at(stated_reset.as_deref());
                    self.emit(EngineEvent::AccountSignal {
                        signal: self.with_account_window(signal),
                    });
                }
                if let Some(message) = usage_msg {
                    self.emit(EngineEvent::UsageLimited {
                        turn_id: Some(turn_id),
                        message,
                        reset_at,
                    });
                }
            }
            _ => {}
        }
    }

    fn on_compaction_system(&self, state: &mut State, subtype: &str, message: &Value) {
        let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        // Its usage and item belong to the active turn: announce the turn first.
        self.report_turn_started(state);
        let id = protocol::str_field(message, "uuid").unwrap_or_else(util::uuid);
        let metadata = message
            .get("compact_metadata")
            .or_else(|| message.get("compact_result"));
        let before = metadata
            .and_then(|m| m.get("pre_tokens"))
            .and_then(Value::as_u64);
        let after = metadata
            .and_then(|m| m.get("post_tokens"))
            .and_then(Value::as_u64);
        if compaction_taxonomy::is_compaction_system_failure(subtype, message) {
            if let Some(turn) = state.turn.as_mut() {
                turn.compaction_failed = true;
            }
            let summary = compaction_taxonomy::compaction_system_error(message);
            let item = self.item(
                state,
                &turn_id,
                &id,
                Some(&id),
                TurnItemStatus::Failed,
                TurnItemBody::Compaction {
                    driver: Some(DRIVER.to_string()),
                    summary,
                    before_token_count: before,
                    after_token_count: after,
                },
            );
            self.complete(state, &turn_id, item, Some(&id));
            return;
        }
        // `SDKStatusMessage` (`subtype == "status"`) with `compact_result: "success"` clears any
        // prior failure flag without emitting a duplicate compaction item or clobbering token
        // usage; `compact_boundary` owns the completed compaction item and occupancy reset.
        if subtype == "status" {
            if let Some(turn) = state.turn.as_mut() {
                turn.compaction_failed = false;
            }
            return;
        }
        // A successful compaction clears any prior compaction failure flag and immediately
        // invalidates stale pre-`/compact` token occupancy even when `post_tokens` is absent.
        if let Some(turn) = state.turn.as_mut() {
            turn.compaction_failed = false;
            if let Some((_, usage)) = turn.stream_usage.as_mut() {
                *usage = None;
            }
            turn.last_usage = None;
            turn.cache_miss_cause = None;
        }
        if let Some(after) = after.filter(|tokens| *tokens > 0) {
            self.emit_usage(state, UsageSample::Count(after), None);
        } else {
            self.emit_usage(state, UsageSample::Count(0), None);
            if let Some(turn) = state.turn.as_mut() {
                turn.last_usage = None;
            }
        }
        let item = self.item(
            state,
            &turn_id,
            &id,
            Some(&id),
            TurnItemStatus::Completed,
            TurnItemBody::Compaction {
                driver: Some(DRIVER.to_string()),
                summary: None,
                before_token_count: before,
                after_token_count: after,
            },
        );
        self.complete(state, &turn_id, item, Some(&id));
    }

    /// v1 applyBackgroundTaskRosterMessage (ClaudeAdapterV2.ts:6350-6440) for the opaque kind
    /// (`local_bash`, ClaudeBackgroundTasks.ts:6-13): a started task joins the roster unless it is
    /// explicitly foreground, a notification removes it, `background_tasks_changed` replaces it.
    pub(super) fn track_background_commands(
        &self,
        state: &mut State,
        subtype: &str,
        message: &Value,
    ) {
        let is_command =
            |value: &Value| value.get("task_type").and_then(Value::as_str) == Some("local_bash");
        // Subagent liveness: local_agent tasks from task_started until a terminal update.
        let task_id = protocol::str_field(message, "task_id");
        if let Some(task_id) = &task_id {
            let terminal_update = subtype == "task_updated"
                && matches!(
                    message
                        .get("patch")
                        .and_then(|p| p.get("status"))
                        .and_then(Value::as_str),
                    Some("completed" | "failed" | "killed" | "cancelled" | "deleted")
                );
            match subtype {
                "task_started"
                    if message.get("task_type").and_then(Value::as_str) == Some("local_agent")
                        && !state.finished_subagent_tasks.contains(task_id) =>
                {
                    state.live_subagent_tasks.insert(task_id.clone());
                    if state.starts_in_background(message) {
                        state.background_agent_tasks.insert(task_id.clone());
                    }
                }
                "task_started" if ScheduledTasks::is_scheduled(message) => {
                    state.scheduled_tasks.insert(task_id.clone(), message);
                }
                "task_notification" => {
                    state.user_stopped_tasks.remove(task_id);
                    state.live_subagent_tasks.remove(task_id);
                    state.background_agent_tasks.remove(task_id);
                    state.finished_subagent_tasks.insert(task_id.clone());
                    state.scheduled_tasks.remove(task_id);
                }
                _ if terminal_update => {
                    state.live_subagent_tasks.remove(task_id);
                    state.background_agent_tasks.remove(task_id);
                    state.finished_subagent_tasks.insert(task_id.clone());
                    state.scheduled_tasks.remove(task_id);
                }
                "task_updated" if state.live_subagent_tasks.contains(task_id) => {
                    let moved = message.get("patch").and_then(|p| p.get("is_backgrounded"));
                    match moved.and_then(Value::as_bool) {
                        Some(true) => {
                            state.background_agent_tasks.insert(task_id.clone());
                        }
                        Some(false) => {
                            state.background_agent_tasks.remove(task_id);
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        match subtype {
            "task_started" if is_command(message) => {
                if message.get("is_backgrounded").and_then(Value::as_bool) == Some(false) {
                    return;
                }
                if let Some(task_id) = protocol::str_field(message, "task_id")
                    && !state.claim_workflow_command(&task_id, message)
                {
                    state.background_commands.insert(task_id);
                }
            }
            "task_notification" => {
                if let Some(task_id) = protocol::str_field(message, "task_id") {
                    state.background_commands.remove(&task_id);
                    state.workflow_commands.remove(&task_id);
                }
            }
            "task_updated" => {
                if let Some(task_id) = protocol::str_field(message, "task_id") {
                    let patch = message.get("patch");
                    let terminal = matches!(
                        patch.and_then(|p| p.get("status")).and_then(Value::as_str),
                        Some("completed" | "failed" | "killed" | "cancelled" | "deleted")
                    );
                    let backgrounded = patch
                        .and_then(|p| p.get("is_backgrounded"))
                        .and_then(Value::as_bool);
                    if terminal || backgrounded == Some(false) {
                        state.background_commands.remove(&task_id);
                        state.workflow_commands.remove(&task_id);
                    } else if backgrounded == Some(true)
                        && is_command(message)
                        && !state.claim_workflow_command(&task_id, message)
                    {
                        state.background_commands.insert(task_id);
                    }
                }
            }
            "background_tasks_changed" => {
                let Some(tasks) = message.get("tasks").and_then(Value::as_array) else {
                    return;
                };
                let commands: Vec<(String, &Value)> = tasks
                    .iter()
                    .filter(|task| is_command(task))
                    .filter_map(|task| Some((protocol::str_field(task, "task_id")?, task)))
                    .filter(|(id, _)| !id.is_empty())
                    .collect();
                state
                    .workflow_commands
                    .retain(|id, _| commands.iter().any(|(live, _)| live == id));
                state.background_commands = commands
                    .into_iter()
                    .filter(|(id, task)| !state.claim_workflow_command(id, task))
                    .map(|(id, _)| id)
                    .collect();
                state.scheduled_tasks.replace(tasks.iter());
            }
            _ => {}
        }
    }

    /// Claude `task_*` frames for subagents (v1 `ClaudeAdapterV2.ts` task lifecycle; R32-R33).
    pub(super) fn on_task(&self, state: &mut State, subtype: &str, message: &Value) {
        let Some(task_id) = protocol::str_field(message, "task_id") else {
            return;
        };
        let tool_use_id = protocol::str_field(message, "tool_use_id")
            .or_else(|| state.tasks.get(&task_id).cloned());
        let Some(tool_use_id) = tool_use_id else {
            return;
        };
        // Only Agent-tool tasks are subagents; shell and monitor tasks are not (v1
        // `isClaudeOpaqueBackgroundTaskType`).
        let is_subagent = state
            .turn
            .as_ref()
            .and_then(|turn| turn.tools.get(&tool_use_id))
            .map(|tool| items::is_subagent_tool(&tool.name))
            .unwrap_or(false)
            || state.async_subagents.contains_key(&tool_use_id)
            || state.tasks.contains_key(&task_id);
        if !is_subagent {
            return;
        }
        state.tasks.insert(task_id.clone(), tool_use_id.clone());
        // A background subagent belongs to the turn that started it, even when another turn (or
        // none) is active now.
        let turn_id = state
            .async_subagents
            .get(&tool_use_id)
            .map(|subagent| subagent.turn_id.clone())
            .or_else(|| state.turn.as_ref().map(|turn| turn.id.clone()));
        let description = protocol::str_field(message, "description");
        let status = match subtype {
            "task_notification" => match message.get("status").and_then(Value::as_str) {
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                _ => TurnItemStatus::Cancelled,
            },
            "task_updated" => match message
                .get("patch")
                .and_then(|p| p.get("status"))
                .and_then(Value::as_str)
            {
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                Some("killed") => TurnItemStatus::Cancelled,
                Some("pending") => TurnItemStatus::Pending,
                _ => TurnItemStatus::Running,
            },
            _ => TurnItemStatus::Running,
        };
        let progress = match subtype {
            "task_notification" => protocol::str_field(message, "summary"),
            "task_progress" => description.clone(),
            _ => None,
        };
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: turn_id.clone(),
            subagent_id: tool_use_id.clone(),
            status: status.clone(),
            title: if subtype == "task_started" {
                description
            } else {
                None
            },
            progress: progress.clone(),
            detail: self.task_detail(state, message),
        });
        if subtype == "task_notification"
            && let Some(subagent) = state.async_subagents.remove(&tool_use_id)
        {
            if state.turn.is_none()
                && let Some(status) = workflow_contract::answered_end(&status)
            {
                state.note_wake_trigger(goat2_contracts::ContinuationTrigger {
                    task_id: tool_use_id.clone(),
                    workflow_name: None,
                    status,
                    completed_agents: None,
                    failed_agents: None,
                    duration_ms: workflow_contract::usage_of(message).duration_ms,
                });
            }
            let turn_id = subagent.turn_id;
            let body = self.subagent_body(state, &tool_use_id, &subagent.call, progress);
            let mut item = self.item(
                state,
                &turn_id,
                &tool_use_id,
                Some(&tool_use_id),
                status,
                body,
            );
            subagent.call.keep_start(&mut item);
            self.complete(state, &turn_id, item, Some(&tool_use_id));
        }
    }

    pub(super) fn ensure_subagent_trace<'a>(
        state: &'a mut State,
        tool_use_id: &str,
        model: Option<String>,
        prompt: Option<&str>,
    ) -> &'a mut SubagentTrace {
        if !state.subagent_traces.contains_key(tool_use_id)
            && state.subagent_traces.len() >= MAX_SUBAGENT_TRACES
            && let Some(oldest) = state
                .subagent_traces
                .iter()
                .min_by_key(|(_, trace)| trace.started_ms)
                .map(|(id, _)| id.clone())
        {
            state.subagent_traces.remove(&oldest);
        }
        let trace = state
            .subagent_traces
            .entry(tool_use_id.to_owned())
            .or_insert_with(|| SubagentTrace::new(util::now_ms(), model.clone(), prompt));
        if trace.model.is_none() && model.is_some() {
            trace.model = model;
        }
        trace
    }

    pub(super) fn on_subagent_assistant(
        &self,
        state: &mut State,
        parent_id: &str,
        message: &Value,
    ) {
        let msg = message.get("message");
        let model = msg
            .and_then(|m| m.get("model"))
            .and_then(Value::as_str)
            .and_then(|m| sanitize_subagent_name(m, 200));
        let mut texts = Vec::new();
        let mut tools = Vec::new();
        let mut memory_writes = Vec::new();
        if let Some(blocks) = msg.and_then(|m| m.get("content")).and_then(Value::as_array) {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = block
                            .get("text")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            texts.push(t.to_owned());
                        }
                    }
                    Some("tool_use") => {
                        if let (Some(id), Some("Write" | "Edit" | "MultiEdit" | "NotebookEdit")) = (
                            block.get("id").and_then(Value::as_str),
                            block.get("name").and_then(Value::as_str),
                        ) && let Some(file) = block
                            .get("input")
                            .and_then(|input| {
                                input
                                    .get("file_path")
                                    .or_else(|| input.get("notebook_path"))
                            })
                            .and_then(Value::as_str)
                        {
                            memory_writes.push((id.to_owned(), file.to_owned()));
                        }
                        if let Some(name) = block
                            .get("name")
                            .and_then(Value::as_str)
                            .and_then(|n| sanitize_subagent_name(n, 200))
                        {
                            tools.push(name);
                        }
                    }
                    _ => {}
                }
            }
        }
        // A subagent's memory writes are answered later, often without a structured result.
        for (id, file) in memory_writes {
            state.auto_memory.note_pending(&id, &file);
        }
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(state, parent_id, model.clone(), None);
        if let Some(m) = &model {
            trace.model = Some(m.clone());
        }
        let joined = texts.join("\n");
        if joined.is_empty() && tools.is_empty() {
            trace.last_ms = trace.last_ms.max(now);
            return;
        }
        let text = (!joined.is_empty()).then(|| {
            let (bounded, cut) = cut_subagent_step_text(&joined);
            if cut {
                trace.truncated = true;
            }
            bounded
        });
        let step_model = trace.model.clone();
        trace.push_step(SubagentTraceStep {
            kind: goat2_contracts::SubagentStepKind::Model,
            at_ms: now,
            model: step_model,
            text,
            tools,
            error: false,
        });
    }

    pub(super) fn on_subagent_user(&self, state: &mut State, parent_id: &str, message: &Value) {
        let Some(blocks) = message
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        // A subagent's Write/Edit to auto memory belongs to the turn too: traced from Claude's
        // structured result when the frame has one result for that file, untraceable otherwise.
        let results: Vec<&Value> = blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .collect();
        let structured = message
            .get("tool_use_result")
            .filter(|_| results.len() == 1);
        for result in &results {
            if let Some(id) = result.get("tool_use_id").and_then(Value::as_str) {
                let is_error = result.get("is_error").and_then(Value::as_bool) == Some(true);
                state.auto_memory.settle_pending(id, is_error, structured);
            }
        }
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(state, parent_id, None, None);
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
            let raw = block
                .get("content")
                .map(items::tool_result_text)
                .unwrap_or_default();
            let trimmed = raw.trim();
            if trimmed.is_empty() && !is_error {
                continue;
            }
            let text = (!trimmed.is_empty()).then(|| {
                let (bounded, cut) = cut_subagent_step_text(trimmed);
                if cut {
                    trace.truncated = true;
                }
                bounded
            });
            trace.push_step(SubagentTraceStep {
                kind: goat2_contracts::SubagentStepKind::ToolOutput,
                at_ms: now,
                model: None,
                text,
                tools: Vec::new(),
                error: is_error,
            });
        }
    }

    pub(super) fn subagent_body(
        &self,
        state: &mut State,
        tool_use_id: &str,
        call: &ToolCall,
        result: Option<String>,
    ) -> TurnItemBody {
        let prompt = call
            .input
            .get("prompt")
            .or_else(|| call.input.get("description"))
            .and_then(Value::as_str)
            .map(|text| self.redact_secrets(&self.tool_redaction.scrub_output_text(text)))
            .unwrap_or_default();
        let input_model = call
            .input
            .get("model")
            .and_then(Value::as_str)
            .and_then(|m| sanitize_subagent_name(m, 200));
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(
            state,
            tool_use_id,
            input_model.clone(),
            (!prompt.is_empty()).then_some(prompt.as_str()),
        );
        trace.last_ms = trace.last_ms.max(now);
        if result.is_some() {
            trace.result = result.clone();
        }
        let model = trace.model.clone().or(input_model);
        let duration_ms =
            (trace.last_ms > trace.started_ms).then(|| (trace.last_ms - trace.started_ms) as u64);
        TurnItemBody::Subagent {
            subagent_id: tool_use_id.to_string(),
            origin: SubagentOrigin::ProviderNative,
            driver: DRIVER.to_string(),
            provider_instance_id: self.provider_instance_id.clone(),
            child_thread_id: None,
            child_session_id: None,
            model,
            duration_ms,
            prompt,
            progress: call
                .input
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            result,
            workflow: None,
        }
    }

    pub(super) fn on_stream_event(&self, state: &mut State, message: &Value) {
        let resumption_enabled = self.same_turn_resumption_enabled(&state.launch_settings);
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(event) = message.get("event") else {
            return;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                let message_body = event.get("message");
                let message_id = message_body
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(id) = message_id.as_ref() {
                    turn.measured_messages.insert(id.clone());
                }
                turn.cache_miss_cause = message_body
                    .and_then(usage::parse_cache_miss_telemetry)
                    .map(|t| t.reason_type);
                turn.stream_message = message_id.clone();
                turn.refused = false;
                turn.resumption.on_message_start();
                // v1: message_start begins a new measurement.
                turn.last_usage = None;
                let usage = message_body
                    .and_then(|m| m.get("usage"))
                    .filter(|u| !u.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                turn.stream_usage = Some((message_id.unwrap_or_default(), Some(usage.clone())));
                if let Some(body) = message_body {
                    self.record_cache_miss(state, body);
                }
                self.emit_usage(state, UsageSample::Message(usage), None);
            }
            Some("message_delta") => {
                turn.note_stop_reason(event.pointer("/delta/stop_reason"));
                let Some(delta) = event.get("usage").filter(|u| !u.is_null()) else {
                    return;
                };
                let Some((_, Some(current))) = turn.stream_usage.as_mut() else {
                    return;
                };
                *current = usage::merge_stream_usage(current, delta);
                let merged = current.clone();
                self.emit_usage(state, UsageSample::Message(merged), None);
            }
            Some("content_block_delta") => {
                let delta = event.get("delta");
                let (kind, field) = match delta.and_then(|d| d.get("type")).and_then(Value::as_str)
                {
                    Some("text_delta") => (ContentStreamKind::AssistantText, "text"),
                    // v1 reasoningDeltas (ClaudeAdapterV2.ts:6809-6820): thinking streams live on
                    // the reasoning item's id; the snapshot completes it under the same id.
                    Some("thinking_delta") => return self.on_thinking(turn, event, delta),
                    _ => return,
                };
                let (Some(message_id), Some(index), Some(text)) = (
                    turn.stream_message.clone(),
                    event.get("index").and_then(Value::as_u64),
                    delta.and_then(|d| d.get(field)).and_then(Value::as_str),
                ) else {
                    return;
                };
                if !text.is_empty() {
                    turn.clear_recovered_errors();
                }
                turn.thinking.guard.output_text(text);
                let started = turn.prompt_started;
                let item_id = turn.resumption.on_stream_text_delta(
                    &message_id,
                    index,
                    text,
                    started,
                    resumption_enabled,
                );
                self.emit_delta_item(turn, item_id, kind, text);
            }
            // A thinking block can start with text already (v1 :6799-6808).
            Some("content_block_start") => {
                let block = event.get("content_block");
                let kind = block.and_then(|b| b.get("type")).and_then(Value::as_str);
                let index = event.get("index").and_then(Value::as_u64);
                turn.thinking.block_started(index, kind.unwrap_or_default());
                if matches!(kind, Some("tool_use" | "server_tool_use" | "mcp_tool_use")) {
                    turn.clear_recovered_errors();
                }
                if kind != Some("thinking") {
                    return;
                }
                self.on_thinking(turn, event, block);
            }
            Some("content_block_stop") => {
                let index = event.get("index").and_then(Value::as_u64);
                turn.thinking.block_stopped(index);
            }
            Some("error") => self.on_stream_error(state, event),
            _ => {}
        }
    }

    /// Live thinking from a block start or delta. A title goes out once per block, ahead of the text
    /// and set apart from it as in the completed item ([items::thinking_text]).
    fn on_thinking(&self, turn: &mut Turn, event: &Value, part: Option<&Value>) {
        let (Some(message_id), Some(index), Some(part)) = (
            turn.stream_message.clone(),
            event.get("index").and_then(Value::as_u64),
            part,
        ) else {
            return;
        };
        let mut text = String::new();
        if let Some(title) = items::thinking_title(part) {
            let shown = (format!("{message_id}:{index}"), title.to_owned());
            if turn.thinking_title.as_ref() != Some(&shown) {
                text = format!("{title}\n\n");
                turn.thinking_title = Some(shown);
            }
        }
        text.push_str(part.get("thinking").and_then(Value::as_str).unwrap_or(""));
        turn.thinking.guard.thinking_text(&text);
        self.emit_delta(
            turn,
            &message_id,
            index,
            ContentStreamKind::ReasoningText,
            &text,
        );
    }

    /// Handles mid-stream Anthropic SSE error frames (`stream_event` `event.type == "error"`):
    /// classifies billing/enforced spend limits as non-retryable billing and usage/rate limits
    /// (including HTTP 400 with a reset timestamp) for clean pool failover.
    fn on_stream_error(&self, state: &mut State, event: &Value) {
        let Some(err_obj) = event.get("error") else {
            return;
        };
        let err_type = err_obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let err_msg = err_obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let status = event
            .get("status")
            .or_else(|| err_obj.get("status"))
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok());
        let is_spend = goat2_engine_api::is_enforced_spend_limit(err_type)
            || goat2_engine_api::is_enforced_spend_limit(err_msg);
        let is_billing =
            err_type == "billing_error" || is_spend || results::is_credit_balance_error(err_msg);
        if is_billing {
            if let Some(turn) = state.turn.as_mut() {
                turn.billing_failure = true;
                turn.billing_spend_limit |= is_spend;
            }
            return;
        }
        let signal = goat2_engine_api::AccountSignal::from_error(
            status,
            &[err_type, err_msg],
            Some(err_obj),
            util::now_ms(),
        );
        let Some(signal) = signal.filter(results::is_limit_signal) else {
            return;
        };
        let reset_at = signal
            .reset_at_ms
            .map(util::rfc3339_ms)
            .or_else(|| self.cached_usage_limit_reset_at());
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        turn.usage_limit = true;
        if reset_at.is_some() {
            turn.usage_limit_reset_at.clone_from(&reset_at);
        }
        if !turn.usage_limit_emitted {
            turn.usage_limit_emitted = true;
            let turn_id = turn.id.clone();
            self.emit(EngineEvent::UsageLimited {
                turn_id: Some(turn_id),
                message: "Claude API rate limit reached. Try again later.".to_owned(),
                reset_at,
            });
            self.emit(EngineEvent::AccountSignal {
                signal: self.with_account_window(signal),
            });
        }
    }

    /// A live delta on the block's item id (`<message id>:<block index>`, the id its completed
    /// item gets from the snapshot). Assistant text keeps the `TextDelta` shorthand.
    pub(super) fn emit_delta(
        &self,
        turn: &Turn,
        message_id: &str,
        index: u64,
        kind: ContentStreamKind,
        text: &str,
    ) {
        self.emit_delta_item(turn, format!("{message_id}:{index}"), kind, text);
    }

    fn emit_delta_item(&self, turn: &Turn, item_id: String, kind: ContentStreamKind, text: &str) {
        if text.is_empty() {
            return;
        }
        let turn_id = turn.id.clone();
        let item_id = ItemId::from(item_id);
        let text = text.to_string();
        self.emit(match kind {
            ContentStreamKind::AssistantText => EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            },
            stream_kind => EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mid_stream_usage_limit_after_recovered_retry_emits_fresh_failover_signals() {
        let future_ms = util::now_ms() + 1_800_000;
        let future_rfc = util::rfc3339_ms(future_ms);
        let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-mid".into(), None, None, None));
        for frame in [
            json!({"type": "system", "subtype": "api_retry", "attempt": 1, "error_status": 429, "error": "rate_limit_error"}),
            json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_mid"}}}),
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "partial"}}}),
            json!({"type": "stream_event", "event": {"type": "error", "status": 400, "error": {"type": "invalid_request_error", "message": format!("Usage limit resets at {future_rfc}")}}}),
            json!({"type": "result", "subtype": "success", "is_error": true, "api_error_status": 429, "result": "API Error: 429 rate_limit_error"}),
        ] {
            inner.on_message(&mut state, &frame);
        }
        let events = tool_redaction_tests::drain_events(&mut rx);
        let limits: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::UsageLimited { reset_at, .. } => Some(reset_at.clone()),
                _ => None,
            })
            .collect();
        let signals: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::AccountSignal { signal } => Some(signal.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(limits.len(), 2, "{events:#?}");
        assert_eq!(limits[1].as_deref(), Some(future_rfc.as_str()));
        assert_eq!(signals.len(), 2, "{signals:?}");
        assert_eq!(
            signals[1].code,
            Some(goat2_engine_api::AccountErrorCode::RateLimit)
        );
        assert_eq!(signals[1].reset_at_ms, Some(future_ms));
    }
}
