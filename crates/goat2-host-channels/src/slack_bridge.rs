//! The Slack bridge's transport side, moved out of goat2-host-core (`channels::slack_runtime`,
//! host-core Wave C): the slot that starts the engine-helper on first use, the token check through
//! it, the outbox post with its delivery result, and the helper's envelopes and answers read into
//! channel types. The host owns the bridges, leases and loops.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ReplyAddress, SlackChannelSummary};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::slack::{
    SlackChannelError, SlackDeliveryResult, SlackInboundEvent, SlackManagerError,
    SlackTokenVerifier, VerifiedSlackIdentity,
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

/// Environment switch for the native Rust Slack runtime ([crate::slack_native]).
pub const SLACK_NATIVE_ENV: &str = "GOAT2_SLACK_NATIVE";

/// True unless `GOAT2_SLACK_NATIVE` is `0`, `false`, `no` or `off` (any case): the native runtime is
/// the default (Node Exit EH-1); an explicit off puts Slack back on the engine helper.
pub fn native_slack_enabled() -> bool {
    native_switch_on(std::env::var(SLACK_NATIVE_ENV).ok().as_deref())
}

fn native_switch_on(value: Option<&str>) -> bool {
    goat2_engine_sdk::native_switch::native_selected(value.map(std::ffi::OsStr::new))
}

/// The native runtime as a transport factory: Slack in this process, no Node helper.
pub fn native_factory() -> TransportFactory {
    Arc::new(|events| {
        crate::slack_native::NativeSlackTransport::new(
            events,
            crate::slack_native::NativeSlackOptions::default(),
        )
        .map(|t| t as Arc<dyn SlackTransport>)
    })
}

/// The production factory. By default the native Rust runtime serves Slack (it needs no engine
/// helper and never resolves one); with `GOAT2_SLACK_NATIVE=0` the engine helper does, when the host
/// has one. [None] = switched off with no helper, so Slack is unavailable on this host.
pub fn helper_factory_from_env() -> Option<TransportFactory> {
    if native_slack_enabled() {
        return Some(native_factory());
    }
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
            SlackTransportError::NotSent(
                "Slack is switched to the engine helper (GOAT2_SLACK_NATIVE=0), which this host does not have"
                    .into(),
            )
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

/// The helper's `slack_inbound` envelope as the inbound event the manager admits, under this host's
/// holder id.
pub fn inbound_event(
    holder_machine_id: &str,
    connection_id: &str,
    envelope: &Value,
) -> Result<SlackInboundEvent, String> {
    let dedup = envelope.get("dedup").cloned().unwrap_or(Value::Null);
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let required = |v: &Value, key: &str| {
        text(v, key)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("the Slack envelope has no {key}"))
    };
    Ok(SlackInboundEvent {
        connection_id: connection_id.to_owned(),
        holder_machine_id: holder_machine_id.to_owned(),
        lease_seq: envelope
            .get("leaseSeq")
            .and_then(Value::as_u64)
            .ok_or("the Slack envelope has no leaseSeq")?,
        event_id: text(&dedup, "eventId"),
        client_msg_id: text(&dedup, "clientMsgId"),
        team_id: required(&dedup, "teamId")?,
        channel_id: required(&dedup, "channelId")?,
        is_direct_message: envelope
            .get("isDirectMessage")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        user_id: required(&dedup, "userId")?,
        bot_id: text(envelope, "botId"),
        app_id: text(envelope, "appId"),
        thread_ts: text(&dedup, "threadTs"),
        message_ts: required(&dedup, "messageTs")?,
        reply_broadcast: false,
        text: text(envelope, "text").unwrap_or_default(),
        // Slack asks for full access; the sender's link (or the connection's unlinked ceiling)
        // caps it in SlackAuthGuard::authorize.
        requested_runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
    })
}

/// `teamId:channelId:rootTs` in a channel; a direct message (threaded or not) is one conversation
/// per DM channel, answered in the DM itself.
pub fn conversation_of(event: &SlackInboundEvent) -> (String, ReplyAddress) {
    let team = &event.team_id;
    let channel = &event.channel_id;
    let (key, thread_ts) = if event.is_direct_message {
        (format!("{team}:{channel}:dm"), None)
    } else {
        let root = event.thread_ts.as_ref().unwrap_or(&event.message_ts);
        (format!("{team}:{channel}:{root}"), Some(root.clone()))
    };
    let address = ReplyAddress {
        channel_id: channel.clone(),
        thread_ts,
        team_id: Some(team.clone()),
        reply_broadcast: false,
    };
    (key, address)
}

pub fn short_hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The channels in the helper's `slack/list_channels` answer (an entry without an id is skipped).
pub fn channel_summaries(answer: &Value) -> Vec<SlackChannelSummary> {
    let channels = answer
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    channels
        .iter()
        .filter_map(|channel| {
            let id = channel.get("id").and_then(Value::as_str)?.to_owned();
            Some(SlackChannelSummary {
                name: channel
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                is_private: channel.get("isPrivate").and_then(Value::as_bool) == Some(true),
                is_member: channel.get("isMember").and_then(Value::as_bool) == Some(true),
                id,
            })
        })
        .collect()
}

/// Epoch milliseconds as RFC 3339 (empty when out of range).
pub fn rfc3339(ms: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms as i64)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_switch_is_on_unless_explicitly_off() {
        for on in [
            None,
            Some(""),
            Some("1"),
            Some(" true "),
            Some("yes"),
            Some("on"),
        ] {
            assert!(native_switch_on(on), "{on:?}");
        }
        for off in [
            Some("0"),
            Some("false"),
            Some(" FALSE "),
            Some("no"),
            Some("off"),
        ] {
            assert!(!native_switch_on(off), "{off:?}");
        }
    }

    /// The native factory serves `slack/*` in-process: no engine helper is needed.
    #[tokio::test]
    async fn the_native_factory_serves_slack_without_an_engine_helper() {
        let (events, mut rx) = mpsc::unbounded_channel();
        let slot = TransportSlot::new(Some(native_factory()), events);
        assert!(slot.serves());
        let stopped = slot
            .request(
                "slack/stop",
                json!({ "connectionId": "x" }),
                REQUEST_TIMEOUT,
            )
            .await
            .expect("answer");
        assert_eq!(stopped, json!({ "stopped": false }));
        let missing = slot
            .request(
                "slack/status",
                json!({ "connectionId": "x" }),
                REQUEST_TIMEOUT,
            )
            .await
            .expect_err("not running");
        assert!(
            matches!(missing, SlackTransportError::Unavailable(_)),
            "{missing:?}"
        );
        if let Some(transport) = slot.close().await {
            transport.close().await;
        }
        assert!(matches!(
            rx.recv().await,
            Some(SlackBridgeEvent::Exited { .. })
        ));
    }
}
