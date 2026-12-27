use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    EngineItemLocator, InputId, ItemId, ProviderInstanceId, ProviderUsageSnapshot, RequestKind,
    TurnItem,
};
use goat2_engine_api::{EngineEvent, SteerStatus, TurnOutcome};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const LOG_TAIL_LINES: usize = 200;

fn request_kind(kind: &str) -> Result<RequestKind, String> {
    match kind {
        "approval" => Ok(RequestKind::Approval),
        "question" => Ok(RequestKind::Question),
        "signin" => Ok(RequestKind::Signin),
        other => Err(format!("unknown request kind {other}")),
    }
}
use crate::event_redaction::EngineEventRedactor;
use crate::jsonl::Inbound;

/// Turns Muse `event` lines into [EngineEvent]s and fills the TurnItem fields only the host
/// side knows.
pub(crate) struct Translator {
    pub(super) thread_id: goat2_contracts::ThreadId,
    pub(super) instance_id: ProviderInstanceId,
    pub(super) engine_ref: String,
    pub(super) ordinal: AtomicU32,
    pub(super) logs: Arc<Mutex<VecDeque<String>>>,
    pub(super) redactor: EngineEventRedactor,
}

impl Translator {
    /// Create the translator for native Muse events.
    pub(crate) fn new(
        thread_id: goat2_contracts::ThreadId,
        instance_id: ProviderInstanceId,
        engine_ref: String,
        redactor: EngineEventRedactor,
    ) -> Self {
        Self {
            thread_id,
            instance_id,
            engine_ref,
            ordinal: AtomicU32::new(0),
            logs: Arc::new(Mutex::new(VecDeque::new())),
            redactor,
        }
    }

    pub(crate) async fn run(
        mut self,
        mut inbound: mpsc::UnboundedReceiver<Inbound>,
        events: mpsc::UnboundedSender<EngineEvent>,
    ) {
        let mut exited = false;
        while let Some(message) = inbound.recv().await {
            match message {
                Inbound::Record(record) => {
                    if let Some(event) = record.get("event") {
                        match self.translate(event) {
                            Ok(event) => {
                                if matches!(event, EngineEvent::Exited { .. }) {
                                    exited = true;
                                }
                                for scrubbed in self.redactor.apply(event) {
                                    let usage_limited = match &scrubbed {
                                        EngineEvent::ItemCompleted { turn_id, item, .. } => {
                                            match &item.body {
                                                goat2_contracts::TurnItemBody::Error {
                                                    failure,
                                                    ..
                                                } if failure.class
                                                    == goat2_contracts::ProviderFailureClass::UsageLimit =>
                                                {
                                                    Some(EngineEvent::UsageLimited {
                                                        turn_id: Some(turn_id.clone()),
                                                        message: failure.message.clone(),
                                                        reset_at: failure
                                                            .reset_at
                                                            .clone()
                                                            .flatten(),
                                                    })
                                                }
                                                _ => None,
                                            }
                                        }
                                        _ => None,
                                    };
                                    // The message is one of GOAT's fixed sentences (muse/failure.rs), which
                                    // name the kind of refusal.
                                    let account = match &scrubbed {
                                        EngineEvent::ItemCompleted { item, .. } => match &item.body
                                        {
                                            goat2_contracts::TurnItemBody::Error {
                                                failure,
                                                ..
                                            } => goat2_engine_api::AccountSignal::from_error(
                                                None,
                                                &[&failure.message],
                                                None,
                                                goat2_engine_api::now_ms(),
                                            )
                                            .map(|s| {
                                                s.with_reset_at(
                                                    failure
                                                        .reset_at
                                                        .as_ref()
                                                        .and_then(Option::as_deref),
                                                )
                                            }),
                                            _ => None,
                                        },
                                        _ => None,
                                    };
                                    let _ = events.send(scrubbed);
                                    if let Some(signal) = account {
                                        let _ = events.send(EngineEvent::AccountSignal { signal });
                                    }
                                    if let Some(limited) = usage_limited {
                                        let _ = events.send(limited);
                                    }
                                }
                            }
                            Err(problem) => self.remember(format!("dropped event: {problem}")),
                        }
                    } else if let Some(log) = record.get("log") {
                        let level = log.get("level").and_then(Value::as_str).unwrap_or("info");
                        let message = log.get("message").and_then(Value::as_str).unwrap_or("");
                        self.remember(format!("{level}: {message}"));
                    }
                }
                Inbound::Closed(reason) => {
                    if !exited {
                        for scrubbed in self.redactor.apply(EngineEvent::Exited { reason }) {
                            let _ = events.send(scrubbed);
                        }
                    }
                    return;
                }
            }
        }
    }

    pub(super) fn remember(&self, line: String) {
        let line = self.redactor.scrub_text(&line);
        if let Ok(mut logs) = self.logs.lock() {
            if logs.len() == LOG_TAIL_LINES {
                logs.pop_front();
            }
            logs.push_back(line);
        }
    }

