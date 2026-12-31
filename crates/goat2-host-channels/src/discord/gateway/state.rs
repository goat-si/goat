use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::super::SecretToken;
use super::runner::ensure_gateway_query;
use super::{
    DiscordGatewayInteraction, DiscordGatewayMessage, DiscordQuotedReference, GatewayAction,
    GatewayDispatch, GatewayFrame, OP_HEARTBEAT, OP_IDENTIFY, OP_RESUME,
};

const MAX_QUOTED_REFERENCES: usize = 256;
const MAX_GUILD_NAMES: usize = 128;
const MAX_CHANNEL_NAMES: usize = 1_024;

fn insert_bounded<V>(map: &mut BTreeMap<String, V>, key: String, value: V, max_entries: usize) {
    if map.len() >= max_entries
        && !map.contains_key(&key)
        && let Some(oldest) = map.keys().next().cloned()
    {
        map.remove(&oldest);
    }
    map.insert(key, value);
}

#[derive(Debug, Clone, Default)]
pub struct GatewaySessionState {
    pub bot_user_id: Option<String>,
    pub session_id: Option<String>,
    pub resume_gateway_url: Option<String>,
    pub last_seq: Option<u64>,
    pub heartbeat_interval_ms: Option<u64>,
    pub awaiting_heartbeat_ack: bool,
    quoted_references: BTreeMap<String, DiscordQuotedReference>,
    guild_names: BTreeMap<String, String>,
    channel_names: BTreeMap<String, String>,
}

impl GatewaySessionState {
    pub fn new(bot_user_id: Option<String>) -> Self {
        Self {
            bot_user_id,
            ..Self::default()
        }
    }

    /// Computes initial jittered heartbeat delay (`interval_ms * jitter`), clamped to `[50ms, interval_ms]`.
    pub fn first_heartbeat_delay_ms(interval_ms: u64, jitter_unit: f64) -> u64 {
        let clamped_jitter = if jitter_unit.is_finite() {
            jitter_unit.clamp(0.0, 0.999)
        } else {
            0.5
        };
        let raw = (interval_ms as f64 * clamped_jitter).round() as u64;
        raw.clamp(50, interval_ms.max(50))
    }

    pub fn build_identify_payload(token: &SecretToken, intents: u64) -> Value {
        json!({
            "op": OP_IDENTIFY,
            "d": {
                "token": token.expose(),
                "intents": intents,
                "properties": {
                    "os": std::env::consts::OS,
                    "browser": "goat2",
                    "device": "goat2"
                }
            }
        })
    }

    pub fn build_resume_payload(&self, token: &SecretToken) -> Option<Value> {
        let session_id = self.session_id.as_deref().filter(|s| !s.is_empty())?;
        let seq = self.last_seq?;
        Some(json!({
            "op": OP_RESUME,
            "d": {
                "token": token.expose(),
                "session_id": session_id,
                "seq": seq
            }
        }))
    }

    pub fn build_heartbeat_payload(&self) -> Value {
        json!({
            "op": OP_HEARTBEAT,
            "d": self.last_seq
        })
    }

    pub fn should_drop_message(&self, msg: &DiscordGatewayMessage) -> bool {
        msg.author_is_bot
            || self
                .bot_user_id
                .as_deref()
                .is_some_and(|id| id == msg.author_id)
    }

    pub fn should_drop_interaction(&self, inter: &DiscordGatewayInteraction) -> bool {
        inter.user_is_bot
            || self
                .bot_user_id
                .as_deref()
                .is_some_and(|id| id == inter.user_id)
    }

    fn cache_message_quote(&mut self, msg: &mut DiscordGatewayMessage) {
        if let Some(reference) = msg.quoted_reference.clone() {
            insert_bounded(
                &mut self.quoted_references,
                reference.message_id.clone(),
                reference,
                MAX_QUOTED_REFERENCES,
            );
        }
        if msg.quoted_reference.is_none()
            && let Some(message_id) = msg.referenced_message_id.as_deref()
        {
            msg.quoted_reference = self.quoted_references.get(message_id).cloned();
        }
    }

    fn update_cached_quote(
        &mut self,
        message_id: String,
        content: Option<String>,
        author_username: Option<String>,
        author_is_bot: Option<bool>,
    ) {
        let Some(entry) = self.quoted_references.get_mut(&message_id) else {
            return;
        };
        if let Some(content) = content {
            entry.content = content;
        }
        if let Some(author_username) = author_username {
            entry.author_username = author_username;
        }
        if let Some(author_is_bot) = author_is_bot {
            entry.author_is_bot = author_is_bot;
        }
    }

    fn fill_cached_names(
        &self,
        guild_id: Option<&str>,
        channel_id: Option<&str>,
        guild_name: &mut Option<String>,
        channel_name: &mut Option<String>,
    ) {
        if guild_name.is_none()
            && let Some(gid) = guild_id
        {
            *guild_name = self.guild_names.get(gid).cloned();
        }
        if channel_name.is_none()
            && let Some(cid) = channel_id
        {
            *channel_name = self.channel_names.get(cid).cloned();
        }
    }

    pub fn clear_resume_state(&mut self) {
        self.session_id = None;
        self.resume_gateway_url = None;
        self.last_seq = None;
        self.quoted_references.clear();
    }

    #[cfg(test)]
    pub(crate) fn quote_cache_len(&self) -> usize {
        self.quoted_references.len()
    }

