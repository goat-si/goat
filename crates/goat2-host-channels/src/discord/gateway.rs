//! Discord Gateway v10 WebSocket frame parser, state machine (Hello/Heartbeat/Identify/Ready/
//! Dispatch/Resume/Reconnect/InvalidSession with self-echo drop), and `tokio-tungstenite` runner.

use std::fmt;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use super::SecretToken;
use super::voice_rejoin::{
    DiscordVoiceServerUpdate, DiscordVoiceStateUpdate, VoiceCommand, VoiceRejoinManager,
    VoiceSessionCredentials, dispatch_voice_events, gateway_now_ms,
};

/// Discord Gateway intent: `GUILDS` (1 << 0).
pub const INTENT_GUILDS: u64 = 1 << 0;
/// Discord Gateway intent: `GUILD_MESSAGES` (1 << 9).
pub const INTENT_GUILD_MESSAGES: u64 = 1 << 9;
/// Discord Gateway intent: `DIRECT_MESSAGES` (1 << 12).
pub const INTENT_DIRECT_MESSAGES: u64 = 1 << 12;
/// Discord Gateway intent: `MESSAGE_CONTENT` (1 << 15).
pub const INTENT_MESSAGE_CONTENT: u64 = 1 << 15;

/// Default intents mask for GOAT Discord BYOB Gateway connections.
pub const DISCORD_DEFAULT_INTENTS: u64 =
    INTENT_GUILDS | INTENT_GUILD_MESSAGES | INTENT_DIRECT_MESSAGES | INTENT_MESSAGE_CONTENT;

const OP_DISPATCH: u8 = 0;
const OP_HEARTBEAT: u8 = 1;
const OP_IDENTIFY: u8 = 2;
const OP_RESUME: u8 = 6;
const OP_RECONNECT: u8 = 7;
const OP_INVALID_SESSION: u8 = 9;
const OP_HELLO: u8 = 10;
const OP_HEARTBEAT_ACK: u8 = 11;

const INITIAL_RECONNECT_BACKOFF_MS: u64 = 1_000;
const MAX_RECONNECT_BACKOFF_MS: u64 = 30_000;

/// Metadata for an attachment carried on a Discord `MESSAGE_CREATE` dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordMessageAttachment {
    pub id: String,
    pub filename: String,
    pub url: String,
    pub content_type: Option<String>,
    pub size: u64,
}

/// Normalized inbound `MESSAGE_CREATE` dispatch from Discord Gateway v10.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordGatewayMessage {
    pub message_id: String,
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub thread_id: Option<String>,
    pub author_id: String,
    pub author_username: String,
    pub author_is_bot: bool,
    pub content: String,
    pub attachments: Vec<DiscordMessageAttachment>,
    pub referenced_message_id: Option<String>,
}

/// Normalized inbound `INTERACTION_CREATE` dispatch from Discord Gateway v10.
///
/// `Debug` redacts `interaction_token` so scoped webhook tokens never leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct DiscordGatewayInteraction {
    pub interaction_id: String,
    pub application_id: String,
    pub interaction_token: String,
    pub kind: u8,
    pub guild_id: Option<String>,
    pub channel_id: Option<String>,
    pub user_id: String,
    pub username: String,
    pub user_is_bot: bool,
    pub command_name: Option<String>,
    pub custom_id: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<DiscordMessageAttachment>,
}

impl fmt::Debug for DiscordGatewayInteraction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordGatewayInteraction")
            .field("interaction_id", &self.interaction_id)
            .field("application_id", &self.application_id)
            .field("interaction_token", &"[redacted]")
            .field("kind", &self.kind)
            .field("guild_id", &self.guild_id)
            .field("channel_id", &self.channel_id)
            .field("user_id", &self.user_id)
            .field("username", &self.username)
            .field("user_is_bot", &self.user_is_bot)
            .field("command_name", &self.command_name)
            .field("custom_id", &self.custom_id)
            .field("text", &self.text)
            .finish()
    }
}

