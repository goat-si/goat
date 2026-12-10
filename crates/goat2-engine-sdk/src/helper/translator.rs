use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    EngineItemLocator, InputId, ItemId, ProviderInstanceId, ProviderUsageSnapshot, TurnItem,
};
use goat2_engine_api::{EngineEvent, SteerStatus, TurnOutcome};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::LOG_TAIL_LINES;
use super::session::{SteerLedger, request_kind};
use crate::helper_redaction::HelperEventRedactor;
use crate::jsonl::Inbound;

/// Turns helper `event` lines into [EngineEvent]s and fills the TurnItem fields only the host
/// side knows.
pub(crate) struct Translator {
    pub(super) thread_id: goat2_contracts::ThreadId,
    pub(super) instance_id: ProviderInstanceId,
    pub(super) engine_ref: String,
    pub(super) ordinal: AtomicU32,
    pub(super) logs: Arc<Mutex<VecDeque<String>>>,
    pub(super) steers: Option<Arc<Mutex<SteerLedger>>>,
    pub(super) redactor: HelperEventRedactor,
}

impl Translator {
    /// A translator for an engine that writes helper-protocol events itself (the native Muse driver,
    /// crate::muse): same item filling, redaction, UsageLimited and Exited handling as the helper path.
    /// Unread steers are never cancelled on exit (Muse does not report unreadSteersCancelledOnExit).
    pub(crate) fn new(
        thread_id: goat2_contracts::ThreadId,
        instance_id: ProviderInstanceId,
        engine_ref: String,
        redactor: HelperEventRedactor,
    ) -> Self {
        Self {
            thread_id,
            instance_id,
            engine_ref,
            ordinal: AtomicU32::new(0),
            logs: Arc::new(Mutex::new(VecDeque::new())),
            steers: None,
            redactor,
        }
    }

    /// Track settlement, so a helper that dies can report its unread steers.
    fn observe(&self, event: &EngineEvent) {
        let Some(steers) = &self.steers else { return };
        let Ok(mut ledger) = steers.lock() else {
            return;
        };
        match event {
            EngineEvent::SteerUpdated {
                turn_id, input_ids, ..
            } => {
                ledger
                    .settled
                    .entry(turn_id.clone())
                    .or_default()
                    .extend(input_ids.iter().cloned());
            }
            EngineEvent::TurnFinished { turn_id, .. } => {
                ledger.accepted.remove(turn_id);
                ledger.settled.remove(turn_id);
            }
            _ => {}
        }
    }

    /// Before Exited: every accepted steer the helper never settled is reported Cancelled, so the
    /// host requeues it (the engine takes back what is still in its inbox, e.g. OpenCode 2's
    /// resume inbox cleanup). A steer delivered just before the helper died, whose steer_updated
    /// was never written, is reported Cancelled too although the engine read it.
    fn cancel_unread(&self, events: &mpsc::UnboundedSender<EngineEvent>) {
        let Some(steers) = &self.steers else { return };
        let Ok(mut ledger) = steers.lock() else {
            return;
        };
        let accepted = std::mem::take(&mut ledger.accepted);
        for (turn_id, groups) in accepted {
            let settled = ledger.settled.remove(&turn_id).unwrap_or_default();
            for (_, group) in groups {
                let input_ids: Vec<InputId> = group
                    .into_iter()
                    .filter(|id| !settled.contains(id))
                    .collect();
                if !input_ids.is_empty() {
                    let _ = events.send(EngineEvent::SteerUpdated {
                        turn_id: turn_id.clone(),
                        input_ids,
                        status: SteerStatus::Cancelled {
                            reason: "the engine helper exited before the steer was read".into(),
                        },
                    });
                }
            }
        }
        ledger.settled.clear();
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
                                    self.cancel_unread(&events);
                                }
                                for scrubbed in self.redactor.apply(event) {
                                    self.observe(&scrubbed);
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
                                    let _ = events.send(scrubbed);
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
                        self.cancel_unread(&events);
                        for scrubbed in self.redactor.apply(EngineEvent::Exited { reason }) {
                            self.observe(&scrubbed);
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