    pub fn on_frame(
        &mut self,
        frame: GatewayFrame,
        token: &SecretToken,
        intents: u64,
        jitter_unit: f64,
    ) -> GatewayAction {
        match frame {
            GatewayFrame::Hello {
                heartbeat_interval_ms,
            } => {
                self.heartbeat_interval_ms = Some(heartbeat_interval_ms);
                self.awaiting_heartbeat_ack = false;
                let payload = self
                    .build_resume_payload(token)
                    .unwrap_or_else(|| Self::build_identify_payload(token, intents));
                let first_heartbeat_ms =
                    Self::first_heartbeat_delay_ms(heartbeat_interval_ms, jitter_unit);
                GatewayAction::SendAndScheduleHeartbeat {
                    payload,
                    first_heartbeat_ms,
                    interval_ms: heartbeat_interval_ms,
                }
            }
            GatewayFrame::Heartbeat { .. } => {
                GatewayAction::SendPayload(self.build_heartbeat_payload())
            }
            GatewayFrame::HeartbeatAck => {
                self.awaiting_heartbeat_ack = false;
                GatewayAction::None
            }
            GatewayFrame::Reconnect => GatewayAction::Reconnect { resume: true },
            GatewayFrame::InvalidSession { resumable } => {
                if !resumable {
                    self.clear_resume_state();
                }
                GatewayAction::Reconnect { resume: resumable }
            }
            GatewayFrame::Dispatch { seq, event } => {
                if let Some(s) = seq {
                    self.last_seq = Some(s);
                }
                match *event {
                    GatewayDispatch::Ready {
                        session_id,
                        resume_gateway_url,
                        bot_user_id,
                        ..
                    } => {
                        self.session_id = Some(session_id.clone());
                        if !resume_gateway_url.is_empty() {
                            self.resume_gateway_url = Some(resume_gateway_url.clone());
                        }
                        self.bot_user_id = Some(bot_user_id.clone());
                        GatewayAction::Ready {
                            session_id,
                            resume_gateway_url,
                            bot_user_id,
                        }
                    }
                    GatewayDispatch::Resumed | GatewayDispatch::Other { .. } => GatewayAction::None,
                    GatewayDispatch::GuildNames {
                        guild_id,
                        guild_name,
                        channels,
                    } => {
                        if let Some(name) = guild_name {
                            insert_bounded(&mut self.guild_names, guild_id, name, MAX_GUILD_NAMES);
                        }
                        for (cid, name) in channels {
                            insert_bounded(&mut self.channel_names, cid, name, MAX_CHANNEL_NAMES);
                        }
                        GatewayAction::None
                    }
                    GatewayDispatch::ChannelName { channel_id, name } => {
                        insert_bounded(
                            &mut self.channel_names,
                            channel_id,
                            name,
                            MAX_CHANNEL_NAMES,
                        );
                        GatewayAction::None
                    }
                    GatewayDispatch::BotMention(mention) => {
                        if self.bot_user_id.as_deref() == Some(mention.receiver()) {
                            GatewayAction::BotMention(mention)
                        } else {
                            GatewayAction::DroppedSelfEcho
                        }
                    }
                    GatewayDispatch::MessageCreate(mut msg) => {
                        if self.should_drop_message(&msg) {
                            GatewayAction::DroppedSelfEcho
                        } else {
                            self.cache_message_quote(&mut msg);
                            let gid = msg.guild_id.clone();
                            let cid = msg.channel_id.clone();
                            self.fill_cached_names(
                                gid.as_deref(),
                                Some(cid.as_str()),
                                &mut msg.guild_name,
                                &mut msg.channel_name,
                            );
                            GatewayAction::InboundMessage(msg)
                        }
                    }
                    GatewayDispatch::MessageUpdate {
                        message_id,
                        content,
                        author_username,
                        author_is_bot,
                    } => {
                        self.update_cached_quote(
                            message_id,
                            content,
                            author_username,
                            author_is_bot,
                        );
                        GatewayAction::None
                    }
                    GatewayDispatch::InteractionCreate(mut inter) => {
                        if self.should_drop_interaction(&inter) {
                            GatewayAction::DroppedSelfEcho
                        } else {
                            let gid = inter.guild_id.clone();
                            let cid = inter.channel_id.clone();
                            self.fill_cached_names(
                                gid.as_deref(),
                                cid.as_deref(),
                                &mut inter.guild_name,
                                &mut inter.channel_name,
                            );
                            GatewayAction::InboundInteraction(inter)
                        }
                    }
                }
            }
            GatewayFrame::Unknown { .. } => GatewayAction::None,
        }
    }

    /// Invoked whenever the heartbeat timer fires; detects zombie connections lacking HeartbeatAck.
    pub fn on_heartbeat_tick(&mut self) -> GatewayAction {
        if self.awaiting_heartbeat_ack {
            self.awaiting_heartbeat_ack = false;
            return GatewayAction::Reconnect { resume: true };
        }
        self.awaiting_heartbeat_ack = true;
        GatewayAction::SendPayload(self.build_heartbeat_payload())
    }

    pub fn next_dial_url(&self, base_gateway_url: &str) -> String {
        let base = self
            .resume_gateway_url
            .as_deref()
            .filter(|s| !s.is_empty() && self.session_id.is_some())
            .unwrap_or(base_gateway_url);
        ensure_gateway_query(base)
    }
}