/// Parsed Discord Gateway v10 dispatch event (`op == 0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayDispatch {
    Ready {
        session_id: String,
        resume_gateway_url: String,
        bot_user_id: String,
        bot_username: String,
    },
    Resumed,
    MessageCreate(DiscordGatewayMessage),
    InteractionCreate(DiscordGatewayInteraction),
    VoiceStateUpdate(DiscordVoiceStateUpdate),
    VoiceServerUpdate(DiscordVoiceServerUpdate),
    Other {
        event_name: String,
    },
}

/// Parsed Discord Gateway v10 WebSocket frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayFrame {
    Hello {
        heartbeat_interval_ms: u64,
    },
    Heartbeat {
        seq: Option<u64>,
    },
    HeartbeatAck,
    Reconnect,
    InvalidSession {
        resumable: bool,
    },
    Dispatch {
        seq: Option<u64>,
        event: Box<GatewayDispatch>,
    },
    Unknown {
        op: u8,
    },
}

/// Action produced by [`GatewaySessionState`] in response to a frame or heartbeat tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayAction {
    None,
    SendAndScheduleHeartbeat {
        payload: Value,
        first_heartbeat_ms: u64,
        interval_ms: u64,
    },
    SendPayload(Value),
    Ready {
        session_id: String,
        resume_gateway_url: String,
        bot_user_id: String,
    },
    InboundMessage(DiscordGatewayMessage),
    InboundInteraction(DiscordGatewayInteraction),
    VoiceStateUpdate(DiscordVoiceStateUpdate),
    VoiceServerUpdate(DiscordVoiceServerUpdate),
    Resumed,
    DroppedSelfEcho,
    Reconnect {
        resume: bool,
    },
}

/// Events emitted by [`run_gateway_loop`] to the host Discord runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayLoopEvent {
    Ready {
        session_id: String,
        bot_user_id: String,
    },
    InboundMessage(DiscordGatewayMessage),
    InboundInteraction(DiscordGatewayInteraction),
    VoiceSessionReady(VoiceSessionCredentials),
    VoiceRejoinScheduled {
        guild_id: String,
        channel_id: String,
        attempt: u32,
    },
    VoiceRejoinExhausted {
        guild_id: String,
        channel_id: String,
        attempts: u32,
        reason: String,
    },
    Reconnecting {
        reason: String,
    },
    FatalError {
        code: Option<u16>,
        reason: String,
    },
    Disconnected,
}

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("malformed gateway json: {0}")]
    InvalidJson(String),
    #[error("missing gateway field: {0}")]
    MissingField(&'static str),
}

/// Parses a raw JSON text frame from Discord Gateway v10.
pub fn parse_gateway_frame(raw: &str) -> Result<GatewayFrame, GatewayError> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| GatewayError::InvalidJson(e.to_string()))?;
    let op = val
        .get("op")
        .and_then(Value::as_u64)
        .ok_or(GatewayError::MissingField("op"))? as u8;
    let seq = val.get("s").and_then(Value::as_u64);
    let data = val.get("d");

    match op {
        OP_HELLO => {
            let interval = data
                .and_then(|d| d.get("heartbeat_interval"))
                .and_then(Value::as_u64)
                .ok_or(GatewayError::MissingField("d.heartbeat_interval"))?;
            Ok(GatewayFrame::Hello {
                heartbeat_interval_ms: interval.max(1_000),
            })
        }
        OP_HEARTBEAT => Ok(GatewayFrame::Heartbeat {
            seq: data.and_then(Value::as_u64),
        }),
        OP_HEARTBEAT_ACK => Ok(GatewayFrame::HeartbeatAck),
        OP_RECONNECT => Ok(GatewayFrame::Reconnect),
        OP_INVALID_SESSION => Ok(GatewayFrame::InvalidSession {
            resumable: data.and_then(Value::as_bool).unwrap_or(false),
        }),
        OP_DISPATCH => {
            let event_name = val
                .get("t")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let event = Box::new(parse_dispatch_event(&event_name, data)?);
            Ok(GatewayFrame::Dispatch { seq, event })
        }
        other => Ok(GatewayFrame::Unknown { op: other }),
    }
}

