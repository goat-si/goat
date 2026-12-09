//! The Slack bridge's transport side, moved out of goat2-host-core (`channels::slack_runtime`,
//! host-core Wave C): the slot that starts the engine-helper on first use, the token check through
//! it, and the outbox post with its delivery result. The host owns the bridges, leases and loops.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::slack::{
    SlackChannelError, SlackDeliveryResult, SlackManagerError, SlackTokenVerifier,
    VerifiedSlackIdentity,
};
use crate::slack_agent::{AgentState, GOAT_ICON};
use crate::slack_helper::{
    SlackBridgeEvent, SlackHelperProcess, SlackTransport, SlackTransportError,
};

/// How long a helper request other than a post may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a post (or a channel listing) may take.
pub const POST_TIMEOUT: Duration = Duration::from_secs(60);

/// Starts the Slack helper on first use.
pub type TransportFactory = Arc<
    dyn Fn(
            mpsc::UnboundedSender<SlackBridgeEvent>,
        ) -> Result<Arc<dyn SlackTransport>, SlackTransportError>
        + Send
        + Sync,
>;

/// The production factory: the engine-helper the host runs Cursor/OpenCode/Muse with. [None] =
/// this host has no engine helper, so Slack is unavailable on it.
pub fn helper_factory_from_env() -> Option<TransportFactory> {
    let launch = goat2_engine_sdk::HelperLaunch::from_env()?;
    Some(Arc::new(move |events| {
        SlackHelperProcess::spawn(&launch, events).map(|p| p as Arc<dyn SlackTransport>)
    }))
}

/// The host's one Slack helper: started on first use, forgotten when it exits, closed at shutdown.
pub struct TransportSlot {
    factory: Option<TransportFactory>,
    /// Set at shutdown once the bridges are stopped: no helper is started after it.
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

    /// True when this host can start the helper (the engine helper is there).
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
            SlackTransportError::NotSent("this host has no engine helper to run Slack".into())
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

    /// The helper exited: the next request starts a new one.
    pub async fn forget(&self) {
        self.current.lock().await.take();
    }

    /// Host shutdown: no helper starts after this. Returns the running helper for the caller to
    /// close.
    pub async fn close(&self) -> Option<Arc<dyn SlackTransport>> {
        let mut current = self.current.lock().await;
        self.closed.store(true, Ordering::SeqCst);
        current.take()
    }
}

/// Token check through the helper (`auth.test` + `apps.connections.open`). The manager calls it
/// on a blocking thread, never on an async worker.
pub struct HelperVerifier {
    slot: Arc<TransportSlot>,
    handle: tokio::runtime::Handle,
}

impl HelperVerifier {
    pub fn new(slot: Arc<TransportSlot>, handle: tokio::runtime::Handle) -> Self {
        Self { slot, handle }
    }
}

impl SlackTokenVerifier for HelperVerifier {
    fn verify(
        &self,
        app_token: &str,
        bot_token: &str,
    ) -> Result<VerifiedSlackIdentity, SlackChannelError> {
        let answer = self.handle.block_on(self.slot.request(
            "slack/auth_test",
            json!({ "appToken": app_token, "botToken": bot_token }),
            REQUEST_TIMEOUT,
        ));
        let value = answer.map_err(|err| SlackManagerError::InvalidToken(err.to_string()))?;
        let field = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Ok(VerifiedSlackIdentity {
            team_id: field("teamId").unwrap_or_default(),
            bot_user_id: field("botUserId").unwrap_or_default(),
            team_name: field("teamName"),
        })
    }
}

/// Posts one outbox row as a markdown block (the helper falls back to mrkdwn when Slack refuses
/// it). A bound bot's reply carries the bot's name (v1 SlackChannelAdapter.ts:295-300,410-411):
/// as `username` with the GOAT icon, or before the text once Slack answered `missing_scope`
/// (no `chat:write.customize`), which posted nothing, so the post is tried again at once.
pub async fn post(
    slot: &TransportSlot,
    agent: &AgentState,
    connection_id: &str,
    lease_seq: u64,
    entry: &goat2_contracts::SlackOutboxEntry,
) -> SlackDeliveryResult {
    let address = &entry.reply_address;
    let bot_name = agent.bot_name_for_key(&entry.idempotency_key);
    let params = |text: String, username: Option<&str>| {
        let mut params = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "replyAddress": {
                "channelId": address.channel_id,
                "threadTs": address.thread_ts,
                "teamId": address.team_id,
                "replyBroadcast": address.reply_broadcast,
            },
            "text": text,
            "useMarkdownBlock": true,
        });
        if let Some(name) = username {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        params
    };
    let named = |name: &str| format!("{name}: {}", entry.text);
    let Some(name) = bot_name else {
        return delivery_of(
            slot.request("slack/post", params(entry.text.clone(), None), POST_TIMEOUT)
                .await,
        );
    };
    if !agent.customize_ok(connection_id) {
        return delivery_of(
            slot.request("slack/post", params(named(&name), None), POST_TIMEOUT)
                .await,
        );
    }
    let first = delivery_of(
        slot.request(
            "slack/post",
            params(entry.text.clone(), Some(&name)),
            POST_TIMEOUT,
        )
        .await,
    );
    match first {
        SlackDeliveryResult::PermanentError { ref code, .. } if code == "missing_scope" => {
            agent.mark_no_customize(connection_id);
            delivery_of(
                slot.request("slack/post", params(named(&name), None), POST_TIMEOUT)
                    .await,
            )
        }
        other => other,
    }
}

/// What the outbox records for one post. Anything that may have reached Slack is ambiguous.
pub fn delivery_of(answer: Result<Value, SlackTransportError>) -> SlackDeliveryResult {
    let value = match answer {
        Ok(value) => value,
        // Never reached the helper, or the helper refused before posting (no running bridge).
        Err(SlackTransportError::NotSent(message) | SlackTransportError::Unavailable(message)) => {
            return SlackDeliveryResult::RetryableError {
                message,
                retry_after_ms: None,
            };
        }
        Err(SlackTransportError::Refused(message)) => {
            return SlackDeliveryResult::PermanentError {
                code: "refused".into(),
                message,
            };
        }
        Err(SlackTransportError::Failed { code, message }) if code == "bad_request" => {
            return SlackDeliveryResult::PermanentError { code, message };
        }
        // Timed out, or the helper stopped while the post was in its hands: unknown outcome.
        Err(err) => {
            return SlackDeliveryResult::Ambiguous {
                message: err.to_string(),
            };
        }
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match value.get("outcome").and_then(Value::as_str) {
        Some("delivered") => SlackDeliveryResult::Delivered {
            slack_message_ts: text("ts"),
        },
        Some("retryable") => SlackDeliveryResult::RetryableError {
            message: text("message"),
            retry_after_ms: value.get("retryAfterMs").and_then(Value::as_u64),
        },
        Some("permanent") => SlackDeliveryResult::PermanentError {
            code: text("code"),
            message: text("message"),
        },
        _ => SlackDeliveryResult::Ambiguous {
            message: format!("unknown post outcome: {}", text("message")),
        },
    }
}
