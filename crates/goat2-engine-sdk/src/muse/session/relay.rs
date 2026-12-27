//! Live events the shared [Translator](crate::translator::Translator) has no record for: `TurnStarted`,
//! `ItemStarted` and `ProviderRetry`. Each waits in a queue while a marker record takes its place in the
//! translator's input, so it reaches the host in the order the session wrote it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{ItemId, ThreadId, TurnItem};
use goat2_engine_api::EngineEvent;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::event_redaction::{EngineEventRedactor, EngineRedaction};
use crate::jsonl::Inbound;

/// A session event as a [TurnItem], with the fields only the host side knows.
pub(super) fn turn_item(
    thread_id: &ThreadId,
    engine_ref: &str,
    ordinal: u32,
    raw: &Value,
) -> Option<TurnItem> {
    let mut map = raw.as_object()?.clone();
    map.insert("threadId".into(), json!(thread_id));
    map.insert("runId".into(), Value::Null);
    map.insert("ordinal".into(), json!(ordinal));
    map.insert("providerThreadId".into(), json!(engine_ref));
    serde_json::from_value(Value::Object(map)).ok()
}

pub(super) struct Relay {
    thread_id: ThreadId,
    engine_ref: String,
    redaction: Arc<EngineRedaction>,
    /// The key of the marker records, unique to this session.
    marker: String,
    waiting: Mutex<VecDeque<EngineEvent>>,
}

impl Relay {
    pub(super) fn new(
        thread_id: ThreadId,
        engine_ref: String,
        redaction: Arc<EngineRedaction>,
    ) -> Self {
        Self {
            thread_id,
            engine_ref,
            redaction,
            marker: format!("live:{}", uuid::Uuid::new_v4()),
            waiting: Mutex::new(VecDeque::new()),
        }
    }

    /// An `item_started` or `provider_retry` session event. None for every other event.
    pub(super) fn live_event(&self, event: &Value) -> Option<EngineEvent> {
        let turn_id = event.get("turnId")?.as_str()?.to_string();
        match event.get("type")?.as_str()? {
            "item_started" => Some(EngineEvent::ItemStarted {
                turn_id,
                item: Box::new(turn_item(
                    &self.thread_id,
                    &self.engine_ref,
                    0,
                    event.get("item")?,
                )?),
            }),
            "provider_retry" => {
                let mut failure: goat2_contracts::ProviderFailure =
                    serde_json::from_value(event.get("failure")?.clone()).ok()?;
                self.redaction.scrub_string_in_place(&mut failure.message);
                self.redaction.scrub_opt_string(&mut failure.code);
                Some(EngineEvent::ProviderRetry {
                    turn_id,
                    failure,
                    retry: serde_json::from_value(event.get("retry")?.clone()).ok()?,
                })
            }
            _ => None,
        }
    }

    /// Queue `event` behind everything already written to the translator.
    pub(super) fn push(&self, raw: &mpsc::UnboundedSender<Inbound>, event: EngineEvent) {
        // Held across both, so the queue and the markers keep one order.
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.push_back(event);
        let marker = json!({ "event": { "type": "request_closed", "key": self.marker } });
        let _ = raw.send(Inbound::Record(marker));
    }

    /// Hand the translator's events on, with each marker replaced by the event it stands for.
    pub(super) async fn run(
        self: Arc<Self>,
        mut from: mpsc::UnboundedReceiver<EngineEvent>,
        to: mpsc::UnboundedSender<EngineEvent>,
    ) {
        let mut redactor = EngineEventRedactor::new(Arc::clone(&self.redaction));
        let mut ordinal = 0;
        while let Some(event) = from.recv().await {
            match &event {
                EngineEvent::RequestClosed { key } if *key == self.marker => {
                    let live = self
                        .waiting
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .pop_front();
                    let Some(mut live) = live else { continue };
                    if let EngineEvent::ItemStarted { item, .. } = &mut live {
                        item.ordinal = ordinal;
                    }
                    for event in redactor.apply(live) {
                        let _ = to.send(event);
                    }
                    continue;
                }
                EngineEvent::ItemCompleted { item, .. } => ordinal = item.ordinal + 1,
                EngineEvent::RequestOpened {
                    item: Some(item), ..
                }
                | EngineEvent::SessionRequestOpened {
                    item: Some(item), ..
                } => ordinal = item.ordinal + 1,
                _ => {}
            }
            if to.send(event).is_err() {
                return;
            }
        }
    }

    /// One item read back from Muse, redacted like a live one.
    pub(super) fn read_item(&self, raw: &Value) -> Option<TurnItem> {
        let mut item = turn_item(&self.thread_id, &self.engine_ref, 0, raw)?;
        item.id = ItemId::from(raw.get("id")?.as_str()?.to_string());
        self.redaction.scrub_turn_item(&mut item);
        Some(item)
    }

    pub(super) fn scrub_text(&self, text: &str) -> String {
        self.redaction.scrub_text(text)
    }
}
