//! Pure Layer 2 Slack transport operations extracted from `goat2-host-core` (`slack_runtime`):
//! live status reconciliation payloads, session title params, suggested prompts params,
//! actor authorization, native streaming start/stop calls, and Socket Mode start params.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ReplyAddress, RuntimeMode, SlackConnectionConfig, SlackConnectionStatus, SlackLeaseState,
    UserInputQuestion,
};
use serde_json::{Value, json};

use crate::slack::auth::{SlackAuthDecision, SlackAuthRequest};
use crate::slack::{SlackChannelManager, SlackManagerError, SlackSocketCredentials};
use crate::slack_agent::cards::{clamp, refused_scope, section};
use crate::slack_agent::{
    AgentState, Card, GOAT_ICON, LOADING_MESSAGES, SECTION_TEXT_LIMIT, SUGGESTED_PROMPTS, Shown,
    Target, text_of,
};
use crate::slack_transport::{SlackTransportError, TransportSlot};

/// A person the Slack auth guard allows in a channel.
pub struct Actor {
    pub linked: bool,
    pub ceiling: RuntimeMode,
}

async fn call_slot(
    slot: &TransportSlot,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, SlackTransportError> {
    slot.request(method, params, timeout).await
}

fn debug_failure(
    what: &str,
    manager: &SlackChannelManager,
    connection_id: &str,
    err: &SlackTransportError,
) {
    let err = manager.redact_error(connection_id, &err.to_string());
    tracing::debug!(connection = %connection_id, %err, "Slack {what} failed (best effort)");
}

/// Shows that the bot is working: agent session status, else Assistant thread status, else `eyes` reaction.
pub async fn show_busy(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    lease_seq: u64,
    target: &Target,
    timeout: Duration,
) -> Shown {
    let connection_id = &target.connection_id;
    let thread_ts = target.thread_ts().map(str::to_owned);
    let mut agent = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "mode": "agent",
        "channelId": target.channel_id,
        "status": "processing",
    });
    if let Some(ts) = &thread_ts {
        agent["threadTs"] = json!(ts);
    }
    match call_slot(slot, "slack/set_status", agent, timeout).await {
        Ok(_) => {
            return Shown::Agent {
                channel_id: target.channel_id.clone(),
                thread_ts,
            };
        }
        Err(err) if !err.native_unavailable() => {
            debug_failure("agent status", manager, connection_id, &err);
            return Shown::Idle;
        }
        Err(_) => {}
    }
    if let Some(ts) = &thread_ts {
        let assistant = assistant_status(connection_id, lease_seq, &target.channel_id, ts);
        match call_slot(slot, "slack/set_status", assistant, timeout).await {
            Ok(_) => {
                return Shown::Assistant {
                    channel_id: target.channel_id.clone(),
                    thread_ts: ts.clone(),
                };
            }
            Err(err) if !err.native_unavailable() => {
                debug_failure("assistant status", manager, connection_id, &err);
                return Shown::Idle;
            }
            Err(_) => {}
        }
    }
    let react = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "action": "add",
        "channelId": target.channel_id,
        "timestamp": target.message_ts,
        "name": "eyes",
    });
    match call_slot(slot, "slack/react", react, timeout).await {
        Ok(_) => Shown::Eyes {
            channel_id: target.channel_id.clone(),
            ts: target.message_ts.clone(),
        },
        Err(err) => {
            debug_failure("eyes reaction", manager, connection_id, &err);
            Shown::Idle
        }
    }
}

fn assistant_status(
    connection_id: &str,
    lease_seq: u64,
    channel_id: &str,
    thread_ts: &str,
) -> Value {
    json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "mode": "assistant",
        "channelId": channel_id,
        "threadTs": thread_ts,
        "status": LOADING_MESSAGES[0],
        "loadingMessages": LOADING_MESSAGES,
    })
}

/// Sets an Assistant status again before Slack drops it. False when it is not one, or Slack refused it for good.
pub async fn refresh_busy(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    lease_seq: u64,
    connection_id: &str,
    shown: &Shown,
    timeout: Duration,
) -> bool {
    let Shown::Assistant {
        channel_id,
        thread_ts,
    } = shown
    else {
        return false;
    };
    let params = assistant_status(connection_id, lease_seq, channel_id, thread_ts);
    match call_slot(slot, "slack/set_status", params, timeout).await {
        Ok(_) => true,
        Err(err) => {
            debug_failure("assistant status refresh", manager, connection_id, &err);
            let limited = err.slack_error() == Some("ratelimited");
            limited
                || !matches!(
                    err,
                    SlackTransportError::Slack { .. } | SlackTransportError::Refused(_)
                )
        }
    }
}

