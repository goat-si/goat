//! Per-turn projection, following apps/engine-helper/src/engines/cursor/projection.ts:50-150.
use crate::{
    failure::{self, FailureClass},
    items,
    wire::{ResultEvent, ToolCall, WireEvent},
};
use goat2_contracts::{
    ContentStreamKind, EngineItemLocator, ProviderFailure, ProviderFailureClass,
    ProviderInstanceId, ThreadId, ThreadTokenUsageSnapshot, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{EngineEvent, TurnOutcome};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
pub struct TurnContext {
    pub thread_id: ThreadId,
    pub instance_id: ProviderInstanceId,
    pub engine_ref: String,
    pub turn_id: String,
    pub ordinal: Arc<AtomicU32>,
}
pub enum TurnEnd {
    Exited {
        exit_code: Option<i32>,
        stderr_tail: String,
    },
    Interrupted,
}
struct Segment {
    reasoning: bool,
    id: String,
    text: String,
}
pub struct Projection {
    ctx: TurnContext,
    session_id: Option<String>,
    result: Option<ResultEvent>,
    error: Option<String>,
    current: Option<Segment>,
    next: u32,
    seen_delta: bool,
    buffered: Option<String>,
    pending: BTreeMap<String, ToolCall>,
    finished: bool,
}
impl Projection {
    pub fn new(ctx: TurnContext) -> Self {
        Self {
            ctx,
            session_id: None,
            result: None,
            error: None,
            current: None,
            next: 0,
            seen_delta: false,
            buffered: None,
            pending: BTreeMap::new(),
            finished: false,
        }
    }
    fn item(
        &self,
        id: String,
        native: String,
        status: TurnItemStatus,
        body: TurnItemBody,
    ) -> goat2_contracts::TurnItem {
        items::item(
            &self.ctx,
            self.ctx.ordinal.fetch_add(1, Ordering::Relaxed),
            id,
            native,
            status,
            body,
        )
    }
    fn completed(&self, item: goat2_contracts::TurnItem, native: String) -> EngineEvent {
        EngineEvent::ItemCompleted {
            turn_id: self.ctx.turn_id.clone(),
            item: Box::new(item),
            locator: Some(EngineItemLocator {
                turn_id: self.ctx.turn_id.clone(),
                item_id: native,
            }),
        }
    }
    fn flush(&mut self, events: &mut Vec<EngineEvent>) {
        if let Some(s) = self.current.take() {
            let body = if s.reasoning {
                TurnItemBody::Reasoning {
                    text: s.text,
                    streaming: false,
                }
            } else {
                TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: s.id.clone().into(),
                    text: s.text,
                    attachments: None,
                    streaming: false,
                }
            };
            let item = self.item(s.id.clone(), s.id.clone(), TurnItemStatus::Completed, body);
            events.push(self.completed(item, s.id));
        }
    }
    fn text(&mut self, reasoning: bool, text: String, events: &mut Vec<EngineEvent>) {
        if text.is_empty() {
            return;
        }
        if self
            .current
            .as_ref()
            .is_some_and(|s| s.reasoning != reasoning)
        {
            self.flush(events);
        }
        if self.current.is_none() {
            self.next = self.next.saturating_add(1);
            let kind = if reasoning { "reasoning" } else { "assistant" };
            self.current = Some(Segment {
                reasoning,
                id: format!(
                    "{}:{}:{}:{}",
                    self.ctx.engine_ref, self.ctx.turn_id, kind, self.next
                ),
                text: String::new(),
            });
        }
        if let Some(segment) = &mut self.current {
            segment.text.push_str(&text);
            let item_id = segment.id.clone().into();
            events.push(if reasoning {
                EngineEvent::ContentDelta {
                    turn_id: self.ctx.turn_id.clone(),
                    item_id,
                    stream_kind: ContentStreamKind::ReasoningText,
                    text,
                }
            } else {
                EngineEvent::TextDelta {
                    turn_id: self.ctx.turn_id.clone(),
                    item_id,
                    text,
                }
            });
        }
    }
    fn subagent(&self, call: &ToolCall, status: TurnItemStatus) -> EngineEvent {
        EngineEvent::SubagentUpdate {
            turn_id: Some(self.ctx.turn_id.clone()),
            subagent_id: call
                .args
                .get("agentId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&call.call_id)
                .into(),
            status,
            title: call
                .args
                .get("description")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            progress: None,
        }
    }
    fn tool(
        &self,
        call: &ToolCall,
        status: TurnItemStatus,
        started: bool,
        events: &mut Vec<EngineEvent>,
    ) {
        let id = format!(
            "{}:{}:tool:{}",
            self.ctx.engine_ref, self.ctx.turn_id, call.call_id
        );
        let body = items::tool_body(&self.ctx, &id, call, !started);
        let item = self.item(id, call.call_id.clone(), status.clone(), body);
        if call.name == "task" {
            events.push(self.subagent(call, status));
        }
        if started {
            events.push(EngineEvent::ItemStarted {
                turn_id: self.ctx.turn_id.clone(),
                item: Box::new(item),
            });
        } else {
            events.push(self.completed(item, call.call_id.clone()));
        }
    }
    pub fn apply(&mut self, event: WireEvent) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        if self.finished {
            return events;
        }
        match event {
            WireEvent::SystemInit(init) => {
                if init.session_id.is_some() {
                    self.session_id = init.session_id;
                }
            }
            WireEvent::AssistantDelta { text } => {
                if !text.is_empty() {
                    self.seen_delta = true;
                }
                self.text(false, text, &mut events);
            }
            WireEvent::AssistantBuffered { text } => {
                if !text.is_empty() {
                    self.buffered = Some(text);
                }
            }
            WireEvent::ThinkingDelta { text } => self.text(true, text, &mut events),
            WireEvent::ThinkingCompleted => self.flush(&mut events),
            WireEvent::ToolStarted(call) => {
                self.flush(&mut events);
                self.tool(&call, TurnItemStatus::Running, true, &mut events);
                self.pending.insert(call.call_id.clone(), call);
            }
            WireEvent::ToolCompleted(mut call) => {
                self.flush(&mut events);
                if let Some(started) = self.pending.remove(&call.call_id)
                    && call.args.as_object().is_some_and(|args| args.is_empty())
                {
                    call.args = started.args;
                }
                let status = if items::failed(&call) {
                    TurnItemStatus::Failed
                } else {
                    TurnItemStatus::Completed
                };
                self.tool(&call, status, false, &mut events);
            }
            WireEvent::Result(result) => {
                if self.session_id.is_none() {
                    self.session_id = result.session_id.clone();
                }
                self.result = Some(result);
            }
            WireEvent::Error { message } => self.error = Some(message),
            WireEvent::User | WireEvent::Unknown { .. } => {}
        }
        events
    }
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }
    pub fn result(&self) -> Option<&ResultEvent> {
        self.result.as_ref()
    }
    pub fn finish(&mut self, end: TurnEnd) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        if self.finished {
            return events;
        }
        self.finished = true;
        if !self.seen_delta {
            let fallback = self.buffered.take().or_else(|| {
                self.result
                    .as_ref()
                    .and_then(|r| if r.is_error { None } else { r.result.clone() })
            });
            if let Some(text) = fallback {
                self.text(false, text, &mut events);
            }
        }
        self.flush(&mut events);
        let interrupted = matches!(end, TurnEnd::Interrupted);
        for (_, call) in std::mem::take(&mut self.pending) {
            self.tool(
                &call,
                if interrupted {
                    TurnItemStatus::Interrupted
                } else {
                    TurnItemStatus::Failed
                },
                false,
                &mut events,
            );
        }
        if let Some(result) = &self.result
            && let Some(usage) = result.usage
        {
            let used = usage
                .input_tokens
                .unwrap_or(0)
                .saturating_add(usage.output_tokens.unwrap_or(0));
            events.push(EngineEvent::TokenUsage {
                turn_id: Some(self.ctx.turn_id.clone()),
                usage: ThreadTokenUsageSnapshot {
                    used_tokens: used,
                    total_processed_tokens: Some(used),
                    max_tokens: None,
                    input_tokens: usage.input_tokens,
                    cached_input_tokens: usage.cache_read_tokens,
                    output_tokens: usage.output_tokens,
                    reasoning_output_tokens: usage.reasoning_tokens,
                    last_used_tokens: Some(used),
                    last_input_tokens: usage.input_tokens,
                    last_cached_input_tokens: usage.cache_read_tokens,
                    last_output_tokens: usage.output_tokens,
                    last_reasoning_output_tokens: usage.reasoning_tokens,
                    tool_uses: None,
                    duration_ms: result.duration_ms,
                    auto_compact_threshold: None,
                    compacts_automatically: None,
                    cost: None,
                },
            });
        }
        let outcome = match end {
            TurnEnd::Interrupted => TurnOutcome::Interrupted,
            TurnEnd::Exited {
                exit_code,
                stderr_tail,
            } => {
                let failure = failure::classify(
                    self.result.as_ref(),
                    self.error.as_deref(),
                    exit_code,
                    &stderr_tail,
                )
                .or_else(|| {
                    if self.result.is_none() {
                        Some(failure::Failure {
                            class: FailureClass::Transport,
                            message: "Cursor ended the turn without a result.".into(),
                            reset_at: None,
                        })
                    } else {
                        None
                    }
                });
                if let Some(f) = failure {
                    let class = match f.class {
                        FailureClass::Auth => ProviderFailureClass::PermissionError,
                        FailureClass::UsageLimit => ProviderFailureClass::UsageLimit,
                        FailureClass::Transport => ProviderFailureClass::TransportError,
                        FailureClass::Provider => ProviderFailureClass::ProviderError,
                    };
                    let id = format!("{}:{}:error", self.ctx.engine_ref, self.ctx.turn_id);
                    let body = TurnItemBody::Error {
                        failure: ProviderFailure {
                            class,
                            message: f.message.clone(),
                            code: None,
                            retryable: None,
                            reset_at: f.reset_at.clone().map(Some),
                            log: None,
                        },
                        retry: None,
                    };
                    events.push(self.completed(
                        self.item(id.clone(), id.clone(), TurnItemStatus::Failed, body),
                        id,
                    ));
                    match f.class {
                        FailureClass::UsageLimit => events.push(EngineEvent::UsageLimited {
                            turn_id: Some(self.ctx.turn_id.clone()),
                            message: f.message.clone(),
                            reset_at: f.reset_at,
                        }),
                        FailureClass::Auth => events.push(EngineEvent::AuthRequired {
                            key: None,
                            turn_id: Some(self.ctx.turn_id.clone()),
                            url: None,
                            message: f.message.clone(),
                        }),
                        _ => {}
                    }
                    TurnOutcome::Failed { reason: f.message }
                } else {
                    TurnOutcome::Done
                }
            }
        };
        events.push(EngineEvent::TurnFinished {
            turn_id: self.ctx.turn_id.clone(),
            outcome,
        });
        events
    }
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
