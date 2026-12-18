//! Slack routing follows the accepted input even when the sender is unlinked.
//! A capability walk may stop at the first untrusted edge, before it sees that input.

use goat2_contracts::{
    InputSource, LogEvent, SLACK_CONVERSATION_THREAD_PREFIX, ThreadId,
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