/// Settles what [`show_busy`] showed: session back to `active`, Assistant status cleared, or `eyes` removed.
pub async fn show_idle(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    lease_seq: u64,
    connection_id: &str,
    shown: &Shown,
    timeout: Duration,
) {
    let (method, params) = match shown {
        Shown::Idle => return,
        Shown::Agent {
            channel_id,
            thread_ts,
        } => {
            let mut params = json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "agent",
                "channelId": channel_id,
                "status": "active",
            });
            if let Some(ts) = thread_ts {
                params["threadTs"] = json!(ts);
            }
            ("slack/set_status", params)
        }
        Shown::Assistant {
            channel_id,
            thread_ts,
        } => (
            "slack/set_status",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "assistant",
                "channelId": channel_id,
                "threadTs": thread_ts,
                "status": "",
            }),
        ),
        Shown::Eyes { channel_id, ts } => (
            "slack/react",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "action": "remove",
                "channelId": channel_id,
                "timestamp": ts,
                "name": "eyes",
            }),
        ),
    };
    if let Err(err) = call_slot(slot, method, params, timeout).await {
        debug_failure("status settle", manager, connection_id, &err);
    }
}

/// Builds `slack/rename_session` params from the first non-empty line clamped to 80 chars.
pub fn build_rename_session_params(target: &Target, lease_seq: u64, text: &str) -> Option<Value> {
    let title = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| goat2_contracts::text::clamp_chars(l, 80))
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    let mut params = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "title": title,
    });
    if let Some(ts) = target.thread_ts() {
        params["threadTs"] = json!(ts);
    }
    Some(params)
}

/// Authorizes an interactive Slack actor against the connection's auth guard.
pub async fn authorize_actor(
    manager: &Arc<SlackChannelManager>,
    connection_id: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
    now_ms: u64,
) -> Option<Actor> {
    let mgr = manager.clone();
    let id = connection_id.to_owned();
    let (team, channel, user) = (
        team_id.to_owned(),
        channel_id.to_owned(),
        user_id.to_owned(),
    );
    let decision = tokio::task::spawn_blocking(move || {
        let config = mgr
            .get_connection(&id, now_ms)?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(id.clone()))?;
        Ok::<_, SlackManagerError>(mgr.auth().authorize(
            &config,
            &SlackAuthRequest {
                team_id: &team,
                channel_id: &channel,
                slack_user_id: &user,
                is_direct_message: channel.starts_with('D'),
                requested_runtime_mode: Some(RuntimeMode::FullAccess),
            },
        )?)
    })
    .await
    .unwrap_or(Err(SlackManagerError::SecretStore("slack task failed")));
    match decision {
        Ok(SlackAuthDecision::Allowed {
            linked,
            effective_runtime_mode,
            ..
        }) => Some(Actor {
            linked,
            ceiling: effective_runtime_mode,
        }),
        Ok(SlackAuthDecision::Denied { reason }) => {
            tracing::debug!(connection = %connection_id, ?reason, "Slack action refused");
            None
        }
        Err(err) => {
            let err = manager.redact_error(connection_id, &err.to_string());
            tracing::debug!(connection = %connection_id, %err, "Slack action not checked");
            None
        }
    }
}

/// Builds `slack/set_suggested_prompts` params for an opened agent tab or Assistant thread.
pub fn build_suggested_prompts_params(
    connection_id: &str,
    lease_seq: u64,
    channel: &str,
    event: &Value,
) -> Value {
    let prompts: Vec<Value> = SUGGESTED_PROMPTS
        .iter()
        .map(|(title, message)| json!({ "title": title, "message": message }))
        .collect();
    let mut params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel,
        "title": "Try asking",
        "prompts": prompts,
    });
    if text_of(event, "surface") == Some("assistant_thread")
        && let Some(ts) = text_of(event, "threadTs")
    {
        params["threadTs"] = json!(ts);
    }
    params
}

/// Starts a Slack native stream, retrying once without `username`/`iconUrl` on `missing_scope`.
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit Layer 2 extraction of slack/stream_start parameters
pub async fn start_slack_stream(
    slot: &TransportSlot,
    agent: &AgentState,
    target: &Target,
    lease_seq: u64,
    thread_ts: &str,
    pending: &str,
    bot_name: Option<&str>,
    timeout: Duration,
) -> Result<Value, SlackTransportError> {
    let mut start = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "threadTs": thread_ts,
        "markdownText": pending,
    });
    if !target.is_dm {
        start["recipientTeamId"] = json!(target.team_id);
        start["recipientUserId"] = json!(target.user_id);
    }
    let customized = bot_name.is_some() && agent.customize_ok(&target.connection_id);
    if let (true, Some(name)) = (customized, bot_name) {
        start["username"] = json!(name);
        start["iconUrl"] = json!(GOAT_ICON);
    }
    let mut started = call_slot(slot, "slack/stream_start", start.clone(), timeout).await;
    if customized
        && let Err(err) = &started
        && err.slack_error() == Some("missing_scope")
    {
        agent.mark_no_customize(&target.connection_id);
        if let Some(fields) = start.as_object_mut() {
            fields.remove("username");
            fields.remove("iconUrl");
        }
        started = call_slot(slot, "slack/stream_start", start, timeout).await;
    }
    started
}

