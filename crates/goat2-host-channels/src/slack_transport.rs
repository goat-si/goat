//! Shared Slack transport types and the host transport slot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::slack_native::error::NATIVE_UNAVAILABLE_ERRORS;

/// Events reported by the transport outside request answers.
#[derive(Debug, Clone, PartialEq)]
pub enum SlackBridgeEvent {
    /// A Slack message for the host to commit; answer with `slack/inbound_result`.
    Inbound {
        connection_id: String,
        handoff_id: String,
        envelope: Value,
    },
    /// A sidecar status, lease or revocation event (already redacted).
    Sidecar { connection_id: String, event: Value },
    /// The transport ended: every bridge it ran is gone.
    Exited { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackTransportError {
    /// The request was not sent by the transport.
    #[error("the Slack transport is not running: {0}")]
    NotSent(String),
    /// The transport ended while processing the request: the outcome is unknown.
    #[error("the Slack transport stopped during the request: {0}")]
    Lost(String),
    /// The transport cannot serve the request (for example no running bridge).
    #[error("the Slack transport is not available: {0}")]
    Unavailable(String),
    #[error("Slack refused: {0}")]
    Refused(String),
    /// Slack answered `ok: false` (or a 4xx): nothing was done. `slack_error` is Slack's own code
    /// (`not_allowed`, `missing_scope`, ...), already redacted.
    #[error("Slack answered {slack_error}: {message}")]
    Slack {
        slack_error: String,
        message: String,
    },
    /// Slack still limits the method after the transport's own retries.
    #[error("the Slack transport failed (ratelimited): {message}")]
    RateLimited {
        message: String,
        retry_after_ms: Option<u64>,
    },
    #[error("the Slack transport failed ({code}): {message}")]
    Failed { code: String, message: String },
    #[error("the Slack transport did not answer within {0:?}")]
    Timeout(Duration),
}

impl SlackTransportError {
    /// Slack's own error code, when Slack refused the call.
    pub fn slack_error(&self) -> Option<&str> {
        match self {
            Self::Slack { slack_error, .. } => Some(slack_error),
            _ => None,
        }
    }

    /// The workspace or app cannot use this Slack method (Lane 1 `SLACK_NATIVE_UNAVAILABLE_ERRORS`):
    /// the host falls back (a reaction for a status, the outbox for a stream).
    pub fn native_unavailable(&self) -> bool {
        self.slack_error()
            .is_some_and(|code| NATIVE_UNAVAILABLE_ERRORS.contains(&code))
    }
}

/// The host's Slack transport seam; tests replace it with a fake.
#[async_trait]
pub trait SlackTransport: Send + Sync {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError>;

    /// Closes the transport at host shutdown.
    async fn close(&self) {}
}

/// Starts the Slack transport on first use.
pub type TransportFactory = Arc<
    dyn Fn(
            mpsc::UnboundedSender<SlackBridgeEvent>,
        ) -> Result<Arc<dyn SlackTransport>, SlackTransportError>
        + Send
        + Sync,
>;

/// The host transport slot, initialized on first use and closed at shutdown.
pub struct TransportSlot {
    factory: Option<TransportFactory>,
    /// Set at shutdown once the bridges are stopped: no transport is started after it.
    closed: AtomicBool,
    current: tokio::sync::Mutex<Option<Arc<dyn SlackTransport>>>,
    events: mpsc::UnboundedSender<SlackBridgeEvent>,
}

impl TransportSlot {
    pub fn new(
        factory: Option<TransportFactory>,
        events: mpsc::UnboundedSender<SlackBridgeEvent>,
    ) -> Self {
        Self {
            factory,
            closed: AtomicBool::new(false),
            current: tokio::sync::Mutex::new(None),
            events,
        }
    }

    /// True when this host has a transport factory.
    pub fn serves(&self) -> bool {
        self.factory.is_some()
    }

    pub async fn get(&self) -> Result<Arc<dyn SlackTransport>, SlackTransportError> {
        let mut current = self.current.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Err(SlackTransportError::NotSent(
                "Slack is shut down on this host".into(),
            ));
        }
        if let Some(transport) = current.as_ref() {
            return Ok(transport.clone());
        }
        let factory = self.factory.as_ref().ok_or_else(|| {
            SlackTransportError::NotSent("Slack transport is not available on this host".into())
        })?;
        let transport = factory(self.events.clone())?;
        *current = Some(transport.clone());
        Ok(transport)
    }

    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        self.get().await?.request(method, params, timeout).await
    }

    /// The transport exited: the next request starts a new one.
    pub async fn forget(&self) {
        self.current.lock().await.take();
    }

    /// Host shutdown: no transport starts after this. Returns the running transport for the caller to
    /// close.
    pub async fn close(&self) -> Option<Arc<dyn SlackTransport>> {
        let mut current = self.current.lock().await;
        self.closed.store(true, Ordering::SeqCst);
        current.take()
    }
}

/// Map a Slack error frame to a transport error.
pub(crate) fn transport_error(error: &Value) -> SlackTransportError {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("transport")
        .to_owned();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match code.as_str() {
        "refused" => SlackTransportError::Refused(message),
        "unavailable" => SlackTransportError::Unavailable(message),
        "ratelimited" => SlackTransportError::RateLimited {
            message,
            retry_after_ms: error.get("retryAfterMs").and_then(Value::as_u64),
        },
        "slack_error" => SlackTransportError::Slack {
            slack_error: error
                .get("slackError")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            message,
        },
        _ => SlackTransportError::Failed { code, message },
    }
}