fn parse_dispatch_event(
    event_name: &str,
    data: Option<&Value>,
) -> Result<GatewayDispatch, GatewayError> {
    let Some(d) = data else {
        return Ok(GatewayDispatch::Other {
            event_name: event_name.to_owned(),
        });
    };
    match event_name {
        "READY" => {
            let session_id = d
                .get("session_id")
                .and_then(Value::as_str)
                .ok_or(GatewayError::MissingField("d.session_id"))?
                .to_owned();
            let resume_gateway_url = d
                .get("resume_gateway_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let bot_user_id = d
                .get("user")
                .and_then(|u| u.get("id"))
                .and_then(Value::as_str)
                .ok_or(GatewayError::MissingField("d.user.id"))?
                .to_owned();
            let bot_username = d
                .get("user")
                .and_then(|u| u.get("username"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Ok(GatewayDispatch::Ready {
                session_id,
                resume_gateway_url,
                bot_user_id,
                bot_username,
            })
        }
        "RESUMED" => Ok(GatewayDispatch::Resumed),
        "MESSAGE_CREATE" => parse_message_create(d).map(GatewayDispatch::MessageCreate),
        "INTERACTION_CREATE" => parse_interaction_create(d).map(GatewayDispatch::InteractionCreate),
        "VOICE_STATE_UPDATE" => {
            super::voice_rejoin::parse_voice_state_update(d).map(GatewayDispatch::VoiceStateUpdate)
        }
        "VOICE_SERVER_UPDATE" => super::voice_rejoin::parse_voice_server_update(d)
            .map(GatewayDispatch::VoiceServerUpdate),
        _ => Ok(GatewayDispatch::Other {
            event_name: event_name.to_owned(),
        }),
    }
}

fn parse_message_create(d: &Value) -> Result<DiscordGatewayMessage, GatewayError> {
    let message_id = d
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.id"))?
        .to_owned();
    let channel_id = d
        .get("channel_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.channel_id"))?
        .to_owned();
    let guild_id = d.get("guild_id").and_then(Value::as_str).map(str::to_owned);
    let thread_id = d
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let author = d
        .get("author")
        .ok_or(GatewayError::MissingField("d.author"))?;
    let author_id = author
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.author.id"))?
        .to_owned();
    let author_username = author
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let author_is_bot = author.get("bot").and_then(Value::as_bool).unwrap_or(false);
    let content = d
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let referenced_message_id = d
        .get("message_reference")
        .and_then(|r| r.get("message_id"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    let attachments = d
        .get("attachments")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_owned();
                    let filename = item
                        .get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("attachment")
                        .to_owned();
                    let url = item.get("url")?.as_str()?.to_owned();
                    let content_type = item
                        .get("content_type")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
                    Some(DiscordMessageAttachment {
                        id,
                        filename,
                        url,
                        content_type,
                        size,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(DiscordGatewayMessage {
        message_id,
        guild_id,
        channel_id,
        thread_id,
        author_id,
        author_username,
        author_is_bot,
        content,
        attachments,
        referenced_message_id,
    })
}

fn parse_interaction_create(d: &Value) -> Result<DiscordGatewayInteraction, GatewayError> {
    let interaction_id = d
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.id"))?
        .to_owned();
    let application_id = d
        .get("application_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let interaction_token = d
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let kind = d.get("type").and_then(Value::as_u64).unwrap_or(0) as u8;
    let guild_id = d.get("guild_id").and_then(Value::as_str).map(str::to_owned);
    let channel_id = d
        .get("channel_id")
        .and_then(Value::as_str)
        .or_else(|| {
            d.get("channel")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned);

    let user = d
        .get("member")
        .and_then(|m| m.get("user"))
        .or_else(|| d.get("user"));
    let user_id = user
        .and_then(|u| u.get("id"))
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.user.id"))?
        .to_owned();
    let username = user
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_is_bot = user
        .and_then(|u| u.get("bot"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let data = d.get("data");
    let command_name = data
        .and_then(|x| x.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let custom_id = data
        .and_then(|x| x.get("custom_id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let text =
        extract_gateway_interaction_text(kind, data, command_name.as_deref(), custom_id.as_deref());
    let attachments = data
        .and_then(|x| x.get("resolved"))
        .and_then(|r| r.get("attachments"))
        .and_then(Value::as_object)
        .map(|map| {
            map.values()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_owned();
                    let filename = item
                        .get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("attachment")
                        .to_owned();
                    let url = item.get("url")?.as_str()?.to_owned();
                    let content_type = item
                        .get("content_type")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
                    Some(DiscordMessageAttachment {
                        id,
                        filename,
                        url,
                        content_type,
                        size,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(DiscordGatewayInteraction {
        interaction_id,
        application_id,
        interaction_token,
        kind,
        guild_id,
        channel_id,
        user_id,
        username,
        user_is_bot,
        command_name,
        custom_id,
        text,
        attachments,
    })
}

fn collect_gateway_option_tokens(options: &[Value], depth: usize, out: &mut Vec<String>) {
    if depth > 4 {
        return;
    }
    for opt in options {
        let opt_type = opt.get("type").and_then(Value::as_u64).unwrap_or(0);
        if opt_type == 1 || opt_type == 2 {
            if let Some(name) = opt
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(name.to_owned());
            }
            if let Some(sub) = opt.get("options").and_then(Value::as_array) {
                collect_gateway_option_tokens(sub, depth + 1, out);
            }
            continue;
        }
        if opt_type == 11 {
            continue;
        }
        if let Some(val) = opt.get("value") {
            match val {
                Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_owned()),
                Value::Number(n) => out.push(n.to_string()),
                Value::Bool(b) => out.push(if *b { "true" } else { "false" }.to_owned()),
                _ => {}
            }
        }
    }
}

fn extract_gateway_interaction_text(
    kind: u8,
    data: Option<&Value>,
    command_name: Option<&str>,
    custom_id: Option<&str>,
) -> Option<String> {
    if kind == 2 {
        let cmd = command_name.map(str::trim).filter(|s| !s.is_empty())?;
        let mut tokens = vec![format!("/{cmd}")];
        if let Some(opts) = data
            .and_then(|x| x.get("options"))
            .and_then(Value::as_array)
        {
            collect_gateway_option_tokens(opts, 0, &mut tokens);
        }
        return Some(tokens.join(" "));
    }
    if kind == 3 {
        let mut parts = Vec::new();
        if let Some(cid) = custom_id.map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(cid.to_owned());
        }
        if let Some(vals) = data.and_then(|x| x.get("values")).and_then(Value::as_array) {
            for v in vals {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    parts.push(s.to_owned());
                }
            }
        }
        return (!parts.is_empty()).then(|| parts.join(" "));
    }
    custom_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Deterministic Discord Gateway v10 session state machine.
#[derive(Debug, Clone, Default)]
pub struct GatewaySessionState {
    pub bot_user_id: Option<String>,
    pub session_id: Option<String>,
    pub resume_gateway_url: Option<String>,
    pub last_seq: Option<u64>,
    pub heartbeat_interval_ms: Option<u64>,
    pub awaiting_heartbeat_ack: bool,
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

    pub fn clear_resume_state(&mut self) {
        self.session_id = None;
        self.resume_gateway_url = None;
        self.last_seq = None;
    }

    /// Processes one parsed [`GatewayFrame`] and returns the next [`GatewayAction`].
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
                    GatewayDispatch::Resumed => GatewayAction::Resumed,
                    GatewayDispatch::VoiceStateUpdate(v) => GatewayAction::VoiceStateUpdate(v),
                    GatewayDispatch::VoiceServerUpdate(v) => GatewayAction::VoiceServerUpdate(v),
                    GatewayDispatch::Other { .. } => GatewayAction::None,
                    GatewayDispatch::MessageCreate(msg) => {
                        if self.should_drop_message(&msg) {
                            GatewayAction::DroppedSelfEcho
                        } else {
                            GatewayAction::InboundMessage(msg)
                        }
                    }
                    GatewayDispatch::InteractionCreate(inter) => {
                        if self.should_drop_interaction(&inter) {
                            GatewayAction::DroppedSelfEcho
                        } else {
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

/// Ensures a Discord Gateway WebSocket URL specifies `?v=10&encoding=json`.
pub fn ensure_gateway_query(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.contains("v=10") && trimmed.contains("encoding=json") {
        return trimmed.to_owned();
    }
    if trimmed.contains('?') {
        format!("{trimmed}&v=10&encoding=json")
    } else {
        format!("{trimmed}/?v=10&encoding=json")
    }
}

/// Returns `true` for Discord Gateway close codes that cannot recover by reconnecting.
pub fn is_fatal_gateway_close_code(code: u16) -> bool {
    matches!(code, 4004 | 4010 | 4011 | 4012 | 4013 | 4014)
}

/// Runs the Discord Gateway v10 WebSocket session loop over `tokio-tungstenite`, handling
/// jittered heartbeats, `Identify`/`Resume`, `Reconnect`, `InvalidSession`, and clean shutdown.
pub async fn run_gateway_loop(
    initial_gateway_url: String,
    token: SecretToken,
    intents: u64,
    initial_bot_user_id: Option<String>,
    events_tx: mpsc::Sender<GatewayLoopEvent>,
    shutdown_rx: watch::Receiver<bool>,
) {
    run_gateway_loop_with_voice(
        initial_gateway_url,
        token,
        intents,
        initial_bot_user_id,
        events_tx,
        None,
        shutdown_rx,
    )
    .await;
}

/// Runs the Discord Gateway v10 loop with optional outbound [`VoiceCommand`] control and
/// automatic [`VoiceRejoinManager`] resilience across gateway reconnects and voice drops.
pub async fn run_gateway_loop_with_voice(
    initial_gateway_url: String,
    token: SecretToken,
    intents: u64,
    initial_bot_user_id: Option<String>,
    events_tx: mpsc::Sender<GatewayLoopEvent>,
    mut voice_cmd_rx: Option<mpsc::Receiver<VoiceCommand>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut state = GatewaySessionState::new(initial_bot_user_id);
    let mut voice = VoiceRejoinManager::new();
    let mut backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;

    loop {
        if *shutdown_rx.borrow() {
            let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
            return;
        }

        let dial_url = state.next_dial_url(&initial_gateway_url);
        let ws_stream = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                    return;
                }
                continue;
            }
            conn = tokio_tungstenite::connect_async(&dial_url) => match conn {
                Ok((stream, _)) => {
                    backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;
                    stream
                }
                Err(err) => {
                    let _ = events_tx
                        .send(GatewayLoopEvent::Reconnecting {
                            reason: format!("gateway connect failed: {err}"),
                        })
                        .await;
                    if !sleep_or_shutdown(backoff_ms, &mut shutdown_rx).await {
                        let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                        return;
                    }
                    backoff_ms = (backoff_ms * 2).min(MAX_RECONNECT_BACKOFF_MS);
                    continue;
                }
            }
        };

        let (mut sink, mut stream) = ws_stream.split();
        let mut heartbeat_interval_ms: Option<u64> = None;
        let heartbeat_sleep = tokio::time::sleep(Duration::from_secs(3600));
        tokio::pin!(heartbeat_sleep);

        let mut should_resume = true;
        loop {
            let next_voice_wait = voice
                .next_rejoin_at_ms()
                .map(|at| Duration::from_millis(at.saturating_sub(gateway_now_ms())));
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        let _ = sink.send(Message::Close(None)).await;
                        let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                        return;
                    }
                }
                () = async {
                    if let Some(d) = next_voice_wait {
                        tokio::time::sleep(d).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    let due = voice.take_due_rejoins(gateway_now_ms());
                    if !dispatch_voice_events(due, &mut sink, &events_tx).await {
                        break;
                    }
                }
                cmd = async {
                    match voice_cmd_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some(cmd) = cmd {
                        let jitter: f64 = rand::rng().random();
                        let evs = match cmd {
                            VoiceCommand::Join(target) => vec![voice.join(target)],
                            VoiceCommand::Leave { guild_id } => voice.leave(&guild_id).into_iter().collect(),
                            VoiceCommand::VoiceWsClosed { guild_id, close_code } => {
                                voice.on_voice_ws_closed(&guild_id, close_code, gateway_now_ms(), jitter)
                            }
                        };
                        if !dispatch_voice_events(evs, &mut sink, &events_tx).await {
                            break;
                        }
                    } else {
                        voice_cmd_rx = None;
                    }
                }
                () = &mut heartbeat_sleep, if heartbeat_interval_ms.is_some() => {
                    match state.on_heartbeat_tick() {
                        GatewayAction::SendPayload(payload) => {
                            if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                break;
                            }
                            if let Some(ms) = heartbeat_interval_ms {
                                heartbeat_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(ms));
                            }
                        }
                        GatewayAction::Reconnect { resume } => {
                            should_resume = resume;
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: "heartbeat ack timeout".into(),
                            }).await;
                            break;
                        }
                        _ => {}
                    }
                }
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let Ok(frame) = parse_gateway_frame(&text) else {
                                continue;
                            };
                            let jitter: f64 = rand::rng().random();
                            match state.on_frame(frame, &token, intents, jitter) {
                                GatewayAction::SendAndScheduleHeartbeat {
                                    payload,
                                    first_heartbeat_ms,
                                    interval_ms,
                                } => {
                                    if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                        break;
                                    }
                                    heartbeat_interval_ms = Some(interval_ms);
                                    heartbeat_sleep.as_mut().reset(
                                        tokio::time::Instant::now() + Duration::from_millis(first_heartbeat_ms),
                                    );
                                }
                                GatewayAction::SendPayload(payload) => {
                                    if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                        break;
                                    }
                                }
                                GatewayAction::Ready { session_id, bot_user_id, .. } => {
                                    let _ = events_tx
                                        .send(GatewayLoopEvent::Ready { session_id, bot_user_id })
                                        .await;
                                    let evs = voice.on_gateway_ready();
                                    if !dispatch_voice_events(evs, &mut sink, &events_tx).await {
                                        break;
                                    }
                                }
                                GatewayAction::Resumed => {
                                    let evs = voice.on_gateway_resumed();
                                    if !dispatch_voice_events(evs, &mut sink, &events_tx).await {
                                        break;
                                    }
                                }
                                GatewayAction::VoiceStateUpdate(v) => {
                                    let evs = voice.on_voice_state_update(
                                        state.bot_user_id.as_deref(),
                                        &v,
                                        gateway_now_ms(),
                                        jitter,
                                    );
                                    if !dispatch_voice_events(evs, &mut sink, &events_tx).await {
                                        break;
                                    }
                                }
                                GatewayAction::VoiceServerUpdate(v) => {
                                    let evs = voice.on_voice_server_update(&v);
                                    if !dispatch_voice_events(evs, &mut sink, &events_tx).await {
                                        break;
                                    }
                                }
                                GatewayAction::InboundMessage(msg) => {
                                    let _ = events_tx.send(GatewayLoopEvent::InboundMessage(msg)).await;
                                }
                                GatewayAction::InboundInteraction(inter) => {
                                    let _ = events_tx
                                        .send(GatewayLoopEvent::InboundInteraction(inter))
                                        .await;
                                }
                                GatewayAction::Reconnect { resume } => {
                                    should_resume = resume;
                                    let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                        reason: if resume { "gateway requested resume".into() } else { "invalid session".into() },
                                    }).await;
                                    break;
                                }
                                GatewayAction::None | GatewayAction::DroppedSelfEcho => {}
                            }
                        }
                        Some(Ok(Message::Ping(bytes))) => {
                            let _ = sink.send(Message::Pong(bytes)).await;
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let code = frame.as_ref().map(|f| u16::from(f.code));
                            if let Some(c) = code && is_fatal_gateway_close_code(c) {
                                let _ = events_tx.send(GatewayLoopEvent::FatalError {
                                    code: Some(c),
                                    reason: format!("discord gateway fatal close code {c}"),
                                }).await;
                                return;
                            }
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: format!("gateway closed ({code:?})"),
                            }).await;
                            break;
                        }
                        Some(Err(err)) => {
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: format!("gateway read error: {err}"),
                            }).await;
                            break;
                        }
                        None => {
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: "gateway stream ended".into(),
                            }).await;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        if !should_resume {
            state.clear_resume_state();
        }
        if !sleep_or_shutdown(backoff_ms, &mut shutdown_rx).await {
            let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
            return;
        }
        backoff_ms = (backoff_ms * 2).min(MAX_RECONNECT_BACKOFF_MS);
    }
}

async fn sleep_or_shutdown(delay_ms: u64, shutdown_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = shutdown_rx.changed() => !*shutdown_rx.borrow(),
        () = tokio::time::sleep(Duration::from_millis(delay_ms)) => !*shutdown_rx.borrow(),
    }
}
