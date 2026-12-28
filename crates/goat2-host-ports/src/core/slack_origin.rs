//! Slack routing follows the accepted input even when the sender is unlinked.
//! A capability walk may stop at the first untrusted edge, before it sees that input.

use goat2_contracts::{
    DISCORD_CONVERSATION_THREAD_PREFIX, InputSource, LogEvent, SIDECAR_CONVERSATION_THREAD_PREFIX,
    SLACK_CONVERSATION_THREAD_PREFIX, TELEGRAM_CONVERSATION_THREAD_PREFIX, ThreadId,
    is_external_channel_thread_id,
};
use goat2_host_store::ThreadStore;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub enum SlackOrigin {
    Local,
    Conversation(Box<InputSource>),
    Denied,
}

/// Platform-neutral external channel origin for session rules (Slack, Discord, Telegram, sidecar,
/// and any future external `InputSource` variant).
#[derive(Debug, PartialEq)]
pub enum ChannelOrigin {
    Local,
    External(Box<InputSource>),
    Denied,
}

impl ChannelOrigin {
    pub fn source(&self) -> Option<&InputSource> {
        match self {
            Self::External(source) => Some(source),
            Self::Local | Self::Denied => None,
        }
    }
}

/// Computes the session channel rule from the resolved channel origin (returning `None` on
/// `Denied` so an external or mixed thread never inherits owner workspace rules).
pub fn channel_session_rule(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    slack: Option<goat2_host_channels::slack::tools::SlackToolRuntime<'_>>,
    channels: Option<&goat2_host_channels::unified_manager::UnifiedBotChannelsManager>,
    access: goat2_host_channels::provenance::ChannelCallerAccess,
) -> Option<String> {
    match resolve_channel_origin(store, thread) {
        ChannelOrigin::Denied => None,
        origin => goat2_host_channels::agent_rule::session_rule_with_access(
            slack,
            channels,
            origin.source(),
            access,
        ),
    }
}

/// Resolves the latest accepted external channel input for a thread across all external messaging
/// platforms. Fails closed (`Denied`) if lineage mixes platforms/conversations or an external
/// channel thread has no valid accepted input.
pub fn resolve_channel_origin(store: &dyn ThreadStore, thread: &ThreadId) -> ChannelOrigin {
    let mut pending = vec![thread.clone()];
    let mut seen = HashSet::new();
    let mut source: Option<InputSource> = None;
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(card) = store.card(&id) else {
            return ChannelOrigin::Denied;
        };
        if seen.len() > 1024 {
            return ChannelOrigin::Denied;
        }
        if is_external_channel_thread_id(id.as_str()) {
            if source.is_some() {
                return ChannelOrigin::Denied;
            }
            let Ok(lines) = store.read_after(&id, 0) else {
                return ChannelOrigin::Denied;
            };
            for line in lines {
                if let LogEvent::InputAccepted(input) = line.event {
                    match input.from {
                        InputSource::User | InputSource::Child { .. } | InputSource::System => {}
                        ref ext @ (InputSource::Slack { .. }
                        | InputSource::Discord { .. }
                        | InputSource::Telegram { .. }
                        | InputSource::Sidecar { .. }) => {
                            if !prefix_matches_source(id.as_str(), ext)
                                || !same_external_conversation(source.as_ref(), ext)
                            {
                                return ChannelOrigin::Denied;
                            }
                            source = Some(ext.clone());
                        }
                    }
                }
            }
            if source.is_none() {
                return ChannelOrigin::Denied;
            }
        }
        if let Some(parent) = card.parent {
            pending.push(parent.thread_id);
        }
        if let Some(launch) = card.launched_by {
            if launch.environment_id.is_some() {
                return ChannelOrigin::Denied;
            }
            pending.push(ThreadId::new(launch.thread_id.as_str()));
        }
        pending.extend(card.side_chat_of);
        pending.extend(card.forked_from.map(|f| f.thread_id));
    }
    source.map_or(ChannelOrigin::Local, |s| {
        ChannelOrigin::External(Box::new(s))
    })
}

