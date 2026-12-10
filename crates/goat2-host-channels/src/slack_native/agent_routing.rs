//! Agent notices and interaction routing, mirroring Slack `agentRouting.ts`.

use super::validate::{is_slack_id, is_slack_ts, js_trim, utf16_len};
use serde::Serialize;
use serde_json::{Map, Value};

/// Agent session stop notification from `parseAgentSessionStopped`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionStoppedNotice {
    /// Workspace ID.
    pub team_id: String,
    /// Channel ID.
    pub channel_id: String,
    /// Optional thread timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Optional user ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Events API ID.
    pub event_id: String,
    /// Valid streaming message timestamps.
    pub streaming_message_ts: Vec<String>,
}

/// Opened surface from `parseMessagesTabOpened` or `parseAssistantThreadStarted`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceOpenedNotice {
    /// Surface name.
    pub surface: &'static str,
    /// Workspace ID.
    pub team_id: String,
    /// Channel ID.
    pub channel_id: String,
    /// Optional thread timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// User ID.
    pub user_id: String,
    /// Events API ID.
    pub event_id: String,
    /// Optional context channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_channel_id: Option<String>,
}

/// Block action notification from `routeSlackInteraction`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionNotice {
    /// Interaction kind.
    pub kind: &'static str,
    /// Workspace ID.
    pub team_id: String,
    /// User ID.
    pub user_id: String,
    /// Channel ID.
    pub channel_id: String,
    /// Message timestamp.
    pub message_ts: String,
    /// Optional thread timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Action identifier.
    pub action_id: String,
    /// Action value.
    pub value: String,
    /// Optional block identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_id: Option<String>,
    /// Optional action timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_ts: Option<String>,
    /// Trigger identifier.
    pub trigger_id: String,
}

/// Decision returned by `routeSlackInteraction`.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // -- one short-lived decision per envelope, never stored or queued
pub enum InteractionDecision {
    /// Valid interaction.
    Interaction(InteractionNotice),
    /// Reason the interaction was ignored.
    Ignore(&'static str),
}

fn string<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    record.get(key)?.as_str()
}
fn valid_id<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    string(record, key).filter(|v| is_slack_id(v))
}
fn timestamp<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    string(record, key).filter(|v| is_slack_ts(v))
}
fn optional_ts(record: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match record.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) if is_slack_ts(value) => Ok(Some(value.clone())),
        _ => Err(()),
    }
}

/// Mirrors `parseAgentSessionStopped` in `agentRouting.ts`.
pub fn parse_agent_session_stopped(
    event: &Map<String, Value>,
    team_id: &str,
    event_id: &str,
) -> Option<AgentSessionStoppedNotice> {
    let channel_id = valid_id(event, "channel")?.to_owned();
    let thread_ts = optional_ts(event, "thread_ts").ok()?;
    let user_id = match string(event, "user") {
        Some(user) if !is_slack_id(user) => return None,
        user => user.map(str::to_owned),
    };
    let streaming_message_ts = event
        .get("streaming_message_ts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|v| is_slack_ts(v))
        .map(str::to_owned)
        .collect();
    Some(AgentSessionStoppedNotice {
        team_id: team_id.into(),
        channel_id,
        thread_ts,
        user_id,
        event_id: event_id.into(),
        streaming_message_ts,
    })
}

/// Mirrors `parseMessagesTabOpened` in `agentRouting.ts`.
pub fn parse_messages_tab_opened(
    event: &Map<String, Value>,
    team_id: &str,
    event_id: &str,
) -> Option<SurfaceOpenedNotice> {
    Some(SurfaceOpenedNotice {
        surface: "agent_messages_tab",
        team_id: team_id.into(),
        channel_id: valid_id(event, "channel")?.into(),
        thread_ts: None,
        user_id: valid_id(event, "user")?.into(),
        event_id: event_id.into(),
        context_channel_id: None,
    })
}

/// Mirrors `parseAssistantThreadStarted` in `agentRouting.ts`.
pub fn parse_assistant_thread_started(
    event: &Map<String, Value>,
    team_id: &str,
    event_id: &str,
) -> Option<SurfaceOpenedNotice> {
    let thread = event.get("assistant_thread")?.as_object()?;
    Some(SurfaceOpenedNotice {
        surface: "assistant_thread",
        team_id: team_id.into(),
        channel_id: valid_id(thread, "channel_id")?.into(),
        thread_ts: Some(timestamp(thread, "thread_ts")?.into()),
        user_id: valid_id(thread, "user_id")?.into(),
        event_id: event_id.into(),
        context_channel_id: thread
            .get("context")
            .and_then(Value::as_object)
            .and_then(|v| valid_id(v, "channel_id"))
            .map(str::to_owned),
    })
}

fn parse_interaction(record: &Map<String, Value>) -> Option<InteractionNotice> {
    let team = record.get("team")?.as_object()?;
    let user = record.get("user")?.as_object()?;
    let channel = record.get("channel")?.as_object()?;
    let message = record.get("message")?.as_object()?;
    let action = record.get("actions")?.as_array()?.first()?.as_object()?;
    let action_id = string(action, "action_id").filter(|s| !s.is_empty() && utf16_len(s) <= 255)?;
    let value = string(action, "value").filter(|s| utf16_len(s) <= 2000)?;
    let trigger_id =
        string(record, "trigger_id").filter(|s| !s.is_empty() && utf16_len(s) <= 255)?;
    Some(InteractionNotice {
        kind: "block_actions",
        team_id: valid_id(team, "id")?.into(),
        user_id: valid_id(user, "id")?.into(),
        channel_id: valid_id(channel, "id")?.into(),
        message_ts: timestamp(message, "ts")?.into(),
        thread_ts: optional_ts(message, "thread_ts").ok()?,
        action_id: action_id.into(),
        value: value.into(),
        block_id: string(action, "block_id")
            .filter(|v| !v.is_empty() && utf16_len(v) <= 255)
            .map(str::to_owned),
        action_ts: timestamp(action, "action_ts").map(str::to_owned),
        trigger_id: trigger_id.into(),
    })
}

/// Mirrors `routeSlackInteraction` in `agentRouting.ts`.
pub fn route_slack_interaction(
    payload: &Value,
    team_id: &str,
    allow_external_users: bool,
) -> InteractionDecision {
    let expected = js_trim(team_id);
    if !is_slack_id(expected) {
        return InteractionDecision::Ignore("missing_expected_team");
    }
    let Some(record) = payload
        .as_object()
        .filter(|v| string(v, "type") == Some("block_actions"))
    else {
        return InteractionDecision::Ignore("unsupported_interaction");
    };
    let Some(notice) = parse_interaction(record) else {
        return InteractionDecision::Ignore("malformed");
    };
    if notice.team_id != expected {
        return InteractionDecision::Ignore("team_mismatch");
    }
    let user_team = record
        .get("user")
        .and_then(Value::as_object)
        .and_then(|user| string(user, "team_id"));
    if !allow_external_users && user_team.is_some_and(|v| v != notice.team_id) {
        return InteractionDecision::Ignore("external_user");
    }
    InteractionDecision::Interaction(notice)
}

#[cfg(test)]
#[path = "agent_routing_tests.rs"]
mod tests;
