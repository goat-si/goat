//! Event routing, mirroring `routing.ts` in the Slack helper.

use super::agent_routing::{
    AgentSessionStoppedNotice, SurfaceOpenedNotice, parse_agent_session_stopped,
    parse_assistant_thread_started, parse_messages_tab_opened,
};
use super::attachments::{
    AttachmentPolicy, RejectedAttachment, SanitizedAttachment, filter_slack_attachments,
    parse_slack_files,
};
use super::validate::{is_emoji_name, is_slack_event_id, is_slack_id, is_slack_ts, js_trim};
use serde::Serialize;
use serde_json::{Map, Number, Value};
use std::collections::HashSet;

/// Settings used by `routeSlackEvent`.
#[derive(Debug, Clone, Default)]
pub struct RoutingConfig {
    /// Bot user ID.
    pub bot_user_id: String,
    /// Workspace ID.
    pub team_id: String,
    /// Restrict channels to the allowlist.
    pub channel_scope_listed: bool,
    /// Allowed channel IDs.
    pub allowed_channel_ids: HashSet<String>,
    /// Attachment policy.
    pub attachment_policy: AttachmentPolicy,
    /// Permit external users.
    pub allow_external_users: bool,
}
/// Reply address from `SlackReplyAddress`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyAddress {
    /// Channel ID.
    pub channel_id: String,
    /// Thread timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Workspace ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// Broadcast reply flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_broadcast: Option<bool>,
}
/// Deduplication fields from `SlackInboundDedupMetadata`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DedupMetadata {
    /// Event ID.
    pub event_id: String,
    /// Optional client message ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    /// Message timestamp.
    pub message_ts: String,
    /// Thread timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Channel ID.
    pub channel_id: String,
    /// User ID.
    pub user_id: String,
    /// Workspace ID.
    pub team_id: String,
    /// Stable message key.
    pub message_key: String,
    /// Event deduplication key.
    pub dedupe_key: String,
    /// Conversation key.
    pub conversation_key: String,
}
/// Routed message from `routeSlackEvent`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutedMessage {
    /// Message key.
    pub message_key: String,
    /// Whether this is a direct message.
    pub is_direct_message: bool,
    /// Inbound surface.
    pub surface: &'static str,
    /// Cleaned text.
    pub text: String,
    /// Original or rich text fallback.
    pub raw_text: String,
    /// Reply destination.
    pub reply_address: ReplyAddress,
    /// Deduplication data.
    pub dedup: DedupMetadata,
    /// Accepted attachments.
    pub attachments: Vec<SanitizedAttachment>,
    /// Rejected attachments.
    pub rejected_attachments: Vec<RejectedAttachment>,
}
/// An authenticated reaction to a Slack message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedReaction {
    pub team_id: String,
    pub channel_id: String,
    pub item_ts: String,
    pub user_id: String,
    pub reaction: String,
}
/// Decision from `routeSlackEvent`.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // -- one short-lived decision per envelope, never stored or queued
pub enum RoutingDecision {
    /// Routed message.
    Route(RoutedMessage),
    /// Authenticated channel message that ordinary chat routing does not track.
    AppEventOnly(RoutedMessage),
    /// Authenticated message reaction for app-event routing only.
    ReactionAdded(RoutedReaction),
    /// Workspace authorization revocation.
    Revocation {
        /// Revocation kind.
        kind: &'static str,
        /// Optional event time.
        event_time: Option<Number>,
    },
    /// Agent session stopped.
    AgentSessionStopped(AgentSessionStoppedNotice),
    /// Agent surface opened.
    SurfaceOpened(SurfaceOpenedNotice),
    /// Ignored event reason.
    Ignore(&'static str),
}
fn s<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)?.as_str()
}
/// Mirrors `containsBotMention` in `routing.ts`.
pub fn contains_bot_mention(text: &str, bot_user_id: &str) -> bool {
    if bot_user_id.is_empty() {
        return false;
    }
    let pattern = format!(r"<@{}(?:\|[^>]*)?>", regex::escape(bot_user_id));
    regex::Regex::new(&pattern).is_ok_and(|r| r.is_match(text))
}
/// Mirrors `stripBotMention` in `routing.ts`.
pub fn strip_bot_mention(text: &str, bot_user_id: &str) -> String {
    if bot_user_id.is_empty() {
        return js_trim(text).into();
    }
    let pattern = format!(r"<@{}(?:\|[^>]*)?>", regex::escape(bot_user_id));
    // A failed dynamic pattern leaves the input intact rather than discarding it.
    let replaced = regex::Regex::new(&pattern).map_or_else(
        |_| text.to_owned(),
        |r| r.replace_all(text, " ").into_owned(),
    );
    let mut out = String::new();
    let mut whitespace = false;
    for c in replaced.chars() {
        if c == ' ' || c == '\t' {
            whitespace = true;
        } else if c == '\n' {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push('\n');
            whitespace = false;
        } else {
            if whitespace && !out.ends_with('\n') {
                out.push(' ');
            }
            whitespace = false;
            out.push(c);
        }
    }
    js_trim(&out).into()
}
fn elements(v: &Value) -> &[Value] {
    v.get("elements")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}
