//! Telegram conversations in SQLite do not identify the Telegram bot that admitted
//! them. Only a durable input in this connection generation or an explicit binding
//! establishes tool authority. Never recover that authority from the GOAT log.
use super::manager::StoredTelegramConnection;
use super::{
    AcceptedTelegramInput, TelegramChannelManager, build_conversation_key,
    normalize_message_thread_id, parse_chat_id, parse_reply_to_message_id,
};
use crate::channel_scope::channel_in_scope;
use goat2_contracts::{ChannelConnectionMode, ChannelScope, InputSource};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug)]
pub(super) struct ToolSession {
    pub id: Uuid,
    recent: Mutex<VecDeque<Recent>>,
}

impl Default for ToolSession {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            recent: Mutex::default(),
        }
    }
}

struct Recent {
    target: Target,
    id: i64,
    sender: String,
    text: String,
}

impl std::fmt::Debug for Recent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recent(<redacted>)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Target {
    pub chat: i64,
    pub topic: Option<i64>,
}

impl Target {
    pub fn parse(chat: &str, topic: Option<i64>) -> Option<Self> {
        let id = parse_chat_id(chat).ok()?;
        (id.to_string() == chat).then_some(Self {
            chat: id,
            topic: normalize_message_thread_id(topic),
        })
    }
    fn key(self) -> String {
        build_conversation_key(&self.chat.to_string(), self.topic)
    }
    fn scope(raw: &str) -> Option<Self> {
        match raw.trim().split_once(":topic:") {
            Some((chat, t)) => {
                let target = Self::parse(chat, Some(parse_reply_to_message_id(t).ok()?))?;
                (target.key() == raw.trim()).then_some(target)
            }
            None => Self::parse(raw.trim(), None),
        }
    }
}

impl TelegramChannelManager {
    /// The host calls this only after durable delivery. A delayed completion from
    /// before removal, rebinding or a routing edit cannot populate the new session.
    pub fn record_tool_input(&self, acc: &AcceptedTelegramInput) {
        let InputSource::Telegram {
            connection_id,
            chat_id,
            message_thread_id,
            user_id,
            message_id,
            ..
        } = &acc.input_source
        else {
            return;
        };
        let Some(target) = Target::parse(chat_id, acc.normalized_message_thread_id) else {
            return;
        };
        let Ok(id) = parse_reply_to_message_id(message_id) else {
            return;
        };
        if connection_id != &acc.connection_id
            || target.key() != acc.conversation_key
            || target.topic.map(|n| n.to_string()) != *message_thread_id
            || acc.dedup_keys.callback_query_id.is_some()
        {
            return;
        }
        let map = self.connections.lock().unwrap_or_else(|p| p.into_inner());
        let Some(c) = map.get(connection_id) else {
            return;
        };
        if !c.persisted.enabled || c.tools.id != acc.tool_session_id || !c.in_tool_scope(target) {
            return;
        }
        let mut recent = c.tools.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent.retain(|row| row.target.chat != target.chat || row.id != id);
        recent.push_front(Recent {
            target,
            id,
            sender: user_id.chars().take(64).collect(),
            text: acc.text.chars().take(4096).collect(),
        });
        recent.truncate(256);
    }
}

impl StoredTelegramConnection {
    fn in_tool_scope(&self, target: Target) -> bool {
        let c = &self.persisted;
        let chat = target.chat.to_string();
        if c.mode == ChannelConnectionMode::OAuthManaged && c.chat_id.as_deref() != Some(&chat) {
            return false;
        }
        channel_in_scope(
            c.channel_scope == ChannelScope::Listed,
            &c.allowed_scope_ids,
            false,
            &chat,
            Some(&target.key()),
        )
    }

    fn bound(&self, target: Target) -> bool {
        let c = &self.persisted;
        if c.mode == ChannelConnectionMode::OAuthManaged {
            return c.chat_id.as_deref() == Some(&target.chat.to_string());
        }
        c.bot_bindings
            .iter()
            .filter_map(|b| Target::scope(&b.scope_id))
            .any(|bound| bound.chat == target.chat && (bound.topic.is_none() || bound == target))
    }

    pub fn permits(&self, target: Target, message: Option<i64>) -> bool {
        if !self.in_tool_scope(target) {
            return false;
        }
        let recent = self.tools.recent.lock().unwrap_or_else(|p| p.into_inner());
        let known = |t| self.bound(t) || recent.iter().any(|row| row.target == t);
        if !known(target) {
            return false;
        }
        // Telegram reactions have no topic parameter. A caller-provided topic
        // cannot prove where an arbitrary reply or reaction will land.
        let root = Target {
            topic: None,
            ..target
        };
        message.is_none_or(|id| {
            (self.in_tool_scope(root) && known(root))
                || recent
                    .iter()
                    .any(|row| row.target == target && row.id == id)
        })
    }

    pub fn tool_chats(&self) -> Value {
        let c = &self.persisted;
        let mut targets = BTreeSet::new();
        if c.mode == ChannelConnectionMode::OAuthManaged
            && let Some(t) = c.chat_id.as_deref().and_then(Target::scope)
        {
            targets.insert(t);
        }
        targets.extend(
            c.bot_bindings
                .iter()
                .filter_map(|b| Target::scope(&b.scope_id)),
        );
        if c.channel_scope == ChannelScope::Listed {
            targets.extend(
                c.allowed_scope_ids
                    .iter()
                    .filter_map(|id| Target::scope(id)),
            );
        }
        targets.extend(
            self.tools
                .recent
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .map(|row| row.target),
        );
        let chats = targets
            .into_iter()
            .filter(|&t| self.permits(t, None))
            .take(256)
            .map(|t| {
                let title = if t.topic.is_none() && c.mode == ChannelConnectionMode::OAuthManaged {
                    c.chat_title.as_deref()
                } else {
                    None
                };
                json!({"chatId":t.chat.to_string(),"messageThreadId":t.topic,"title":title})
            })
            .collect::<Vec<_>>();
        json!({"connectionId":c.connection_id,"chats":chats})
    }

    pub fn tool_history(&self, target: Target, limit: usize) -> Value {
        let recent = self.tools.recent.lock().unwrap_or_else(|p| p.into_inner());
        let messages = recent
            .iter()
            .filter(|row| row.target == target)
            .take(limit)
            .map(|row| json!({"messageId":row.id,"userId":row.sender,"text":row.text}))
            .collect::<Vec<_>>();
        json!({"connectionId":self.persisted.connection_id,"chatId":target.chat.to_string(),"messageThreadId":target.topic,"messages":messages,"recentAdmittedOnly":true})
    }

    pub fn forget_tool_conversation(&self, key: &str) {
        self.tools
            .recent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|row| row.target.key() != key);
    }
}