fn prefix_matches_source(thread_id: &str, source: &InputSource) -> bool {
    match source {
        InputSource::User | InputSource::Child { .. } | InputSource::System => false,
        InputSource::Slack { .. } => thread_id.starts_with(SLACK_CONVERSATION_THREAD_PREFIX),
        InputSource::Discord { .. } => thread_id.starts_with(DISCORD_CONVERSATION_THREAD_PREFIX),
        InputSource::Telegram { .. } => thread_id.starts_with(TELEGRAM_CONVERSATION_THREAD_PREFIX),
        InputSource::Sidecar { .. } => thread_id.starts_with(SIDECAR_CONVERSATION_THREAD_PREFIX),
    }
}

fn same_external_conversation(previous: Option<&InputSource>, input: &InputSource) -> bool {
    match input {
        InputSource::User | InputSource::Child { .. } | InputSource::System => false,
        InputSource::Slack { .. } => same_conversation(previous, input),
        InputSource::Discord {
            connection_id,
            guild_id,
            channel_id,
            user_id,
            ..
        } => {
            if [connection_id, channel_id, user_id]
                .iter()
                .any(|s| s.trim().is_empty())
            {
                return false;
            }
            match previous {
                None => true,
                Some(InputSource::Discord {
                    connection_id: prev_conn,
                    guild_id: prev_guild,
                    channel_id: prev_channel,
                    user_id: prev_user,
                    ..
                }) => {
                    prev_conn == connection_id
                        && prev_guild == guild_id
                        && prev_channel == channel_id
                        && (guild_id.is_some() || prev_user == user_id)
                }
                Some(_) => false,
            }
        }
        InputSource::Telegram {
            connection_id,
            chat_id,
            message_thread_id,
            user_id,
            ..
        } => {
            if [connection_id, chat_id, user_id]
                .iter()
                .any(|s| s.trim().is_empty())
            {
                return false;
            }
            match previous {
                None => true,
                Some(InputSource::Telegram {
                    connection_id: prev_conn,
                    chat_id: prev_chat,
                    message_thread_id: prev_thread,
                    ..
                }) => {
                    prev_conn == connection_id
                        && prev_chat == chat_id
                        && prev_thread == message_thread_id
                }
                Some(_) => false,
            }
        }
        InputSource::Sidecar {
            slot_id,
            sender_id,
            conversation_id,
            ..
        } => {
            if [slot_id, sender_id].iter().any(|s| s.trim().is_empty()) {
                return false;
            }
            match previous {
                None => true,
                Some(InputSource::Sidecar {
                    slot_id: prev_slot,
                    sender_id: prev_sender,
                    conversation_id: prev_conv,
                    ..
                }) => {
                    prev_slot == slot_id
                        && prev_conv == conversation_id
                        && (conversation_id.is_some() || prev_sender == sender_id)
                }
                Some(_) => false,
            }
        }
    }
}