/// Builds `slack/start` payload for the Socket Mode sidecar bridge.
pub fn build_slack_start_params(
    connection_id: &str,
    creds: &SlackSocketCredentials,
    bot_user_id: &str,
    team_id: &str,
    lease: &SlackLeaseState,
    cfg: &SlackConnectionConfig,
    tracked: &[String],
) -> Value {
    json!({
        "connectionId": connection_id,
        "appToken": creds.app_token,
        "botToken": creds.bot_token,
        "botUserId": bot_user_id,
        "teamId": team_id,
        "leaseSeq": lease.lease_seq,
        "leaseExpiresAtMs": lease.expires_at_ms,
        "channelScope": cfg.channel_scope,
        "allowedChannelIds": cfg.allowed_channel_ids,
        "trackedThreadKeys": tracked,
        "agentEvents": true,
    })
}

/// Stops a Slack connection lease and records an error status on a blocking thread.
pub async fn record_bridge_failure(
    manager: &Arc<SlackChannelManager>,
    holder: &str,
    connection_id: &str,
    reason: &str,
    now_ms: u64,
) -> String {
    let mgr = manager.clone();
    let (h, id, why) = (
        holder.to_owned(),
        connection_id.to_owned(),
        reason.to_owned(),
    );
    let _ = tokio::task::spawn_blocking(move || {
        mgr.stop_connection(&id, &h, now_ms)?;
        mgr.record_error_status(&id, SlackConnectionStatus::Error, &why)
    })
    .await;
    reason.to_owned()
}

/// Result of attempting to post an interactive Slack request card.
pub enum CardPost {
    Posted(Card),
    NotSent { retry_after_ms: Option<u64> },
    Refused,
    Settled,
}

/// Posts a Slack request Block Kit card, retrying once without `username`/`iconUrl` on `missing_scope`.
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit Layer 2 extraction of slack/post request card
pub async fn post_request_card(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    agent: &AgentState,
    connection_id: &str,
    lease_seq: u64,
    address: &ReplyAddress,
    bot_name: Option<&str>,
    blocks: Value,
    fallback: String,
    text: String,
    question: Option<UserInputQuestion>,
    timeout: Duration,
) -> CardPost {
    let params = |text: String, username: Option<&str>| {
        let mut params = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "replyAddress": {
                "channelId": address.channel_id,
                "threadTs": address.thread_ts,
                "teamId": address.team_id,
                "replyBroadcast": false,
            },
            "text": text,
            "blocks": blocks,
        });
        if let Some(name) = username {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        params
    };
    let customized = bot_name.is_some() && agent.customize_ok(connection_id);
    let mut answer = call_slot(
        slot,
        "slack/post",
        params(fallback.clone(), bot_name.filter(|_| customized)),
        timeout,
    )
    .await;
    if customized
        && refused_scope(&answer)
        && let Some(name) = bot_name
    {
        agent.mark_no_customize(connection_id);
        answer = call_slot(
            slot,
            "slack/post",
            params(format!("{name}: {fallback}"), None),
            timeout,
        )
        .await;
    }
    match answer {
        Ok(answer) => match answer.get("outcome").and_then(Value::as_str) {
            Some("delivered") => match answer.get("ts").and_then(Value::as_str) {
                Some(ts) => CardPost::Posted(Card {
                    channel_id: address.channel_id.clone(),
                    ts: ts.to_owned(),
                    text,
                    question,
                }),
                None => CardPost::Settled,
            },
            Some("retryable") => CardPost::NotSent {
                retry_after_ms: answer.get("retryAfterMs").and_then(Value::as_u64),
            },
            Some("permanent") => CardPost::Refused,
            outcome => {
                tracing::debug!(connection = %connection_id, ?outcome, "Slack request card not posted");
                CardPost::Settled
            }
        },
        Err(
            SlackTransportError::NotSent(_)
            | SlackTransportError::Unavailable(_)
            | SlackTransportError::Refused(_),
        ) => CardPost::NotSent {
            retry_after_ms: None,
        },
        Err(err) => {
            debug_failure("request card", manager, connection_id, &err);
            CardPost::Settled
        }
    }
}

/// Replaces a Slack request card's buttons with the final settled text.
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit Layer 2 extraction of slack/update_message settle call
pub async fn settle_request_card(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    connection_id: &str,
    lease_seq: u64,
    channel_id: &str,
    ts: &str,
    card_text: Option<&str>,
    outcome: &str,
    timeout: Duration,
) {
    let body = match card_text {
        Some(text) => format!("{text}\n\n{outcome}"),
        None => outcome.to_owned(),
    };
    let params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel_id,
        "ts": ts,
        "text": clamp(outcome, SECTION_TEXT_LIMIT),
        "blocks": [section(&body)],
    });
    if let Err(err) = call_slot(slot, "slack/update_message", params, timeout).await {
        debug_failure("card update", manager, connection_id, &err);
    }
}
