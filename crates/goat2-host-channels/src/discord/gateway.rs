//! Discord Gateway v10 WebSocket frame parser, state machine (Hello/Heartbeat/Identify/Ready/
//! Dispatch/Resume/Reconnect/InvalidSession with self-echo drop), and `tokio-tungstenite` runner.

mod parser;
mod runner;
mod state;

use std::fmt;

use serde_json::Value;

pub use self::parser::{BotMention, parse_gateway_frame};
pub use self::runner::{ensure_gateway_query, is_fatal_gateway_close_code, run_gateway_loop};
pub use self::state::GatewaySessionState;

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
    pub guild_name: Option<String>,
    pub channel_id: String,
    pub channel_name: Option<String>,
    pub thread_id: Option<String>,
    pub author_id: String,
    pub author_username: String,
    pub author_is_bot: bool,
    pub content: String,
    pub attachments: Vec<DiscordMessageAttachment>,
    pub referenced_message_id: Option<String>,
    pub quoted_reference: Option<DiscordQuotedReference>,
}

/// The bounded text Discord includes with a quoted message. The session cache
/// replaces this value when Discord later sends MESSAGE_UPDATE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordQuotedReference {
    pub message_id: String,
    pub content: String,
    pub author_username: String,
    pub author_is_bot: bool,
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
    pub guild_name: Option<String>,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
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
    BotMention(Box<BotMention>),
    MessageUpdate {
        message_id: String,
        content: Option<String>,
        author_username: Option<String>,
        author_is_bot: Option<bool>,
    },
    InteractionCreate(DiscordGatewayInteraction),
    GuildNames {
        guild_id: String,
        guild_name: Option<String>,
        channels: Vec<(String, String)>,
    },
    ChannelName {
        channel_id: String,
        name: String,
    },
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
    BotMention(Box<BotMention>),
    InboundInteraction(DiscordGatewayInteraction),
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
    BotMention(Box<BotMention>),
    InboundInteraction(DiscordGatewayInteraction),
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