/// The latest accepted Slack message supplies the reply target. Neither a tool
/// argument nor a parent from a second conversation can replace that binding.
pub fn resolve(store: &dyn ThreadStore, thread: &ThreadId) -> SlackOrigin {
    let mut pending = vec![thread.clone()];
    let mut seen = HashSet::new();
    let mut source = None;
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(card) = store.card(&id) else {
            return SlackOrigin::Denied;
        };
        if seen.len() > 1024 {
            return SlackOrigin::Denied;
        }
        if is_external_channel_thread_id(id.as_str()) {
            if !id.as_str().starts_with(SLACK_CONVERSATION_THREAD_PREFIX) || source.is_some() {
                return SlackOrigin::Denied;
            }
            let Ok(lines) = store.read_after(&id, 0) else {
                return SlackOrigin::Denied;
            };
            for line in lines {
                if let LogEvent::InputAccepted(input) = line.event {
                    match input.from {
                        slack @ InputSource::Slack { .. } => {
                            if !same_conversation(source.as_ref(), &slack) {
                                return SlackOrigin::Denied;
                            }
                            source = Some(slack);
                        }
                        InputSource::Discord { .. }
                        | InputSource::Telegram { .. }
                        | InputSource::Sidecar { .. } => {
                            return SlackOrigin::Denied;
                        }
                        _ => {}
                    }
                }
            }
            if source.is_none() {
                return SlackOrigin::Denied;
            }
        }
        if let Some(parent) = card.parent {
            pending.push(parent.thread_id);
        }
        if let Some(launch) = card.launched_by {
            if launch.environment_id.is_some() {
                return SlackOrigin::Denied;
            }
            pending.push(ThreadId::new(launch.thread_id.as_str()));
        }
        pending.extend(card.side_chat_of);
        pending.extend(card.forked_from.map(|f| f.thread_id));
    }
    source.map_or(SlackOrigin::Local, |s| {
        SlackOrigin::Conversation(Box::new(s))
    })
}

fn same_conversation(previous: Option<&InputSource>, input: &InputSource) -> bool {
    let InputSource::Slack {
        connection_id,
        team_id,
        channel_id,
        user_id,
        reply_address,
        ..
    } = input
    else {
        return false;
    };
    if [connection_id, team_id, channel_id, user_id]
        .iter()
        .any(|s| s.trim().is_empty())
        || reply_address.channel_id != *channel_id
        || reply_address
            .team_id
            .as_ref()
            .is_some_and(|team| team != team_id)
    {
        return false;
    }
    match previous {
        None => true,
        Some(InputSource::Slack {
            connection_id: conn,
            team_id: team,
            channel_id: channel,
            user_id: user,
            ..
        }) => {
            conn == connection_id
                && team == team_id
                && channel == channel_id
                && (!channel_id.starts_with('D') || user_id == user)
        }
        _ => false,
    }
}

impl SlackOrigin {
    pub fn source(&self) -> Option<&InputSource> {
        match self {
            Self::Conversation(source) => Some(source),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, InputAccepted, InputId, InputMode, ModelSelection,
        ReplyAddress, RuntimeMode, ThreadCreated, ThreadKind,
    };
    use goat2_host_store::LaneAStore;

    fn accepted(id: &str, from: InputSource) -> LogEvent {
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new(id),
            from,
            mode: InputMode::Followup,
            text: "hello".into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: format!("req-{id}"),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        })
    }

    #[test]
    fn sidecar_input_denies_slack_origin_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let tid = ThreadId::new("thr_slack_sidecar_origin");
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "sidecar origin".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    bot_work_kind: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-5".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::ApprovalRequired,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        store
            .append(
                &tid,
                vec![
                    accepted(
                        "in_slack",
                        InputSource::Slack {
                            connection_id: "slack-1".into(),
                            team_id: "team-1".into(),
                            team_name: None,
                            channel_id: "channel-1".into(),
                            channel_name: None,
                            user_id: "user-1".into(),
                            user_name: None,
                            is_direct_message: Some(false),
                            thread_ts: None,
                            message_ts: "1700000000.000100".into(),
                            reply_address: ReplyAddress {
                                channel_id: "channel-1".into(),
                                thread_ts: None,
                                team_id: Some("team-1".into()),
                                reply_broadcast: false,
                            },
                        },
                    ),
                    accepted(
                        "in_sidecar",
                        InputSource::Sidecar {
                            slot_id: "relay-1".into(),
                            slot_name: None,
                            platform_name: None,
                            sender_id: "sender-1".into(),
                            sender_name: None,
                            conversation_id: Some("conversation-1".into()),
                            room_name: None,
                            is_direct_message: None,
                            event_key: "event-1".into(),
                        },
                    ),
                ],
            )
            .unwrap();

        assert_eq!(resolve(&store, &tid), SlackOrigin::Denied);
    }
}
