//! App event sink: the seam channel runtimes use to hand an authenticated inbound event to the
//! routine scheduler without depending on it (channels are layer 2, the scheduler layer 6).
//!
//! A runtime calls [AppEventSink::accept_app_event] only AFTER its own workspace, guild, chat,
//! sender and bot-echo checks passed, and independently of ordinary chat routing. The sink stores
//! the event durably in one transaction (deduplication, queue and attempt history) before it
//! returns; a [AppEventSinkError::Retryable] means nothing was stored and the source must offer the
//! event again (a polling source keeps its offset).

use std::sync::{Arc, OnceLock};

use goat2_contracts::AppEventProvider;

/// Largest event text kept for a routine prompt (characters).
pub const MAX_APP_EVENT_TEXT_CHARS: usize = 8_000;
/// Largest serialized event payload kept for filters (bytes).
pub const MAX_APP_EVENT_PAYLOAD_BYTES: usize = 16 * 1024;

/// One authenticated inbound event from a connected app.
#[derive(Clone, PartialEq)]
pub struct AppEventEnvelope {
    pub provider: AppEventProvider,
    /// The connection id the event arrived on (chat connection, gateway endpoint, slot, ...).
    pub connection_id: String,
    pub account_id: Option<String>,
    /// Event type, such as `message`, `message.direct`, `app_mention`, `pull_request`.
    pub event_type: String,
    /// Channel or chat id the event belongs to, when it has one.
    pub channel_id: Option<String>,
    /// Stable key of the source conversation (used by `sameConversation` routines).
    pub conversation_key: Option<String>,
    pub sender_id: Option<String>,
    /// Stable id of this event at its source; the same event always carries the same key.
    pub dedup_key: String,
    /// Human-readable event text (untrusted).
    pub text: String,
    /// Structured event fields for filters (untrusted), exposed to filters as `body.*`.
    pub payload: serde_json::Value,
    /// The transport proved the request came from the configured sender (signature verified by
    /// the host's ingress, or an authenticated platform connection). Never taken from the body.
    pub ingress_signature_verified: bool,
    pub received_at_ms: i64,
}

impl std::fmt::Debug for AppEventEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppEventEnvelope")
            .field("provider", &self.provider)
            .field("connection_id", &self.connection_id)
            .field("event_type", &self.event_type)
            .field("dedup_key", &self.dedup_key)
            .field("text_chars", &self.text.chars().count())
            .field(
                "ingress_signature_verified",
                &self.ingress_signature_verified,
            )
            .finish_non_exhaustive()
    }
}

impl AppEventEnvelope {
    /// Clamps text and payload to the sink limits (payload over the limit becomes `null`).
    pub fn bounded(mut self) -> Self {
        self.text = goat2_contracts::text::clamp_chars(&self.text, MAX_APP_EVENT_TEXT_CHARS);
        if serde_json::to_vec(&self.payload).map_or(true, |b| b.len() > MAX_APP_EVENT_PAYLOAD_BYTES)
        {
            self.payload = serde_json::Value::Null;
        }
        self
    }
}

/// Durable admission result of one event across every routine it matched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppEventAdmission {
    /// Routines listening on this connection and event type.
    pub matched: usize,
    /// Routines that queued a new run.
    pub started: usize,
    /// Routines where the event joined a waiting run.
    pub joined: usize,
    pub filtered: usize,
    pub duplicate: usize,
    pub rejected: usize,
}

/// The event was not stored; offer it again later.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppEventSinkError {
    #[error("app event admission failed, retry: {0}")]
    Retryable(String),
}

/// Host seam receiving authenticated app events.
pub trait AppEventSink: Send + Sync {
    fn accept_app_event(
        &self,
        event: AppEventEnvelope,
    ) -> Result<AppEventAdmission, AppEventSinkError>;
}

/// A late-bound sink slot shared by channel runtimes: empty until the host installs the
/// scheduler, so events before that are simply not offered to routines.
#[derive(Clone, Default)]
pub struct AppEventSinkSlot(Arc<OnceLock<Arc<dyn AppEventSink>>>);

impl AppEventSinkSlot {
    /// Installs the sink once; later calls are ignored.
    pub fn install(&self, sink: Arc<dyn AppEventSink>) {
        let _ = self.0.set(sink);
    }

    /// Offers an event when a sink is installed. `Ok(None)`: no sink.
    pub fn offer(
        &self,
        event: AppEventEnvelope,
    ) -> Result<Option<AppEventAdmission>, AppEventSinkError> {
        match self.0.get() {
            Some(sink) => sink.accept_app_event(event.bounded()).map(Some),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Recorder(Mutex<Vec<AppEventEnvelope>>);
    impl AppEventSink for Recorder {
        fn accept_app_event(
            &self,
            event: AppEventEnvelope,
        ) -> Result<AppEventAdmission, AppEventSinkError> {
            self.0.lock().unwrap().push(event);
            Ok(AppEventAdmission {
                matched: 1,
                started: 1,
                ..Default::default()
            })
        }
    }

    fn event(text: &str) -> AppEventEnvelope {
        AppEventEnvelope {
            provider: AppEventProvider::Slack,
            connection_id: "c1".into(),
            account_id: None,
            event_type: "message".into(),
            channel_id: Some("C1".into()),
            conversation_key: None,
            sender_id: Some("U1".into()),
            dedup_key: "k".into(),
            text: text.into(),
            payload: serde_json::json!({"big": "x".repeat(MAX_APP_EVENT_PAYLOAD_BYTES + 1)}),
            ingress_signature_verified: true,
            received_at_ms: 1,
        }
    }

    #[test]
    fn empty_slot_offers_nothing_and_installed_slot_bounds_events() {
        let slot = AppEventSinkSlot::default();
        assert_eq!(slot.offer(event("hi")), Ok(None));
        let rec = Arc::new(Recorder(Mutex::new(Vec::new())));
        slot.install(rec.clone());
        let long = "a".repeat(MAX_APP_EVENT_TEXT_CHARS + 50);
        assert_eq!(slot.offer(event(&long)).unwrap().unwrap().started, 1);
        let seen = rec.0.lock().unwrap();
        assert_eq!(seen[0].text.chars().count(), MAX_APP_EVENT_TEXT_CHARS);
        assert_eq!(seen[0].payload, serde_json::Value::Null);
    }
}
