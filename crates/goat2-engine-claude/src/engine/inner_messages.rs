//! Assistant and user messages, usage, tool items and turn results.

use super::*;

impl Inner {
    pub(super) fn on_assistant(&self, state: &mut State, message: &Value) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let body = message.get("message").cloned().unwrap_or(Value::Null);
        results::LastText::observe(&mut turn.last_text, &body);
        // Claude's own error frames ("<synthetic>" model with an `error`) are not model output.
        if let Some(error) = message.get("error").and_then(Value::as_str) {
            let spend = goat2_engine_api::is_enforced_spend_limit(error)
                || body
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .any(goat2_engine_api::is_enforced_spend_limit);
            if error == "billing_error" || spend || results::synthetic_has_billing_text(&body) {
                turn.billing_failure = true;
                turn.billing_spend_limit |= spend;
            }
            if error == "authentication_failed" {
                turn.auth_failure = true;
            }
            if error == "rate_limit" && !turn.billing_failure {
                turn.usage_limit = true;
            }
            if body.get("model").and_then(Value::as_str) == Some("<synthetic>") {
                return;
            }
        }
        turn.empty.observe(&body, turn.prompt_started);
        turn.note_stop_reason(body.get("stop_reason"));
        self.record_cache_miss(state, &body);
        self.track_snapshot_usage(state, &body);
        let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let message_id = body
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(util::uuid);
        let Some(content) = body.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            let index = {
                let Some(turn) = state.turn.as_mut() else {
                    return;
                };
                let next = turn.blocks.entry(message_id.clone()).or_insert(0);
                let index = *next;
                *next += 1;
                index
            };
            let id = format!("{message_id}:{index}");
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let stitched = state.turn.as_mut().and_then(|t| {
                        let started = t.prompt_started;
                        t.resumption.take_stitch_for_text(text, started)
                    });
                    if stitched.is_none() {
                        self.flush_text(state, AssistantMessagePhase::Commentary);
                    }
                    if let Some(turn) = state.turn.as_mut() {
                        turn.resumption.clear_streamed_text();
                        if turn.stream_message.as_deref() != Some(message_id.as_str()) {
                            turn.clear_recovered_errors();
                        }
                        turn.held_text = stitched.or_else(|| Some((id, text.to_string())));
                        turn.saw_text = true;
                        turn.compaction_failed = false;
                    }
                }
                Some("thinking") => {
                    let Some(text) = items::thinking_text(block) else {
                        continue;
                    };
                    let item = self.item(
                        state,
                        &turn_id,
                        &id,
                        Some(&id),
                        TurnItemStatus::Completed,
                        TurnItemBody::Reasoning {
                            text,
                            streaming: false,
                        },
                    );
                    self.complete(state, &turn_id, item, Some(&id));
                }
                Some(kind @ ("tool_use" | "server_tool_use" | "mcp_tool_use")) => {
                    let (Some(tool_id), Some(name)) = (
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    if let Some(turn) = state.turn.as_mut() {
                        turn.resumption.restore_stitch(&mut turn.held_text);
                        turn.clear_recovered_errors();
                    }
                    self.flush_text(state, AssistantMessagePhase::Commentary);
                    let input = block.get("input").cloned().unwrap_or(json!({}));
                    self.note_identical_call(state, &turn_id, tool_id, name, &input);
                    // v1 projects a root TodoWrite as the todo list (ClaudeAdapterV2.ts:7553).
                    if name == "TodoWrite" {
                        let steps = items::todo_steps(&input);
                        let item = self.item(
                            state,
                            &turn_id,
                            tool_id,
                            Some(tool_id),
                            TurnItemStatus::Completed,
                            TurnItemBody::TodoList {
                                plan_id: PlanId::from(tool_id),
                                steps,
                                explanation: None,
                            },
                        );
                        self.complete(state, &turn_id, item, Some(tool_id));
                    }
                    if items::is_subagent_tool(name) {
                        let input_model = input
                            .get("model")
                            .and_then(Value::as_str)
                            .and_then(|m| sanitize_subagent_name(m, 200));
                        let prompt = input
                            .get("prompt")
                            .or_else(|| input.get("description"))
                            .and_then(Value::as_str);
                        Self::ensure_subagent_trace(state, tool_id, input_model, prompt);
                    }
                    if let Some(turn) = state.turn.as_mut() {
                        let started = turn.tools.get(tool_id).and_then(|c| c.started.clone());
                        turn.tools.insert(
                            tool_id.to_string(),
                            ToolCall {
                                name: name.to_string(),
                                input,
                                is_server_tool: kind == "server_tool_use",
                                started,
                            },
                        );
                    }
                    self.start_tool(state, &turn_id, tool_id);
                }
                Some(other) if other.ends_with("_tool_result") => {
                    if let Some(tool_id) = block.get("tool_use_id").and_then(Value::as_str) {
                        let is_error = block
                            .get("content")
                            .and_then(|c| c.get("type"))
                            .and_then(Value::as_str)
                            .is_some_and(|t| t.ends_with("_error"));
                        self.complete_tool(state, tool_id, block.get("content"), None, is_error);
                    }
                }
                _ => {}
            }
        }
    }

    /// Record Claude `2.1.346+` prompt-cache miss diagnostics independently of
    /// `track_snapshot_usage`'s early-return path, deduplicated by non-empty `message_id` inside a
    /// bounded ring buffer.
    pub(super) fn record_cache_miss(&self, state: &mut State, body: &Value) {
        const MAX_CACHE_MISS_HISTORY: usize = 64;
        let Some(telemetry) = usage::parse_cache_miss_telemetry(body) else {
            return;
        };
        if let Some(msg_id) = telemetry.message_id.as_deref() {
            if state.cache_miss_seen_ids.iter().any(|seen| seen == msg_id) {
                return;
            }
            if state.cache_miss_seen_ids.len() >= MAX_CACHE_MISS_HISTORY {
                state.cache_miss_seen_ids.pop_front();
            }
            state.cache_miss_seen_ids.push_back(msg_id.to_owned());
        }
        tracing::info!(
            thread = %self.thread_id,
            message_id = telemetry.message_id.as_deref().unwrap_or(""),
            reason_type = %telemetry.reason_type,
            cache_missed_input_tokens = telemetry.cache_missed_input_tokens,
            cache_creation_input_tokens = telemetry.cache_creation_input_tokens,
            cache_read_input_tokens = telemetry.cache_read_input_tokens,
            ephemeral_5m_input_tokens = telemetry.ephemeral_5m_input_tokens,
            ephemeral_1h_input_tokens = telemetry.ephemeral_1h_input_tokens,
            "Claude prompt cache miss"
        );
        if state.cache_misses.len() >= MAX_CACHE_MISS_HISTORY {
            state.cache_misses.pop_front();
        }
        state.cache_misses.push_back(telemetry);
    }

    /// v1 assistant-snapshot usage (`ClaudeAdapterV2.ts:7176-7201`): a root snapshot of a message
    /// the stream did not start is measured; one the stream started only fills in input the
    /// stream lacked. CLI-generated `<synthetic>` frames report zero usage, not context usage.
    pub(super) fn track_snapshot_usage(&self, state: &mut State, body: &Value) {
        if body.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            return;
        }
        let Some(snapshot) = body.get("usage").filter(|u| !u.is_null()) else {
            return;
        };
        let message_id = body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let cause = usage::parse_cache_miss_telemetry(body).map(|t| t.reason_type);
        let same = !message_id.is_empty()
            && turn
                .stream_usage
                .as_ref()
                .is_some_and(|(id, _)| *id == message_id);
        if same && matches!(turn.stream_usage, Some((_, None))) {
            // Compaction invalidates this message, including diagnostics arriving later.
            return;
        }
        if !same {
            if !message_id.is_empty() && !turn.measured_messages.insert(message_id.clone()) {
                return;
            }
            turn.cache_miss_cause = cause;
        } else if cause.is_some() && cause != turn.cache_miss_cause {
            turn.cache_miss_cause = cause;
            // A final snapshot can supply diagnostics after the stream supplied the counts.
            if let Some(UsageSample::Message(sample)) = turn.last_usage.clone() {
                self.emit_usage(state, UsageSample::Message(sample), None);
                return;
            }
        }
        let sample = match turn.stream_usage.as_mut() {
            Some(_) if !same => None,
            None => None,
            Some((_, None)) => return,
            Some((_, Some(stream))) => {
                if usage::message_input_tokens(stream) > 0
                    || usage::message_input_tokens(snapshot) == 0
                {
                    return;
                }
                let output = usage::token_count(snapshot.get("output_tokens"))
                    .unwrap_or(0)
                    .max(usage::token_count(stream.get("output_tokens")).unwrap_or(0));
                let mut combined = snapshot.clone();
                if let Some(map) = combined.as_object_mut() {
                    map.insert("output_tokens".into(), json!(output));
                }
                *stream = combined.clone();
                Some(combined)
            }
        };
        let sample = match sample {
            Some(sample) => sample,
            None => {
                turn.last_usage = None;
                turn.stream_usage = Some((message_id, Some(snapshot.clone())));
                snapshot.clone()
            }
        };
        self.emit_usage(state, UsageSample::Message(sample), None);
    }

    /// The model's context window: the bundled catalog, else what Claude reported for it.
    pub(super) fn context_window(state: &State) -> Option<u64> {
        let model = &state.model.api_model_id;
        usage::catalog_context_window(model).or_else(|| state.reported_windows.get(model).copied())
    }

    /// Emit the turn's context usage (v1 emitContextUsage); usage without input is skipped and
    /// is not remembered.
    pub(super) fn emit_usage(
        &self,
        state: &mut State,
        sample: UsageSample,
        cost: Option<goat2_contracts::TokenUsageCost>,
    ) {
        let max_tokens = Self::context_window(state);
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(mut snapshot) = usage::snapshot(&sample, max_tokens, turn.auto_compact_window)
        else {
            return;
        };
        snapshot.cost = cost;
        snapshot.cache_miss_cause = turn.cache_miss_cause.clone();
        turn.last_usage = Some(sample);
        self.emit(EngineEvent::TokenUsage {
            turn_id: Some(turn.id.clone()),
            usage: snapshot,
        });
    }

    pub(super) fn on_user(&self, state: &mut State, message: &Value) {
        if state.turn.is_none() || message.get("isReplay").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(content) = message
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let results: Vec<&Value> = content
            .iter()
            .filter(|part| part.get("tool_use_id").and_then(Value::as_str).is_some())
            .collect();
        let structured = if results.len() == 1 {
            message.get("tool_use_result")
        } else {
            None
        };
        self.trace_auto_memory(state, &results, structured);
        for result in results {
            let tool_id = result
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let is_error = result.get("is_error").and_then(Value::as_bool) == Some(true);
            self.complete_tool(state, tool_id, result.get("content"), structured, is_error);
        }
    }

    /// Traces the root turn's Write/Edit results to Claude's auto-memory folder
    /// ([crate::auto_memory]): Claude's own structured result when the frame carries one result for
    /// that same file, otherwise the write is remembered as untraceable (a rollback keeps the file).
    fn trace_auto_memory(&self, state: &mut State, results: &[&Value], structured: Option<&Value>) {
        if state.auto_memory.dir().is_none() {
            return;
        }
        let Some(turn) = state.turn.as_ref() else {
            return;
        };
        let mut traced = Vec::new();
        for result in results {
            if result.get("is_error").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(call) = result
                .get("tool_use_id")
                .and_then(Value::as_str)
                .and_then(|id| turn.tools.get(id))
            else {
                continue;
            };
            if !matches!(
                call.name.as_str(),
                "Write" | "Edit" | "MultiEdit" | "NotebookEdit"
            ) {
                continue;
            }
            let Some(file) = call
                .input
                .get("file_path")
                .or_else(|| call.input.get("notebook_path"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if state.auto_memory.names_memory_file(file) {
                traced.push(file.to_owned());
            }
        }
        let structured = structured.filter(|_| results.len() == 1);
        for file in traced {
            state.auto_memory.record_write(&file, structured);
        }
    }

    pub(super) fn complete_tool(
        &self,
        state: &mut State,
        tool_id: &str,
        content: Option<&Value>,
        structured: Option<&Value>,
        is_error: bool,
    ) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(call) = turn.tools.remove(tool_id) else {
            return;
        };
        let turn_id = turn.id.clone();
        // Projected when they were requested or used.
        if matches!(
            call.name.as_str(),
            "AskUserQuestion" | "ExitPlanMode" | "TodoWrite"
        ) {
            return;
        }
        let status = if is_error {
            TurnItemStatus::Failed
        } else {
            TurnItemStatus::Completed
        };
        let mut call = call;
        if !is_error && (items::is_workflow_tool(&call.name) || items::is_subagent_tool(&call.name))
        {
            // A workflow goes on after its launch is answered, so its row stays open.
            call = match self.bind_workflow_launch(state, &turn_id, tool_id, call, structured) {
                Ok(()) => return,
                Err(call) => *call,
            };
        }
        if items::is_workflow_tool(&call.name) {
            let text = content.map(items::tool_result_text).unwrap_or_default();
            let body = self.workflow_call_body(tool_id, &call, Some(text));
            let mut item = self.item(state, &turn_id, tool_id, Some(tool_id), status, body);
            call.keep_start(&mut item);
            self.complete(state, &turn_id, item, Some(tool_id));
            return;
        }
        if items::is_subagent_tool(&call.name) {
            let text = content.map(items::tool_result_text).unwrap_or_default();
            if !is_error && items::is_async_launch_ack(structured, &text) {
                state.async_subagents.insert(
                    tool_id.to_string(),
                    BackgroundSubagent {
                        call,
                        turn_id: turn_id.clone(),
                    },
                );
                return;
            }
            let body = self.subagent_body(
                state,
                tool_id,
                &call,
                Some(items::subagent_result_text(&text)),
            );
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: Some(turn_id.clone()),
                subagent_id: tool_id.to_string(),
                status: status.clone(),
                title: None,
                progress: None,
                detail: None,
            });
            let mut item = self.item(state, &turn_id, tool_id, Some(tool_id), status, body);
            call.keep_start(&mut item);
            self.complete(state, &turn_id, item, Some(tool_id));
            return;
        }
        let outside_loop =
            !is_error && items::is_wakeup_outside_loop(&call.name, &call.input, structured);
        if outside_loop {
            state
                .scheduled_tasks
                .wakeup_outside_loop(tool_id, &call.input, structured);
        }
        let mut body = items::tool_body(&call.name, &call.input, structured, is_error);
        let mut images = Vec::new();
        // The tool's final output stays on the item (owner 2026-12-01, docs/lanes/PART1.md data
        // rules): the store keeps it, redacted and capped, as the item's blob. Only this driver
        // knows the GOAT bearer and the instance's secrets, so they are scrubbed here.
        match &mut body {
            TurnItemBody::CommandExecution { output, .. } => {
                *output = items::command_output_text(content, structured)
                    .map(|text| self.tool_redaction.scrub_output_text(&text));
            }
            TurnItemBody::DynamicTool {
                tool_name,
                input,
                output,
                output_meta,
                tool_summary,
                ..
            } => {
                let stored = items::stored_output(content, structured);
                *output_meta = self.output_meta(stored);
                // Images the result block shows but the stored output lacks join it after
                // redaction, so the credential rules never rewrite image bytes. Screen and
                // code-run rows keep their own output rules.
                if !goat2_contracts::is_screen_tool_call(tool_name.as_deref(), input)
                    && !goat2_contracts::is_code_run_tool_call(tool_name.as_deref(), input)
                {
                    images = items::result_block_images(content, stored);
                }
                *output = stored.cloned().map(|value| {
                    let value = if images.is_empty() {
                        value
                    } else {
                        items::without_read_image_bytes(value)
                    };
                    self.redact_value(value)
                });
                if goat2_contracts::is_code_run_tool_call(tool_name.as_deref(), input)
                    && let Some(meta) = output_meta.as_deref()
                    && let Some(calls) = meta.inner_calls.as_deref()
                {
                    let total = meta
                        .inner_calls_total
                        .as_ref()
                        .and_then(|n| n.as_u64())
                        .and_then(|n| u32::try_from(n).ok());
                    let safe_title = self
                        .tool_redaction
                        .scrub_safe_cell_title(input.get("title").and_then(Value::as_str));
                    *tool_summary = goat2_contracts::format_code_run_summary(
                        calls,
                        total,
                        safe_title.as_deref(),
                    )
                    .map(|s| self.tool_redaction.scrub_text(&s));
                } else if tool_summary.is_none()
                    && let Some(reason) = items::read_not_text_reason(structured)
                {
                    *tool_summary = self
                        .bounded_summary(&reason)
                        .map(|reason| format!("Not text: {reason}"));
                } else if tool_summary.is_none()
                    && let Some(reason) = items::search_stopped_reason(&call.name, structured)
                {
                    *tool_summary = self.bounded_summary(&reason);
                } else if tool_summary.is_none() && outside_loop {
                    *tool_summary = Some(items::OUTSIDE_LOOP_SUMMARY.to_owned());
                }
            }
            _ => {}
        }
        goat2_engine_api::tool_media::append_tool_images(&mut body, images);
        self.scrub_goat_target(&mut body);
        self.scrub_file_change_patch(&mut body);
        let mut item = self.item(state, &turn_id, tool_id, Some(tool_id), status, body);
        item.title = Some(call.name.clone());
        call.keep_start(&mut item);
        self.complete(state, &turn_id, item, Some(tool_id));
    }

    /// Provider text as a tool row's summary: one line, scrubbed, at most 200 characters.
    fn bounded_summary(&self, raw: &str) -> Option<String> {
        let scrubbed = self.tool_redaction.scrub_text(&items::one_line(raw));
        let bounded = items::truncate(scrubbed.trim(), 200);
        (!bounded.is_empty()).then_some(bounded)
    }

    /// The compact metadata of a finished tool's output (v1 WireProjection: compactDynamicToolOutput
    /// of the stored output of every `dynamic_tool` item), so html-render and McpApp rows survive.
    /// Metadata that the session or shared credential rules would change is dropped whole.
    pub(super) fn output_meta(
        &self,
        value: Option<&Value>,
    ) -> Option<Box<goat2_contracts::CompactToolOutput>> {
        let compact = goat2_contracts::tool_output::compact_dynamic_tool_output(value)?;
        self.tool_redaction
            .scrub_output_meta_drop_if_changed(compact)
    }

    /// A goat_call target the session or shared credential rules would change is scrubbed (the
    /// Codex driver's `scrub_tool_call` rule), on the running row and the finished one alike:
    /// a changed `"path"` drops the whole target, and any other changed key is removed alone.
    pub(super) fn scrub_goat_target(&self, body: &mut TurnItemBody) {
        if let TurnItemBody::DynamicTool {
            tool_name: Some(name),
            input,
            ..
        } = body
            && (name == items::GOAT_CALL_TOOL
                || goat2_contracts::is_code_run_tool_call(Some(name), input))
        {
            self.tool_redaction.scrub_target(input);
        }
    }

    /// Scrub session-scoped secrets (MCP bearer token and instance external-MCP needles) out of a
    /// `FileChange` inline patch and re-check the 64 KiB cap, on running, completed, and turn-end
    /// closed rows alike.
    pub(super) fn scrub_file_change_patch(&self, body: &mut TurnItemBody) {
        items::scrub_file_change_patch(body, |text| self.tool_redaction.scrub_output_text(text));
    }

    /// Whether a tool call shows as a running item while it runs (v1 ensureToolCallStarted from
    /// the root assistant frame, ClaudeAdapterV2.ts:7531-7573). Not the calls projected as
    /// something else: the question and plan cards and the todo list, which no tool item ever
    /// completes. A subagent or workflow launch shows as a running subagent row.
    pub(super) fn shows_running(name: &str) -> bool {
        !matches!(name, "AskUserQuestion" | "ExitPlanMode" | "TodoWrite")
    }

    /// The row of a call without its result, while it runs or when its turn ended first.
    fn open_call_body(
        &self,
        state: &mut State,
        tool_id: &str,
        call: &ToolCall,
        failed: bool,
    ) -> TurnItemBody {
        if items::is_workflow_tool(&call.name) {
            return self.workflow_call_body(tool_id, call, None);
        }
        if items::is_subagent_tool(&call.name) {
            return self.subagent_body(state, tool_id, call, None);
        }
        let mut body = items::tool_body(&call.name, &call.input, None, failed);
        self.scrub_goat_target(&mut body);
        self.scrub_file_change_patch(&mut body);
        body
    }

    /// A subagent row names itself by its task.
    fn call_title(call: &ToolCall) -> Option<String> {
        let subagent = items::is_subagent_tool(&call.name) || items::is_workflow_tool(&call.name);
        (!subagent).then(|| call.name.clone())
    }

    /// Send the call as a running item (`ItemStarted`, status running, no output) once; its
    /// `ItemCompleted` (same id) keeps the ordinal taken here (v1 startToolCall,
    /// ClaudeAdapterV2.ts:4745-4790).
    pub(super) fn start_tool(&self, state: &mut State, turn_id: &str, tool_id: &str) {
        let Some(call) = state
            .turn
            .as_ref()
            .and_then(|t| t.tools.get(tool_id))
            .cloned()
        else {
            return;
        };
        if call.started.is_some() || !Self::shows_running(&call.name) {
            return;
        }
        let mut body = self.open_call_body(state, tool_id, &call, false);
        if let TurnItemBody::Subagent { duration_ms, .. } = &mut body {
            *duration_ms = None;
        }
        let mut item = self.item(
            state,
            turn_id,
            tool_id,
            Some(tool_id),
            TurnItemStatus::Running,
            body,
        );
        item.title = Self::call_title(&call);
        item.started_at = Some(item.updated_at.clone());
        item.completed_at = None;
        if let Some(entry) = state.turn.as_mut().and_then(|t| t.tools.get_mut(tool_id)) {
            entry.started = Some((item.ordinal, item.updated_at.clone()));
        }
        self.emit(EngineEvent::ItemStarted {
            turn_id: turn_id.to_string(),
            item: Box::new(item),
        });
    }

    /// End every call of this turn still shown running (v1 endToolCalls at turn end,
    /// ClaudeAdapterV2.ts:5362-5368: failed for a completed turn, else the turn's status), so no
    /// running row outlives its turn.
    pub(super) fn end_open_tools(
        &self,
        state: &mut State,
        turn: &mut Turn,
        status: TurnItemStatus,
    ) {
        let mut open: Vec<(String, ToolCall)> = turn
            .tools
            .iter()
            .filter(|(_, call)| call.started.is_some())
            .map(|(id, call)| (id.clone(), call.clone()))
            .collect();
        open.sort_by_key(|(_, call)| call.started.as_ref().map(|(ordinal, _)| *ordinal));
        for (tool_id, call) in open {
            turn.tools.remove(&tool_id);
            if self.keep_workflow_call(state, &turn.id, &tool_id, &call) {
                continue;
            }
            let failed = matches!(status, TurnItemStatus::Failed);
            let body = self.open_call_body(state, &tool_id, &call, failed);
            let mut item = self.item(
                state,
                &turn.id,
                &tool_id,
                Some(&tool_id),
                status.clone(),
                body,
            );
            item.title = Self::call_title(&call);
            call.keep_start(&mut item);
            let turn_id = turn.id.clone();
            self.complete(state, &turn_id, item, Some(&tool_id));
        }
    }

    pub(super) fn on_result(&self, state: &mut State, message: &Value) {
        if state.turn.is_none() {
            return;
        }
        // v1 reportedContext.record: a newly reported window re-measures the last usage. GOAT 2
        // also carries Claude's total_cost_usd on that measurement, before the turn settles.
        let changed =
            usage::record_reported_windows(&mut state.reported_windows, message.get("modelUsage"));
        let cost = usage::result_cost(message);
        if (changed || cost.is_some())
            && let Some(last) = state.turn.as_ref().and_then(|t| t.last_usage.clone())
        {
            self.emit_usage(state, last, cost);
        }
        // A uuid echo is Claude's acceptance and read of that steer (v1 markSteersAccepted): it
        // goes through the same path as a lifecycle verdict, settling a waiting `steer` call.
        let echoed = protocol::echoed_prompt_uuids(message);
        for uuid in &echoed {
            self.mark_steer(state, uuid, SteerPhase::Consumed);
        }
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let completed = !turn.interrupted
            && message.get("subtype").and_then(Value::as_str) == Some("success")
            && message.get("is_error").and_then(Value::as_bool) != Some(true);
        // v1 isClaudeActiveSteeringAbortResult (ClaudeAdapterV2.ts:7830): in a steered turn, a
        // segment cut by an outstanding steer (aborted_streaming/aborted_tools) does not end the
        // turn. Once all steers have settled, a later abort ends the turn normally.
        let steer_abort = !turn.interrupted
            && turn.steered
            && Self::steers_outstanding(turn)
            && matches!(
                message.get("terminal_reason").and_then(Value::as_str),
                Some("aborted_streaming" | "aborted_tools")
            );
        // v1 holdSuccessfulResult: a success that echoes prompt uuids while a steer is still
        // pending is held; the steer runs as the continuation of this turn.
        let hold = completed && !echoed.is_empty() && Self::steers_outstanding(turn);
        if steer_abort || hold {
            turn.held_result = Some(message.clone());
            turn.absorbed_result = true;
            turn.resumption.restore_stitch(&mut turn.held_text);
            self.flush_text(state, AssistantMessagePhase::Commentary);
            return;
        }
        if self.continue_resumption(state, message) || self.follow_up_empty_reply(state, message) {
            return;
        }
        self.finish(state, message);
    }

    /// Feeds one tool call to the turn's identical-call guard. The 8th call in a row with the same
    /// tool and input gets one warning notice on the turn (once per streak); the turn keeps
    /// running, since a repeated status check can be a legitimate wait.
    fn note_identical_call(
        &self,
        state: &mut State,
        turn_id: &str,
        tool_id: &str,
        name: &str,
        input: &Value,
    ) {
        let Some(streak) = state
            .turn
            .as_mut()
            .and_then(|turn| turn.call_guard.observe(tool_id, name, input))
        else {
            return;
        };
        tracing::warn!(
            thread = %self.thread_id,
            tool = name,
            count = streak.count,
            "Claude repeated an identical tool call"
        );
        let id = format!("{tool_id}:repeated-call");
        let item = self.item(
            state,
            turn_id,
            &id,
            None,
            TurnItemStatus::Completed,
            TurnItemBody::SystemNotice {
                message: streak.notice("Claude"),
                severity: Some(goat2_contracts::NoticeSeverity::Warning),
            },
        );
        self.complete(state, turn_id, item, None);
    }

    /// Settle the active turn from a result frame.
    pub(super) fn finish(&self, state: &mut State, message: &Value) {
        if let Some(turn) = state.turn.as_mut() {
            turn.resumption.restore_stitch(&mut turn.held_text);
        }
        let Some(turn) = state.turn.as_ref() else {
            return;
        };
        let turn_id = turn.id.clone();
        let interrupted = turn.interrupted;
        let quota_stop = results::quota_stop(turn, message);
        let message = quota_stop.as_ref().map_or(message, |(_, failed)| failed);
        let quota_stop = quota_stop.as_ref().map(|(notice, _)| *notice);
        let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
        let result = message.get("result").and_then(Value::as_str);
        let auth_failure = turn.auth_failure
            || (is_error && result.is_some_and(|text| text.starts_with("Failed to authenticate")));
        let api_key_refused = crate::probe::has_env_api_key(&self.launch)
            && (auth_failure
                || (is_error
                    && (message.get("api_error_status").and_then(Value::as_u64) == Some(401)
                        || result.is_some_and(|text| text.starts_with("Invalid API key")))));
        let account_switch_refusal = message.get("is_error").and_then(Value::as_bool) == Some(true)
            && message
                .get("result")
                .and_then(Value::as_str)
                .is_some_and(results::is_account_switch_refusal);
        let billing_failure = is_billing_failure(message, turn.billing_failure);
        let usage_limit = turn.usage_limit && !billing_failure;
        let usage_limit_reset_at = turn.usage_limit_reset_at.clone();
        let usage_limit_emitted = turn.usage_limit_emitted;
        let saw_text = turn.saw_text;
        let stopped = turn.thinking.stopped.clone();
        let compaction_failed = turn.compaction_failed;
        let refused = turn.refused || names_policy_refusal(message.get("stop_reason"));
        let mut outcome = result_outcome(message, interrupted, usage_limit, billing_failure);
        if compaction_failed && matches!(outcome, TurnOutcome::Done) {
            outcome = TurnOutcome::Failed {
                reason: compaction_taxonomy::AUTO_COMPACT_EXHAUSTED_MESSAGE.to_owned(),
            };
        }
        // A failure of the account explains the turn better than the stop reason that came with it. A
        // limit that a retry got over is not one.
        let failed = matches!(outcome, TurnOutcome::Failed { .. });
        let refused = refused
            && stopped.is_none()
            && !(auth_failure || api_key_refused || account_switch_refusal)
            && !(failed && (billing_failure || usage_limit))
            && !matches!(outcome, TurnOutcome::Interrupted);
        if refused {
            outcome = TurnOutcome::Failed {
                reason: goat2_engine_api::policy_refusal_message("Claude"),
            };
        } else if let Some(reason) = stopped
            && !matches!(outcome, TurnOutcome::Interrupted)
        {
            outcome = TurnOutcome::Failed { reason };
        }
        if account_switch_refusal && !matches!(outcome, TurnOutcome::Interrupted) {
            // The login Claude has now belongs to another account than this session's. Asking for
            // sign-in lets the host open a sign-in request and re-probe the provider, so signing
            // back in to the session's account recovers the thread.
            let text = results::account_switch_message();
            self.emit(EngineEvent::AuthRequired {
                key: None,
                turn_id: Some(turn_id.clone()),
                url: None,
                message: text.clone(),
            });
            outcome = TurnOutcome::Failed { reason: text };
        }
        self.emit_finish_account_signals(inner_account::FinishAccountSignals {
            turn_id: &turn_id,
            message,
            outcome: &outcome,
            quota_stop,
            auth_failure,
            api_key_refused,
            account_switch_refusal,
            billing_failure,
            usage_limit,
            usage_limit_reset_at,
            usage_limit_emitted,
            refused,
        });
        if api_key_refused
            && !account_switch_refusal
            && !matches!(outcome, TurnOutcome::Interrupted)
        {
            outcome = TurnOutcome::Failed {
                reason: "Claude rejected the API credentials. Update the API key in the provider instance settings or the GOAT host's launch environment, then restart the GOAT host before retrying.".to_owned(),
            };
        } else if auth_failure
            && !account_switch_refusal
            && !matches!(outcome, TurnOutcome::Interrupted)
        {
            let text = signed_out_message(
                &self.cwd,
                // A home the instance gave is not named (it would land in the stored failure).
                if self.home_from_instance {
                    None
                } else {
                    self.launch
                        .env
                        .iter()
                        .rev()
                        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
                        .map(|(_, v)| v.as_str())
                },
            );
            // Claude's sign-in is not answered through the engine (the person runs
            // `claude auth login`), so the request has no engine key.
            self.emit(EngineEvent::AuthRequired {
                key: None,
                turn_id: Some(turn_id.clone()),
                url: None,
                message: text.clone(),
            });
            outcome = TurnOutcome::Failed { reason: text };
        }
        if matches!(outcome, TurnOutcome::Done) {
            if state.turn.as_ref().is_some_and(|t| t.held_text.is_some()) {
                self.flush_text(state, AssistantMessagePhase::FinalAnswer);
            } else if !saw_text
                && let Some(text) = message
                    .get("result")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
            {
                // v1 fallbackText: the result carries the answer when no text frame did.
                if let Some(turn) = state.turn.as_mut() {
                    turn.held_text = Some((format!("{turn_id}:result"), text.to_string()));
                }
                self.flush_text(state, AssistantMessagePhase::FinalAnswer);
            }
        } else {
            self.flush_text(state, AssistantMessagePhase::Commentary);
        }
        if state
            .turn
            .as_mut()
            .is_some_and(|t| t.resumption.take_cap_reached())
        {
            self.note_resumption_cap(state, &turn_id);
        }
        if refused && let TurnOutcome::Failed { reason } = &outcome {
            let failure = goat2_engine_api::policy_refusal_failure(reason.clone());
            self.note_failure(state, &turn_id, "policy-refusal", failure);
        }
        // A background agent still waits for the answer to its own request.
        let ended: Vec<String> = state
            .pending
            .keys()
            .filter(|key| !state.session_requests.contains(*key))
            .cloned()
            .collect();
        for key in ended {
            if let Some(pending) = state.pending.remove(&key) {
                self.refuse_unanswered(&key, &pending);
            }
            self.emit(EngineEvent::RequestClosed { key });
        }
        if let Some(mut turn) = state.turn.take() {
            let tools_status = match &outcome {
                TurnOutcome::Interrupted => TurnItemStatus::Interrupted,
                TurnOutcome::Done | TurnOutcome::Failed { .. } => TurnItemStatus::Failed,
            };
            self.end_open_tools(state, &mut turn, tools_status);
            state.turn = Some(turn);
        }
        let steers = state
            .turn
            .as_mut()
            .map(|turn| std::mem::take(&mut turn.steers))
            .unwrap_or_default();
        let ended = match &outcome {
            TurnOutcome::Done => "Claude finished the turn".to_string(),
            TurnOutcome::Interrupted => "the turn was interrupted".to_string(),
            TurnOutcome::Failed { reason } => reason.clone(),
        };
        // A steer with no evidence of being read is Cancelled (the contract's "left unread"); v1
        // finalize would call it completed with a completed turn, which would lose it.
        self.end_steers(&turn_id, steers, &mut state.steer_waiters, &ended);
        state.turn = None;
        state.last_finished = Some(turn_id.clone());
        if matches!(outcome, TurnOutcome::Done) {
            state.suggestion_turn.finished(&turn_id);
        } else {
            state.suggestion_turn.clear();
        }
        self.emit(EngineEvent::TurnFinished { turn_id, outcome });
        self.settled.notify_waiters();
        // A steer still waiting to learn whether this CLI reports lifecycle frames stops waiting.
        self.lifecycle_known.notify_waiters();
    }
}
