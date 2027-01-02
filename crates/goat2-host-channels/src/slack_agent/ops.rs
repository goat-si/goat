//! Pure Layer 2 Slack transport operations extracted from `goat2-host-core` (`slack_runtime`):
//! session title params, suggested prompts params, actor authorization, request cards, and Socket
//! Mode start params. Status, streams and Stop are in [crate::slack_agent::live].

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ReplyAddress, RuntimeMode, SlackConnectionConfig, SlackConnectionStatus, SlackLeaseState,
    UserInputQuestion,
};
use serde_json::{Value, json};

use crate::slack::auth::{SlackAuthDecision, SlackAuthRequest, cap_runtime_mode};
use crate::slack::{SlackChannelManager, SlackManagerError, SlackSocketCredentials};
use crate::slack_agent::cards::{clamp, refused_scope, section};
use crate::slack_agent::{
    AgentState, Card, GOAT_ICON, SECTION_TEXT_LIMIT, SUGGESTED_PROMPTS, Target, text_of,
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

/// Builds `slack/rename_session` params from the first non-empty line clamped to 80 chars.
pub fn build_rename_session_params(target: &Target, text: &str) -> Option<Value> {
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

/// Resolves the authorized linked Slack approver for a shared-channel approval:
/// prefers `triggering_user_id` when linked and authorized for `thread_mode`, otherwise selects
/// the first linked workspace user whose ceiling covers `thread_mode`.
pub async fn resolve_approver_user_id(
    manager: &Arc<SlackChannelManager>,
    connection_id: &str,
    team_id: Option<&str>,
    channel_id: &str,
    triggering_user_id: Option<&str>,
    thread_mode: RuntimeMode,
    now_ms: u64,
) -> Option<String> {
    let mgr = manager.clone();
    let id = connection_id.to_owned();
    let team = team_id.map(str::to_owned);
    let channel = channel_id.to_owned();
    let trigger = triggering_user_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let config = mgr.get_connection(&id, now_ms).ok()??;
        let resolved_team = team
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(config.team_id.as_deref())?;
        let can_approve = |user_id: &str| {
            matches!(
                mgr.auth().authorize(
                    &config,
                    &SlackAuthRequest {
                        team_id: resolved_team,
                        channel_id: &channel,
                        slack_user_id: user_id,
                        is_direct_message: false,
                        requested_runtime_mode: Some(RuntimeMode::FullAccess),
                    },
                ),
                Ok(SlackAuthDecision::Allowed {
                    linked: true,
                    effective_runtime_mode,
                    ..
                }) if cap_runtime_mode(&thread_mode, &effective_runtime_mode) == thread_mode
            )
        };
        if let Some(ref user_id) = trigger
            && can_approve(user_id)
        {
            return Some(user_id.clone());
        }
        let linked = mgr.auth().list_linked_users(&id).ok()?;
        linked
            .into_iter()
            .find(|u| u.team_id == resolved_team && can_approve(&u.slack_user_id))
            .map(|u| u.slack_user_id)
    })
    .await
    .ok()
    .flatten()
}

/// Opens or resolves a 1:1 DM channel with `user_id` via Slack's `conversations.open`
/// (`slack/open_dm`), rejecting any non-DM channel ID fail-closed.
pub async fn open_approver_dm(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    connection_id: &str,
    lease_seq: u64,
    user_id: &str,
    timeout: Duration,
) -> Result<String, SlackTransportError> {
    let params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "userId": user_id,
    });
    match call_slot(slot, "slack/open_dm", params, timeout).await {
        Ok(answer) => match answer
            .get("channelId")
            .and_then(Value::as_str)
            .filter(|id| id.starts_with('D'))
        {
            Some(channel_id) => Ok(channel_id.to_owned()),
            None => Err(SlackTransportError::Failed {
                code: "invalid_dm_channel".into(),
                message: "conversations.open did not return a DM channel id".into(),
            }),
        },
        Err(err) => {
            debug_failure("open approver DM", manager, connection_id, &err);
            Err(err)
        }
    }
}

/// Posts a minimal non-sensitive status notice in the originating shared channel and returns
/// `(channel_id, ts)` on delivery so the notice can be updated once the DM approval resolves.
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason mirrors post_request_card parameters
pub async fn post_shared_channel_notice(
    slot: &TransportSlot,
    manager: &SlackChannelManager,
    agent: &AgentState,
    connection_id: &str,
    lease_seq: u64,
    address: &ReplyAddress,
    bot_name: Option<&str>,
    blocks: Value,
    text: String,
    timeout: Duration,
) -> Option<(String, String)> {
    match post_request_card(
        slot,
        manager,
        agent,
        connection_id,
        lease_seq,
        address,
        bot_name,
        blocks,
        text.clone(),
        text,
        None,
        timeout,
    )
    .await
    {
        CardPost::Posted(card) => Some((card.channel_id, card.ts)),
        _ => None,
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
    Posted(Box<Card>),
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
    let target = format!("{connection_id}/{}", address.channel_id);
    if goat2_host_secrets::scan_outbound_egress("slack_card", &target, text.as_bytes()).is_err()
        || goat2_host_secrets::scan_outbound_egress("slack_card", &target, fallback.as_bytes())
            .is_err()
    {
        return CardPost::Refused;
    }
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
                Some(ts) => CardPost::Posted(Box::new(Card {
                    channel_id: address.channel_id.clone(),
                    ts: ts.to_owned(),
                    text,
                    question,
                    approver_user_id: None,
                    notice_channel_id: None,
                    notice_ts: None,
                })),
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
