//! Projection of one Pi RPC record into engine events.

use goat2_contracts::{ContentStreamKind, ProviderRetry, TurnItemBody, TurnItemStatus};
use goat2_engine_api::{EngineEvent, TurnOutcome};
use serde_json::Value;

use super::tool_items::tool_body;
use super::{Stream, Tool, Translator, build_pi_new_file_patch, content, number, s, tool_output};

impl Translator {
    pub(super) fn translate_raw(&mut self, record: &Value, turn_id: &str) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        match s(record, "type").unwrap_or("") {
            "message_start" if s(&record["message"], "role") == Some("assistant") => {
                self.message += 1;
                self.streams.clear();
                if !self.echo_looping {
                    self.echo_loop.reset();
                }
                // The model went on after a refused answer.
                let refusal = goat2_engine_api::policy_refusal_message(self.name());
                if self.failure.as_ref() == Some(&refusal) {
                    self.failure = None;
                }
            }
            "message_update" => {
                let usage = &record["usage"];
                if let Some(used) = number(usage, "totalTokens").filter(|n| *n > 0) {
                    let mut fields = serde_json::Map::new();
                    let cached = number(usage, "cacheRead");
                    if let Some(input) = number(usage, "input")
                        .and_then(|n| n.checked_add(cached.unwrap_or(0)))
                        .and_then(|n| n.checked_add(number(usage, "cacheWrite").unwrap_or(0)))
                    {
                        fields.insert("inputTokens".into(), input.into());
                    }
                    if let Some(n) = cached {
                        fields.insert("cachedInputTokens".into(), n.into());
                    }
                    if let Some(n) = number(usage, "output") {
                        fields.insert("outputTokens".into(), n.into());
                    }
                    self.message_usage = Some(Value::Object(fields));
                    self.latest_used_tokens = Some(used);
                    if self.last_live != Some(used)
                        && let Some(max) = self.context_window
                    {
                        self.last_live = Some(used);
                        if let Some(event) = self.usage_event(turn_id, used, max) {
                            out.push(event);
                        }
                    }
                }
                if let Some((retry, message)) = self.retry.take() {
                    out.push(self.retry_item(
                        turn_id,
                        retry,
                        message,
                        TurnItemStatus::Completed,
                        true,
                    ));
                    self.failure = None;
                }
                let d = &record["assistantMessageEvent"];
                let kind = s(d, "type").unwrap_or("");
                let index = d.get("contentIndex").and_then(Value::as_u64).unwrap_or(0);
                if kind.ends_with("_start") {
                    if kind == "toolcall_start" {
                        self.thinking.tool_started();
                    }
                    if let Some(item) = self.streams.get_mut(&index).filter(|item| !item.done) {
                        item.text.clear();
                    }
                    return out;
                }
                if matches!(
                    kind,
                    "text_delta" | "thinking_delta" | "text_end" | "thinking_end"
                ) {
                    let item = self.streams.entry(index).or_insert_with(|| Stream {
                        id: format!("{turn_id}:m{}:c{index}", self.message),
                        text: String::new(),
                        reasoning: kind.starts_with("thinking"),
                        done: false,
                    });
                    if kind.ends_with("_delta") && !item.done {
                        let mut delta = s(d, "delta").unwrap_or("");
                        if item.reasoning {
                            item.text.push_str(delta);
                            self.thinking.thinking_text(delta);
                        } else {
                            self.thinking.output_text(delta);
                            let (decision, safe_prefix) =
                                self.echo_loop.feed_delta_with_prefix(delta);
                            if decision.should_terminate() {
                                self.echo_looping = true;
                                self.echo_loop_stop = true;
                                self.session_echo_loop_seen = true;
                                delta = &delta[..safe_prefix];
                            } else if decision.is_terminated() {
                                return out;
                            }
                            if delta.is_empty() {
                                return out;
                            }
                            item.text.push_str(delta);
                        }
                        // An empty thinking delta says nothing, but the model is still thinking.
                        if !delta.is_empty() || (item.reasoning && s(d, "delta").is_some()) {
                            let item_id = Self::item_id(turn_id, &item.id);
                            out.push(if item.reasoning {
                                EngineEvent::ContentDelta {
                                    turn_id: turn_id.into(),
                                    item_id,
                                    stream_kind: ContentStreamKind::ReasoningText,
                                    text: delta.into(),
                                }
                            } else {
                                EngineEvent::TextDelta {
                                    turn_id: turn_id.into(),
                                    item_id,
                                    text: delta.into(),
                                }
                            });
                        }
                    }
                    if kind == "text_end" && !item.done && !self.echo_looping {
                        if item.text.is_empty()
                            && let Some(whole) = s(d, "content")
                            && self.echo_loop.feed_delta(whole).should_terminate()
                        {
                            self.echo_looping = true;
                            self.echo_loop_stop = true;
                            self.session_echo_loop_seen = true;
                        }
                        if !self.echo_looping && self.echo_loop.finish().should_terminate() {
                            self.echo_looping = true;
                            self.echo_loop_stop = true;
                            self.session_echo_loop_seen = true;
                        }
                    }
                    if kind == "thinking_end" && !item.done {
                        let whole = s(d, "content").or_else(|| s(d, "thinking"));
                        self.thinking.thinking_text(whole.unwrap_or(""));
                        if self.thinking.thinking_finished() {
                            self.looping = true;
                            self.thinking_stop = true;
                        }
                    }
                    if kind.ends_with("_end")
                        && let Some(e) = self.finish_stream(
                            turn_id,
                            index,
                            s(d, "content").or_else(|| s(d, "thinking")),
                        )
                    {
                        out.push(e);
                    }
                }
            }
            "message_end" if s(&record["message"], "role") == Some("assistant") => {
                if !self.echo_looping && self.echo_loop.finish().should_terminate() {
                    self.echo_looping = true;
                    self.echo_loop_stop = true;
                    self.session_echo_loop_seen = true;
                }
                self.progress |= self
                    .streams
                    .values()
                    .any(|item| !item.reasoning && !item.text.trim().is_empty());
                let assistant_text: String = self
                    .streams
                    .values()
                    .filter(|item| !item.reasoning)
                    .map(|item| item.text.as_str())
                    .collect();
                out.extend(self.finish_streams(turn_id));
                let m = &record["message"];
                let refused = super::super::failure::is_policy_refusal(m);
                if refused {
                    self.failure = Some(goat2_engine_api::policy_refusal_message(self.name()));
                    self.record_context_entry(
                        turn_id,
                        goat2_engine_api::ContextEntryKind::AssistantReply {
                            text: assistant_text,
                            refused: true,
                        },
                    );
                } else {
                    if !assistant_text.trim().is_empty() {
                        self.record_context_entry(
                            turn_id,
                            goat2_engine_api::ContextEntryKind::AssistantReply {
                                text: assistant_text,
                                refused: false,
                            },
                        );
                    }
                    if s(m, "stopReason") == Some("error") {
                        self.failure = Some(super::super::failure::safe_answer(
                            self.name(),
                            s(m, "errorMessage"),
                            "reported a model error.",
                            self.progress,
                        ));
                    }
                }
                // GOAT's own stop of a loop aborts the answer too.
                if s(m, "stopReason") == Some("aborted") && !self.looping && !self.echo_looping {
                    self.interrupted = true;
                }
            }
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                let Some(id) = s(record, "toolCallId") else {
                    return out;
                };
                let phase = s(record, "type").unwrap_or("");
                self.progress |= phase == "tool_execution_end";
                if phase == "tool_execution_start" {
                    self.thinking.tool_started();
                    if !self.may_execute_tool_call(id) {
                        return out;
                    }
                    // A start told twice is one running item.
                    let running = self.tools.get(id).filter(|tool| tool.active);
                    let shown = running.and_then(|tool| tool.shown.clone());
                    let first = shown.is_none();
                    let tool_name = s(record, "toolName").unwrap_or("tool");
                    if first {
                        self.record_context_entry(
                            turn_id,
                            goat2_engine_api::ContextEntryKind::ToolCall {
                                call_id: id.to_owned(),
                                tool_name: tool_name.to_owned(),
                                disposition:
                                    goat2_engine_api::ToolExecutionDisposition::DispatchedUnknown,
                            },
                        );
                    }
                    self.tools.insert(
                        id.into(),
                        Tool {
                            name: tool_name.into(),
                            args: record.get("args").cloned().unwrap_or(Value::Null),
                            parent: s(record, "parentToolCallId").map(str::to_owned),
                            active: true,
                            shown,
                        },
                    );
                    if first {
                        out.extend(self.tool_started(turn_id, id));
                    }
                }
                let tool = self.tools.get(id);
                let name = s(record, "toolName")
                    .or_else(|| tool.map(|t| t.name.as_str()))
                    .unwrap_or("tool")
                    .to_owned();
                let args = record
                    .get("args")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .or_else(|| tool.map(|t| t.args.clone()))
                    .unwrap_or(Value::Null);
                let parent = s(record, "parentToolCallId")
                    .map(str::to_owned)
                    .or_else(|| tool.and_then(|t| t.parent.clone()));
                let result = if phase == "tool_execution_end" {
                    &record["result"]
                } else {
                    &record["partialResult"]
                };
                if phase == "tool_execution_update"
                    && matches!(name.as_str(), "bash" | "powershell")
                {
                    let tail = content(&result["content"]);
                    let total = number(&result["details"]["truncation"], "totalBytes")
                        .unwrap_or(tail.len() as u64);
                    let previous = self
                        .command_output_bytes
                        .insert(id.to_owned(), total)
                        .unwrap_or(0);
                    if total > previous {
                        let mut start = tail
                            .len()
                            .saturating_sub((total - previous).min(usize::MAX as u64) as usize);
                        while !tail.is_char_boundary(start) {
                            start += 1;
                        }
                        if start < tail.len() {
                            out.push(EngineEvent::ContentDelta {
                                turn_id: turn_id.into(),
                                item_id: Self::item_id(turn_id, id),
                                stream_kind: ContentStreamKind::CommandOutput,
                                text: tail[start..].into(),
                            });
                        }
                    }
                }
                let subagent_tool = name == "subagent"
                    || (matches!(self.driver, "omo" | "mhc")
                        && matches!(
                            name.as_str(),
                            "task" | "team_create" | "workpool" | "workflow"
                        ));
                if subagent_tool {
                    self.subagents(&mut out, turn_id, id, result, phase == "tool_execution_end");
                }
                if phase != "tool_execution_end" {
                    return out;
                }
                if let Some(tool) = self.tools.get_mut(id) {
                    tool.active = false;
                }
                let error = record
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let status = if error {
                    if self.interrupted {
                        TurnItemStatus::Interrupted
                    } else {
                        TurnItemStatus::Failed
                    }
                } else {
                    TurnItemStatus::Completed
                };
                self.record_context_entry(
                    turn_id,
                    goat2_engine_api::ContextEntryKind::ToolResult {
                        call_id: id.to_owned(),
                        tool_name: name.clone(),
                        succeeded: !error,
                        summary: String::new(),
                    },
                );
                let text = content(&result["content"]);
                let mut body = tool_body(&name, &args);
                match &mut body {
                    TurnItemBody::CommandExecution {
                        output, exit_code, ..
                    } => {
                        *output = (!text.is_empty()).then_some(text);
                        *exit_code = result
                            .pointer("/structuredContent/exit_code")
                            .or_else(|| result.pointer("/details/exitCode"))
                            .and_then(Value::as_i64)
                            .and_then(|n| i32::try_from(n).ok());
                    }
                    TurnItemBody::FileChange {
                        file_name,
                        additions,
                        deletions,
                        diff_str,
                        patch,
                        patch_omitted,
                        ..
                    } => {
                        *diff_str = s(&result["details"], "patch")
                            .or_else(|| s(&result["details"], "diff"))
                            .map(str::to_owned)
                            .or_else(|| (error && !text.trim().is_empty()).then_some(text));
                        if name == "write"
                            && !error
                            && diff_str.is_none()
                            && let Some(content) = s(&args, "content")
                        {
                            (*additions, *deletions, *patch, *patch_omitted) =
                                build_pi_new_file_patch(file_name, content);
                        }
                    }
                    // A failed subagent tool's result is the child's error text, which can quote a
                    // key: show a fixed sentence instead (v1 shows the raw result here).
                    TurnItemBody::DynamicTool { output, .. } if error && subagent_tool => {
                        let detail = format!(
                            "{text}\n{}",
                            result
                                .get("structuredContent")
                                .map(Value::to_string)
                                .unwrap_or_default()
                        );
                        *output = Some(Value::String(super::super::failure::safe(
                            self.name(),
                            Some(&detail),
                            "subagent failed.",
                        )));
                    }
                    TurnItemBody::DynamicTool { output, .. } => {
                        *output = tool_output(result, &name);
                        if !error {
                            self.name_viewed_image(&name, &args, output);
                        }
                    }
                    _ => {}
                }
                let mut ended = self.emit(turn_id, id, status, Some(name), body, parent.as_deref());
                self.place_ended(id, &mut ended);
                out.push(ended);
            }
            "compaction_start" => {
                self.compaction = Some(format!("{turn_id}:compaction:{}", self.ordinal));
            }
            "compaction_end" => {
                if !record["result"].is_null() {
                    let after = number(&record["result"], "estimatedTokensAfter");
                    self.compact_after = after;
                    self.record_pre_compaction_after(after);
                }
                let id = self
                    .compaction
                    .take()
                    .unwrap_or_else(|| format!("{turn_id}:compaction:{}", self.ordinal));
                let result = &record["result"];
                let status = if result.is_null() {
                    if record["aborted"] == true {
                        TurnItemStatus::Cancelled
                    } else {
                        TurnItemStatus::Failed
                    }
                } else {
                    TurnItemStatus::Completed
                };
                let summary = s(result, "summary")
                    .map(|raw| {
                        goat2_engine_api::strip_echoed_blocks_for_compaction(
                            raw,
                            &goat2_engine_api::EchoLoopConfig::default(),
                        )
                        .text
                    })
                    .or_else(|| {
                        (status == TurnItemStatus::Failed).then(|| {
                            super::super::failure::safe(
                                self.name(),
                                s(record, "errorMessage"),
                                "context compaction failed.",
                            )
                        })
                    });
                if !result.is_null() && record["willRetry"] == true {
                    self.failure = None;
                }
                out.push(self.emit(
                    turn_id,
                    &id,
                    status,
                    Some("Compaction".into()),
                    TurnItemBody::Compaction {
                        driver: Some(self.driver.into()),
                        summary,
                        before_token_count: result.get("tokensBefore").and_then(Value::as_u64),
                        after_token_count:
                            result.get("estimatedTokensAfter").and_then(Value::as_u64),
                    },
                    None,
                ));
            }
            "extension_ui_request"
                if s(record, "method") == Some("setWidget")
                    && s(record, "widgetKey") == Some("subagent-async") =>
            {
                let lines = record.get("widgetLines").and_then(Value::as_array);
                let lines = lines.map(Vec::as_slice).unwrap_or_default();
                if lines.is_empty() {
                    // Taken away once no run is left.
                    self.async_status(&mut out, turn_id, Vec::new(), true);
                }
                for line in lines.iter().filter_map(Value::as_str) {
                    if line.len() > 262144 {
                        continue;
                    }
                    if let Some(json) = line.strip_prefix("PI_SUBAGENT_ASYNC_JSON:")
                        && let Ok(snapshot) = serde_json::from_str::<Value>(json)
                        && let Some(runs) = snapshot.get("runs").and_then(Value::as_array)
                    {
                        let omitted = snapshot.pointer("/omitted/runs").and_then(Value::as_u64);
                        let whole = runs.len() <= 128 && omitted.unwrap_or(0) == 0;
                        let runs = runs.iter().take(128).cloned().collect();
                        self.async_status(&mut out, turn_id, runs, whole);
                    }
                }
            }
            "extension_ui_request" => self.request(&mut out, record, turn_id),
            "extension_error" => {
                // The extension path, event name and error text all come from Pi and can carry a
                // credential: the item says only that an extension failed.
                let name = format!("{} extension", self.name());
                let message = format!("{name} failed.");
                let id = format!("extension-error:{turn_id}:{}", self.ordinal);
                let mut e = self.error(turn_id, &id, message);
                if let EngineEvent::ItemCompleted { item, .. } = &mut e {
                    item.title = Some(name);
                    if let TurnItemBody::Error { failure, .. } = &mut item.body {
                        failure.retryable = Some(false);
                    }
                }
                out.push(e);
            }
            "auto_retry_start" => {
                let attempt = record
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, u32::MAX as u64) as u32;
                let max = record
                    .get("maxAttempts")
                    .and_then(Value::as_u64)
                    .unwrap_or(attempt as u64)
                    .clamp(attempt as u64, u32::MAX as u64) as u32;
                let safe_message = super::super::failure::safe(
                    self.name(),
                    s(record, "errorMessage"),
                    "provider request failed.",
                );
                if super::super::failure::class_of(&safe_message).0
                    == goat2_contracts::ProviderFailureClass::UsageLimit
                {
                    out.push(EngineEvent::UsageLimited {
                        turn_id: Some(turn_id.into()),
                        message: safe_message.clone(),
                        reset_at: None,
                    });
                }
                let retry = ProviderRetry {
                    attempt,
                    max_attempts: Some(max),
                    retry_delay_ms: Some(
                        record.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
                    ),
                };
                out.push(Self::retry_started(turn_id, &retry, &safe_message));
                self.retry = Some((retry, safe_message));
            }
            "auto_retry_end" => {
                if record["success"] == true {
                    if let Some((mut retry, message)) = self.retry.take() {
                        if let Some(n) = record.get("attempt").and_then(Value::as_u64) {
                            retry.attempt = n.clamp(1, u32::MAX as u64) as u32;
                        }
                        out.push(self.retry_item(
                            turn_id,
                            retry,
                            message,
                            TurnItemStatus::Completed,
                            true,
                        ));
                    }
                    self.failure = None;
                } else {
                    let message = super::super::failure::safe_answer(
                        self.name(),
                        s(record, "finalError"),
                        "auto-retry failed.",
                        self.progress,
                    );
                    let attempt = record
                        .get("attempt")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .clamp(1, u32::MAX as u64) as u32;
                    let mut retry = self.retry.take().map(|x| x.0).unwrap_or(ProviderRetry {
                        attempt,
                        max_attempts: Some(attempt),
                        retry_delay_ms: None,
                    });
                    retry.attempt = attempt;
                    self.retry = Some((retry, message.clone()));
                    self.failure = Some(message);
                }
            }
            "agent_error" => {
                self.failure = Some(super::super::failure::safe_answer(
                    self.name(),
                    s(record, "error")
                        .or_else(|| s(record, "message"))
                        .or_else(|| s(record, "errorMessage")),
                    "agent error.",
                    self.progress,
                ));
            }
            "agent_settled" if !self.finished => {
                out.extend(self.finish_streams(turn_id));
                if self.looping {
                    let failure = goat2_engine_api::empty_thinking_failure(self.name());
                    self.failure = Some(failure.message);
                } else if self.echo_looping {
                    let failure = goat2_engine_api::echo_loop_failure(self.name());
                    self.failure = Some(failure.message);
                }
                let interrupted = self.interrupted
                    || (record["aborted"] == true && !self.looping && !self.echo_looping);
                for key in std::mem::take(&mut self.pending) {
                    out.push(EngineEvent::RequestClosed { key });
                }
                if let Some((retry, message)) = self.retry.take() {
                    let status = if interrupted {
                        TurnItemStatus::Interrupted
                    } else if self.failure.is_some() {
                        TurnItemStatus::Failed
                    } else {
                        TurnItemStatus::Completed
                    };
                    out.push(self.retry_item(
                        turn_id,
                        retry,
                        message,
                        status.clone(),
                        status != TurnItemStatus::Failed,
                    ));
                }
                let outcome = if interrupted {
                    TurnOutcome::Interrupted
                } else if let Some(reason) = self.failure.take() {
                    let (failure_class, auth_required) = super::super::failure::class_of(&reason);
                    // The reason is one of Pi's fixed sentences, which name the kind of refusal.
                    if let Some(signal) = goat2_engine_api::AccountSignal::from_error(
                        None,
                        &[&reason],
                        None,
                        goat2_engine_api::now_ms(),
                    ) {
                        out.push(EngineEvent::AccountSignal { signal });
                    }
                    if auth_required {
                        out.push(EngineEvent::AuthRequired {
                            key: None,
                            turn_id: Some(turn_id.into()),
                            url: None,
                            message: reason.clone(),
                        });
                    }
                    if failure_class == goat2_contracts::ProviderFailureClass::UsageLimit {
                        out.push(EngineEvent::UsageLimited {
                            turn_id: Some(turn_id.into()),
                            message: reason.clone(),
                            reset_at: self.omo_reset_at(),
                        });
                    }
                    let id = format!("error:{turn_id}:{}", self.ordinal);
                    if !out.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { retry: Some(_), .. }))) {
                        out.push(self.error(turn_id, &id, reason.clone()));
                    }
                    TurnOutcome::Failed { reason }
                } else {
                    TurnOutcome::Done
                };
                self.finished = true;
                out.push(EngineEvent::TurnFinished {
                    turn_id: turn_id.into(),
                    outcome,
                });
            }
            _ => {}
        }
        out
    }
}