fn leaf(v: &Value) -> String {
    let field = |key| v.get(key).and_then(Value::as_str).unwrap_or_default();
    match field("type") {
        "text" => field("text").into(),
        "link" => {
            let text = field("text");
            if text.is_empty() {
                field("url").into()
            } else {
                text.into()
            }
        }
        "user" if is_slack_id(field("user_id")) => format!("<@{}>", field("user_id")),
        "channel" if is_slack_id(field("channel_id")) => format!("<#{}>", field("channel_id")),
        "emoji" if is_emoji_name(field("name")) => format!(":{}:", field("name")),
        _ => String::new(),
    }
}
fn walk(v: &Value, depth: usize, nodes: &mut usize, lines: &mut Vec<String>) {
    if depth > 4 {
        return;
    }
    if v.get("type").and_then(Value::as_str) == Some("rich_text_list") {
        for item in elements(v) {
            walk(item, depth + 1, nodes, lines);
        }
    } else {
        let mut line = String::new();
        for child in elements(v) {
            *nodes += 1;
            if *nodes > 2000 {
                break;
            }
            line.push_str(&leaf(child));
        }
        lines.push(line);
    }
}
fn rich_text(blocks: Option<&Value>) -> String {
    let mut nodes = 0;
    let mut lines = Vec::new();
    for block in blocks.and_then(Value::as_array).into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("rich_text") {
            continue;
        }
        for element in elements(block) {
            walk(element, 0, &mut nodes, &mut lines);
        }
        if nodes > 2000 {
            break;
        }
    }
    let mut units = 0;
    lines
        .join("\n")
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 8000
        })
        .collect()
}
/// Mirrors `routeSlackEvent` in `routing.ts`.
pub fn route_slack_event(
    payload: &Value,
    config: &RoutingConfig,
    tracked_thread_keys: &HashSet<String>,
) -> RoutingDecision {
    let expected = js_trim(&config.team_id);
    if !is_slack_id(expected) {
        return RoutingDecision::Ignore("missing_expected_team");
    }
    let Some(callback) = payload
        .as_object()
        .filter(|v| s(v, "type") == Some("event_callback"))
    else {
        return RoutingDecision::Ignore("not_event_callback");
    };
    let Some(team) = s(callback, "team_id").filter(|v| !js_trim(v).is_empty()) else {
        return RoutingDecision::Ignore("missing_team_id");
    };
    let Some((event_id, event)) = s(callback, "event_id")
        .filter(|v| is_slack_event_id(v))
        .zip(callback.get("event").and_then(Value::as_object))
        .filter(|_| is_slack_id(team))
    else {
        return RoutingDecision::Ignore("malformed");
    };
    if team != expected {
        return RoutingDecision::Ignore("team_mismatch");
    }
    let event_type = s(event, "type");
    if event_type == Some("app_uninstalled") || event_type == Some("tokens_revoked") {
        if event_type == Some("tokens_revoked")
            && !event
                .get("tokens")
                .and_then(|t| t.get("bot"))
                .and_then(Value::as_array)
                .is_some_and(|v| v.iter().any(|id| id.as_str() == Some(&config.bot_user_id)))
        {
            return RoutingDecision::Ignore("unsupported_event");
        }
        let event_time = callback
            .get("event_time")
            .and_then(Value::as_number)
            .filter(|n| n.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0))
            .cloned();
        return RoutingDecision::Revocation {
            kind: if event_type == Some("app_uninstalled") {
                "app_uninstalled"
            } else {
                "tokens_revoked"
            },
            event_time,
        };
    }
    if event_type == Some("agent_session_stopped") {
        return parse_agent_session_stopped(event, team, event_id).map_or(
            RoutingDecision::Ignore("malformed"),
            RoutingDecision::AgentSessionStopped,
        );
    }
    if event_type == Some("app_home_opened") {
        if s(event, "tab") != Some("messages") {
            return RoutingDecision::Ignore("unsupported_event");
        }
        return parse_messages_tab_opened(event, team, event_id).map_or(
            RoutingDecision::Ignore("malformed"),
            RoutingDecision::SurfaceOpened,
        );
    }
    if event_type == Some("assistant_thread_started") {
        return parse_assistant_thread_started(event, team, event_id).map_or(
            RoutingDecision::Ignore("malformed"),
            RoutingDecision::SurfaceOpened,
        );
    }
    if event_type == Some("reaction_added") {
        let user = s(event, "user");
        if user == Some(&config.bot_user_id) {
            return RoutingDecision::Ignore("own_bot");
        }
        let Some(user) = user else {
            return RoutingDecision::Ignore("missing_user");
        };
        if !config.allow_external_users
            && ["user_team", "team", "source_team"]
                .iter()
                .any(|key| s(event, key).is_some_and(|v| v != team))
        {
            return RoutingDecision::Ignore("external_user");
        }
        let Some(item) = event.get("item").and_then(Value::as_object) else {
            return RoutingDecision::Ignore("malformed");
        };
        if s(item, "type") != Some("message") {
            return RoutingDecision::Ignore("unsupported_event");
        }
        let Some(((channel, item_ts), reaction)) = s(item, "channel")
            .filter(|v| is_slack_id(v))
            .zip(s(item, "ts").filter(|v| is_slack_ts(v)))
            .zip(s(event, "reaction").filter(|v| is_emoji_name(v)))
            .filter(|_| is_slack_id(user))
        else {
            return RoutingDecision::Ignore("malformed");
        };
        let dm = channel.starts_with('D');
        if !crate::channel_scope::channel_in_scope(
            config.channel_scope_listed,
            &config.allowed_channel_ids,
            dm,
            channel,
            None,
        ) {
            return RoutingDecision::Ignore("channel_not_allowed");
        }
        return RoutingDecision::ReactionAdded(RoutedReaction {
            team_id: team.into(),
            channel_id: channel.into(),
            item_ts: item_ts.into(),
            user_id: user.into(),
            reaction: reaction.into(),
        });
    }
    if event_type != Some("message") && event_type != Some("app_mention") {
        return RoutingDecision::Ignore("unsupported_event");
    }
    let subtype = s(event, "subtype");
    let user = s(event, "user");
    if user == Some(&config.bot_user_id) {
        return RoutingDecision::Ignore("own_bot");
    }
    if event.contains_key("bot_id")
        || event.contains_key("bot_profile")
        || event.contains_key("app_id")
        || subtype == Some("bot_message")
    {
        return RoutingDecision::Ignore("bot_message");
    }
    if subtype.is_some_and(|v| v != "file_share") {
        return RoutingDecision::Ignore("ignored_subtype");
    }
    if event.get("hidden") == Some(&Value::Bool(true)) {
        return RoutingDecision::Ignore("hidden");
    }
    let Some(user) = user else {
        return RoutingDecision::Ignore("missing_user");
    };
    if !config.allow_external_users
        && ["user_team", "team", "source_team"]
            .iter()
            .any(|key| s(event, key).is_some_and(|v| v != team))
    {
        return RoutingDecision::Ignore("external_user");
    }
    let Some((channel, ts)) = s(event, "channel")
        .filter(|v| is_slack_id(v))
        .zip(s(event, "ts").filter(|v| is_slack_ts(v)))
        .filter(|_| is_slack_id(user))
    else {
        return RoutingDecision::Ignore("malformed");
    };
    let thread = s(event, "thread_ts");
    if thread.is_some_and(|v| !is_slack_ts(v)) {
        return RoutingDecision::Ignore("malformed");
    }
    let raw = s(event, "text")
        .filter(|v| !js_trim(v).is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| rich_text(event.get("blocks")));
    let dm = s(event, "channel_type") == Some("im");
    if !crate::channel_scope::channel_in_scope(
        config.channel_scope_listed,
        &config.allowed_channel_ids,
        dm,
        channel,
        None,
    ) {
        return RoutingDecision::Ignore("channel_not_allowed");
    }
    if !dm && event_type == Some("message") && contains_bot_mention(&raw, &config.bot_user_id) {
        return RoutingDecision::Ignore("handled_by_app_mention");
    }
    let tracked = thread.is_some_and(|t| {
        tracked_thread_keys.contains(&format!("{channel}:{t}"))
            || tracked_thread_keys.contains(&format!("{team}:{channel}:{t}"))
    });
    let (surface, reply_thread, app_event_only) = if dm {
        ("dm", thread, false)
    } else if event_type == Some("app_mention") {
        ("mention", Some(thread.unwrap_or(ts)), false)
    } else if tracked {
        ("thread", thread, false)
    } else {
        ("channel", thread, true)
    };
    let text = strip_bot_mention(&raw, &config.bot_user_id);
    let files = event
        .get("files")
        .map(parse_slack_files)
        .unwrap_or_default();
    let attachments = filter_slack_attachments(&files, &config.attachment_policy);
    if text.is_empty() && attachments.accepted.is_empty() {
        return RoutingDecision::Ignore("empty");
    }
    let message_key = format!("{team}:{channel}:{ts}");
    let routed = RoutedMessage {
        message_key: message_key.clone(),
        is_direct_message: dm,
        surface,
        text,
        raw_text: raw,
        reply_address: ReplyAddress {
            channel_id: channel.into(),
            thread_ts: reply_thread.map(str::to_owned),
            team_id: Some(team.into()),
            reply_broadcast: None,
        },
        dedup: DedupMetadata {
            event_id: event_id.into(),
            client_msg_id: s(event, "client_msg_id")
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            message_ts: ts.into(),
            thread_ts: thread.map(str::to_owned),
            channel_id: channel.into(),
            user_id: user.into(),
            team_id: team.into(),
            message_key,
            dedupe_key: format!("{team}:{event_id}"),
            conversation_key: format!("{team}:{channel}:{}", thread.unwrap_or(ts)),
        },
        attachments: attachments.accepted,
        rejected_attachments: attachments.rejected,
    };
    if app_event_only {
        RoutingDecision::AppEventOnly(routed)
    } else {
        RoutingDecision::Route(routed)
    }
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