    fn translate(&self, event: &Value) -> Result<EngineEvent, String> {
        let text = |key: &str| -> Result<String, String> {
            event
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("missing {key}"))
        };
        let optional_text = |key: &str| event.get(key).and_then(Value::as_str).map(str::to_string);
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        Ok(match kind {
            "text_delta" => EngineEvent::TextDelta {
                turn_id: text("turnId")?,
                item_id: ItemId::from(text("itemId")?),
                text: text("text")?,
            },
            "content_delta" => EngineEvent::ContentDelta {
                turn_id: text("turnId")?,
                item_id: ItemId::from(text("itemId")?),
                stream_kind: serde_json::from_value(
                    event.get("streamKind").cloned().unwrap_or(Value::Null),
                )
                .map_err(|error| format!("bad streamKind: {error}"))?,
                text: text("text")?,
            },
            "item_completed" => {
                let turn_id = text("turnId")?;
                let item = self.item(event.get("item").ok_or("missing item")?)?;
                let locator = event
                    .get("locator")
                    .filter(|locator| !locator.is_null())
                    .map(|locator| -> Result<EngineItemLocator, String> {
                        Ok(EngineItemLocator {
                            turn_id: locator
                                .get("turnId")
                                .and_then(Value::as_str)
                                .ok_or("locator without turnId")?
                                .to_string(),
                            item_id: locator
                                .get("itemId")
                                .and_then(Value::as_str)
                                .ok_or("locator without itemId")?
                                .to_string(),
                        })
                    })
                    .transpose()?;
                EngineEvent::ItemCompleted {
                    turn_id,
                    item: Box::new(item),
                    locator,
                }
            }
            "request_opened" => {
                let kind = request_kind(&text("kind")?)?;
                let item = match event.get("item").filter(|item| !item.is_null()) {
                    Some(item) => Some(Box::new(self.item(item)?)),
                    None => None,
                };
                EngineEvent::RequestOpened {
                    turn_id: text("turnId")?,
                    key: text("key")?,
                    item_id: optional_text("itemId").map(ItemId::from),
                    kind,
                    summary: text("summary")?,
                    item,
                }
            }
            "request_closed" => EngineEvent::RequestClosed { key: text("key")? },
            "session_request_opened" => EngineEvent::SessionRequestOpened {
                key: text("key")?,
                item_id: optional_text("itemId").map(ItemId::from),
                kind: request_kind(&text("kind")?)?,
                summary: text("summary")?,
                item: match event.get("item").filter(|item| !item.is_null()) {
                    Some(item) => Some(Box::new(self.item(item)?)),
                    None => None,
                },
            },
            "continuation_requested" => EngineEvent::ContinuationRequested {
                key: text("key")?,
                text: text("text")?,
                trigger: None,
            },
            "continuation_withdrawn" => EngineEvent::ContinuationWithdrawn { key: text("key")? },
            "auth_required" => EngineEvent::AuthRequired {
                key: optional_text("key"),
                turn_id: optional_text("turnId"),
                url: optional_text("url"),
                message: text("message")?,
            },
            "usage_limited" => EngineEvent::UsageLimited {
                turn_id: optional_text("turnId"),
                message: text("message")?,
                reset_at: optional_text("resetAt"),
            },
            "token_usage" => EngineEvent::TokenUsage {
                turn_id: optional_text("turnId"),
                usage: serde_json::from_value(event.get("usage").cloned().unwrap_or(Value::Null))
                    .map_err(|error| format!("bad token usage: {error}"))?,
            },
            "provider_usage" => {
                let mut usage: ProviderUsageSnapshot =
                    serde_json::from_value(event.get("usage").cloned().unwrap_or(Value::Null))
                        .map_err(|error| format!("bad provider usage: {error}"))?;
                if usage.provider_instance_id.as_str().is_empty() {
                    usage.provider_instance_id = self.instance_id.clone();
                }
                EngineEvent::ProviderUsage { usage }
            }
            "subagent_update" => EngineEvent::SubagentUpdate {
                turn_id: optional_text("turnId"),
                subagent_id: text("subagentId")?,
                status: serde_json::from_value(event.get("status").cloned().unwrap_or(Value::Null))
                    .map_err(|error| format!("bad subagent status: {error}"))?,
                title: optional_text("title"),
                progress: optional_text("progress"),
                detail: None,
            },
            "turn_finished" => {
                let outcome = event.get("outcome").ok_or("missing outcome")?;
                let outcome = match outcome.get("type").and_then(Value::as_str) {
                    Some("done") => TurnOutcome::Done,
                    Some("interrupted") => TurnOutcome::Interrupted,
                    Some("failed") => TurnOutcome::Failed {
                        reason: outcome
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("engine reported a failure")
                            .to_string(),
                    },
                    other => return Err(format!("unknown outcome {other:?}")),
                };
                EngineEvent::TurnFinished {
                    turn_id: text("turnId")?,
                    outcome,
                }
            }
            "steer_updated" => {
                let input_ids = event
                    .get("inputIds")
                    .and_then(Value::as_array)
                    .ok_or("missing inputIds")?
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .map(InputId::from)
                            .ok_or("inputIds holds a non-string")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let status = event.get("status").ok_or("missing status")?;
                let status = match status.get("type").and_then(Value::as_str) {
                    Some("completed") => SteerStatus::Completed,
                    Some("cancelled") => SteerStatus::Cancelled {
                        reason: status
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("the engine cancelled the steer")
                            .to_string(),
                    },
                    other => return Err(format!("unknown steer status {other:?}")),
                };
                EngineEvent::SteerUpdated {
                    turn_id: text("turnId")?,
                    input_ids,
                    status,
                }
            }
            "exited" => EngineEvent::Exited {
                reason: text("reason")?,
            },
            other => return Err(format!("unknown event type {other:?}")),
        })
    }

    /// Fill `threadId`, `runId`, `ordinal`, `providerThreadId` and validate against TurnItem.
    fn item(&self, raw: &Value) -> Result<TurnItem, String> {
        let Value::Object(mut map) = raw.clone() else {
            return Err("item is not an object".into());
        };
        let ordinal = self.ordinal.fetch_add(1, Ordering::Relaxed);
        map.insert("threadId".into(), json!(self.thread_id));
        map.insert("runId".into(), Value::Null);
        map.insert("ordinal".into(), json!(ordinal));
        map.insert("providerThreadId".into(), json!(self.engine_ref));
        serde_json::from_value(Value::Object(map)).map_err(|error| format!("invalid item: {error}"))
    }
}
