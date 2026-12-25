//! Telegram progress: typing, and one message with the Stop button. Payloads and errors are the same for personal bots
//! and one-click.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::hop::Hop;
use super::{Cadence, HopError, LiveChange, LiveHandle, LiveTransport, Outcome};
use crate::telegram::{
    TelegramTurnTracker, build_stop_reply_markup, empty_reply_markup, normalize_message_thread_id,
};

pub(crate) const PLATFORM: &str = "telegram";
/// A failed call that is safe to repeat waits this long.
const RETRY: Duration = Duration::from_secs(2);

/// The Stop button of a followed turn. Its token dies with this value.
pub(crate) struct StopButton {
    pub(crate) turns: Arc<TelegramTurnTracker>,
    pub(crate) turn: u64,
    pub(crate) token: String,
}

impl Drop for StopButton {
    fn drop(&mut self) {
        self.turns.remove(self.turn);
    }
}

pub(crate) struct TelegramTarget {
    pub(crate) hop: Hop,
    pub(crate) connection: String,
    pub(crate) chat: String,
    pub(crate) topic: Option<i64>,
    pub(crate) stop: Option<StopButton>,
}

impl TelegramTarget {
    pub(super) async fn call(
        &self,
        method: &'static str,
        payload: Value,
    ) -> Result<Option<i64>, HopError> {
        self.hop
            .telegram(&self.connection, &self.chat, method, payload)
            .await
    }

    /// Without a markup Telegram removes the buttons, so every live text carries them.
    fn markup(&self, live: bool) -> Value {
        match &self.stop {
            Some(stop) if live => json!(build_stop_reply_markup(&stop.token)),
            _ => json!(empty_reply_markup()),
        }
    }

    fn payload(&self) -> Value {
        json!({"chat_id": self.chat})
    }

    pub(super) fn with_topic(&self, mut payload: Value) -> Value {
        if let Some(topic) = normalize_message_thread_id(self.topic) {
            payload["message_thread_id"] = json!(topic);
        }
        payload
    }
}

#[async_trait]
impl LiveTransport for TelegramTarget {
    fn cadence(&self) -> Cadence {
        self.hop.telegram_cadence(&self.connection, &self.chat)
    }

    fn set_active(&self, active: bool) {
        if let Some(stop) = &self.stop {
            stop.turns.set_active(stop.turn, active);
        }
    }

    async fn send_typing(&self) -> Outcome {
        let mut payload = self.with_topic(self.payload());
        payload["action"] = json!("typing");
        outcome(self.call("sendChatAction", payload).await, true).map(|_| ())
    }

    async fn post_or_stream(&self, text: &str) -> Outcome<LiveHandle> {
        let mut payload = self.with_topic(self.payload());
        payload["text"] = json!(text);
        payload["reply_markup"] = self.markup(true);
        payload["disable_notification"] = json!(true);
        match outcome(self.call("sendMessage", payload).await, false) {
            Outcome::Done(Some(id)) => {
                if let Some(stop) = &self.stop {
                    stop.turns.set_message(stop.turn, id);
                }
                Outcome::Done(LiveHandle(id.to_string()))
            }
            // Accepted without an id: it cannot be edited or deleted.
            Outcome::Done(None) => Outcome::Ambiguous,
            other => other.map(|_| LiveHandle(String::new())),
        }
    }

    async fn edit_or_delete(&self, handle: &LiveHandle, change: LiveChange) -> Outcome {
        let Ok(id) = handle.0.parse::<i64>() else {
            return Outcome::Gone;
        };
        let mut payload = self.payload();
        payload["message_id"] = json!(id);
        let (method, live, text) = match change {
            LiveChange::Edit(text) => ("editMessageText", true, Some(text)),
            LiveChange::Close(text) => ("editMessageText", false, Some(text)),
            LiveChange::Delete => ("deleteMessage", false, None),
        };
        if let Some(text) = text {
            payload["text"] = json!(text);
            payload["reply_markup"] = self.markup(live);
        }
        outcome(self.call(method, payload).await, true).map(|_| ())
    }
}

/// What a call's answer means. `repeatable`: sending it twice does no harm.
fn outcome(answer: Result<Option<i64>, HopError>, repeatable: bool) -> Outcome<Option<i64>> {
    let unknown = if repeatable {
        Outcome::RetryAfter(RETRY)
    } else {
        Outcome::Ambiguous
    };
    match answer {
        Ok(id) => Outcome::Done(id),
        Err(HopError::NotSent(None)) => Outcome::HopUnavailable,
        Err(HopError::NotSent(Some(wait))) => Outcome::RetryAfter(wait),
        Err(HopError::Forbidden) => Outcome::Refused,
        Err(HopError::Unknown) => unknown,
        Err(HopError::Platform {
            status,
            detail,
            retry_after,
        }) => {
            let detail = detail.to_ascii_lowercase();
            match status {
                429 => Outcome::RetryAfter(retry_after.unwrap_or(RETRY)),
                401 => Outcome::AuthRejected,
                500.. => unknown,
                _ if detail.contains("message is not modified") => Outcome::Done(None),
                _ if detail.contains("message to edit not found")
                    || detail.contains("message to delete not found") =>
                {
                    Outcome::Gone
                }
                _ => Outcome::Refused,
            }
        }
    }
}

#[cfg(test)]
#[path = "telegram_tests.rs"]
mod tests;
