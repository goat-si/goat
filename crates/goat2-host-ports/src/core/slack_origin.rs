//! Channel routing follows the accepted input even when the sender is unlinked.
//! A capability walk may stop at the first untrusted edge, before it sees that input.

use goat2_contracts::{
    DISCORD_CONVERSATION_THREAD_PREFIX, InputSource, LogEvent, SIDECAR_CONVERSATION_THREAD_PREFIX,
    SLACK_CONVERSATION_THREAD_PREFIX, TELEGRAM_CONVERSATION_THREAD_PREFIX, ThreadId,
    is_external_channel_thread_id,
};
use goat2_host_channels::provenance::{ExternalPlatform, ReadTools, ReplyDelivery};
use goat2_host_channels::slack::SlackChannelManager;
use goat2_host_store::ThreadStore;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub enum SlackOrigin {
    Local,
    Conversation(Box<InputSource>),
    Denied,
}

/// The external conversation a thread belongs to, on any platform.
#[derive(Debug, PartialEq)]
pub enum ChannelOrigin {
    Local,
    External {
        /// The latest accepted message of the conversation.
        source: Box<InputSource>,
        /// The conversation is a parent's (or the thread this one was launched, forked or opened
        /// from), so this thread's answers do not go to its room.
        inherited: bool,
    },
    Denied,
}

impl ChannelOrigin {
    /// The session rule of a thread in an external conversation; None for every other thread, so
    /// an external or mixed thread never inherits the owner's workspace rule from here.
    pub fn session_rule(
        &self,
        slack: &[&SlackChannelManager],
        read_tools: ReadTools,
    ) -> Option<String> {
        let Self::External { source, inherited } = self else {
            return None;
        };
        let delivery = if *inherited {
            ReplyDelivery::Inherited
        } else {
            ReplyDelivery::Automatic
        };
        goat2_host_channels::agent_rule::conversation_session_rule(
            source, slack, read_tools, delivery,
        )
    }
}

/// Resolves the external conversation of a thread from its lineage. The latest accepted message
/// supplies the reply target: neither a tool argument nor a parent from a second conversation can
/// replace it. Fails closed (`Denied`) on a mixed lineage, a remote launch, or an external thread
/// without a valid accepted message.
pub fn resolve_channel_origin(store: &dyn ThreadStore, thread: &ThreadId) -> ChannelOrigin {
    let mut pending = vec![thread.clone()];
    let mut seen = HashSet::new();
    let mut found: Option<(InputSource, ConversationKey, bool)> = None;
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
            if found.is_some() {
                return ChannelOrigin::Denied;
            }
            let Ok(lines) = store.read_after(&id, 0) else {
                return ChannelOrigin::Denied;
            };
            for line in lines {
                let LogEvent::InputAccepted(input) = line.event else {
                    continue;
                };
                let Some(prefix) = conversation_prefix(&input.from) else {
                    continue;
                };
                let Some(key) = conversation_key(&input.from) else {
                    return ChannelOrigin::Denied;
                };
                if !id.as_str().starts_with(prefix)
                    || found.as_ref().is_some_and(|(_, known, _)| *known != key)
                {
                    return ChannelOrigin::Denied;
                }
                found = Some((input.from, key, id != *thread));
            }
            if found.is_none() {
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
    found.map_or(ChannelOrigin::Local, |(source, _, inherited)| {
        ChannelOrigin::External {
            source: Box::new(source),
            inherited,
        }
    })
}

/// The Slack conversation the `slack.*` tools of a thread are bound to.
pub fn resolve(store: &dyn ThreadStore, thread: &ThreadId) -> SlackOrigin {
    let source = match resolve_channel_origin(store, thread) {
        ChannelOrigin::Local => return SlackOrigin::Local,
        ChannelOrigin::Denied => return SlackOrigin::Denied,
        ChannelOrigin::External { source, .. } => source,
    };
    match *source {
        InputSource::Slack { .. } => SlackOrigin::Conversation(source),
        InputSource::Discord { .. }
        | InputSource::Telegram { .. }
        | InputSource::Sidecar { .. }
        | InputSource::User
        | InputSource::Child { .. }
        | InputSource::System => SlackOrigin::Denied,
    }
}

/// The thread id prefix of the platform's conversations; None for an input from inside GOAT.
fn conversation_prefix(source: &InputSource) -> Option<&'static str> {
    match source {
        InputSource::User | InputSource::Child { .. } | InputSource::System => None,
        InputSource::Slack { .. } => Some(SLACK_CONVERSATION_THREAD_PREFIX),
        InputSource::Discord { .. } => Some(DISCORD_CONVERSATION_THREAD_PREFIX),
        InputSource::Telegram { .. } => Some(TELEGRAM_CONVERSATION_THREAD_PREFIX),
        InputSource::Sidecar { .. } => Some(SIDECAR_CONVERSATION_THREAD_PREFIX),
    }
}

/// What two messages of one external conversation have in common.
#[derive(Debug, PartialEq)]
struct ConversationKey {
    platform: ExternalPlatform,
    parts: Vec<Option<String>>,
}

/// None when the source names no complete conversation, or is not external.
fn conversation_key(source: &InputSource) -> Option<ConversationKey> {
    let key = |platform, required: &[&String], parts: Vec<Option<&String>>| {
        required
            .iter()
            .all(|id| !id.trim().is_empty())
            .then(|| ConversationKey {
                platform,
                parts: parts.into_iter().map(|p| p.cloned()).collect(),
            })
    };
    match source {
        InputSource::User | InputSource::Child { .. } | InputSource::System => None,
        InputSource::Slack {
            connection_id,
            team_id,
            channel_id,
            user_id,
            reply_address,
            ..
        } => {
            let same_room = reply_address.channel_id == *channel_id
                && reply_address
                    .team_id
                    .as_ref()
                    .is_none_or(|team| team == team_id);
            // A direct message is one person's conversation; a channel is everyone's.
            let person = channel_id.starts_with('D').then_some(user_id);
            same_room
                .then(|| {
                    key(
                        ExternalPlatform::Slack,
                        &[connection_id, team_id, channel_id, user_id],
                        vec![Some(connection_id), Some(team_id), Some(channel_id), person],
                    )
                })
                .flatten()
        }
        InputSource::Discord {
            connection_id,
            guild_id,
            channel_id,
            user_id,
            ..
        } => key(
            ExternalPlatform::Discord,
            &[connection_id, channel_id, user_id],
            vec![
                Some(connection_id),
                guild_id.as_ref(),
                Some(channel_id),
                guild_id.is_none().then_some(user_id),
            ],
        ),
        InputSource::Telegram {
            connection_id,
            chat_id,
            message_thread_id,
            user_id,
            ..
        } => key(
            ExternalPlatform::Telegram,
            &[connection_id, chat_id, user_id],
            vec![
                Some(connection_id),
                Some(chat_id),
                message_thread_id.as_ref(),
            ],
        ),
        InputSource::Sidecar {
            slot_id,
            sender_id,
            conversation_id,
            ..
        } => key(
            ExternalPlatform::Sidecar,
            &[slot_id, sender_id],
            vec![
                Some(slot_id),
                conversation_id.as_ref(),
                conversation_id.is_none().then_some(sender_id),
            ],
        ),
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
