//! Bot-to-bot conversations: what one message of a person made bots ask each other, as one card in the conversation where
//! it started. Ids, counts and states are the host's. Nothing a model or a client sends sets them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{BotId, InputId, ThreadId};

/// Capability of a host that serves the `bot_exchange_*` frames and writes `bot_exchange.changed`
/// (`host_status.botExchanges`).
pub const BOT_EXCHANGES_CAPABILITY: &str = "bot_exchanges/1";
/// Longest subject of a request, in characters. It is one line.
pub const BOT_EXCHANGE_SUBJECT_MAX_CHARS: usize = 120;
/// Longest preview of a request, in characters.
pub const BOT_EXCHANGE_PREVIEW_MAX_CHARS: usize = 280;
/// Most requests one `bot_exchange_read` returns.
pub const BOT_EXCHANGE_PAGE_MAX: usize = 50;
/// Most messages of its conversation a `bot_exchange.changed` names.
pub const BOT_EXCHANGE_INPUTS_MAX: usize = 64;
/// Most bots a summary names. Its `participantCount` counts all of them.
pub const BOT_EXCHANGE_PARTICIPANTS_MAX: usize = 12;

crate::open_enum! {
    /// Where a whole exchange stands. A state of a newer build is shown as `attention`.
    pub enum BotExchangeState => BotExchangeStateKnown {
    Active => "active",
    WaitingPerson => "waiting_person",
    Completed => "completed",
    LimitReached => "limit_reached",
    Stopping => "stopping",
    Stopped => "stopped",
    Attention => "attention",
    }
}

crate::open_enum! {
    /// Where one request stands. `not_sent` only when the target surely did not get it.
    pub enum BotExchangeLegState => BotExchangeLegStateKnown {
    Queued => "queued",
    Sent => "sent",
    Working => "working",
    WaitingPerson => "waiting_person",
    Answered => "answered",
    EndedWithoutAnswer => "ended_without_answer",
    NotSent => "not_sent",
    DeliveryUnknown => "delivery_unknown",
    Stopping => "stopping",
    Stopped => "stopped",
    }
}

crate::open_enum! {
    /// What a bot wants with a message to another bot.
    pub enum BotMessagePurpose => BotMessagePurposeKnown {
    /// It needs an answer.
    Question => "question",
    /// It hands work on and gets the result.
    Handoff => "handoff",
    /// It only tells something. Nothing comes back.
    Status => "status",
    /// It is the result of the request the sender is working on.
    Answer => "answer",
    }
}

crate::open_enum! {
    /// Why a request or an exchange is where it is.
    pub enum BotExchangeReason => BotExchangeReasonKnown {
    HopLimit => "hop_limit",
    RequestLimit => "request_limit",
    Ring => "ring",
    Crossed => "crossed",
    ExternalBoundary => "external_boundary",
    Permission => "permission",
    ApprovalNeeded => "approval_needed",
    MachineOffline => "machine_offline",
    RemoteOutdated => "remote_outdated",
    DeliveryUnknown => "delivery_unknown",
    BotUnavailable => "bot_unavailable",
    }
}

crate::open_enum! {
    /// What a person can do with an exchange now.
    pub enum BotExchangeAction => BotExchangeActionKnown {
    Stop => "stop",
    /// Only after the hop limit stopped it: allows four more hand-offs.
    Continue => "continue",
    /// Sends one request that surely did not arrive, or may not have, once more under its own key.
    Resend => "resend",
    }
}

/// One side of an exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeParty {
    /// None: a conversation that is no bot's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<BotId>,
    /// The name of the bot, or the title of the conversation.
    pub name: String,
    pub thread_id: ThreadId,
    /// The machine it is on. None: the machine that keeps the exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<String>,
}

/// How a request was answered, in one line, and where the whole answer is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeResult {
    /// At most [BOT_EXCHANGE_PREVIEW_MAX_CHARS]. Secrets are hidden before it is cut.
    pub preview: String,
    /// The message or item with the whole answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// The conversation that message is in. None: the one the request went to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
}

/// One request of an exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeLeg {
    pub leg_id: String,
    /// The request this one was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_leg_id: Option<String>,
    pub hop: u32,
    pub from: BotExchangeParty,
    pub to: BotExchangeParty,
    pub purpose: BotMessagePurpose,
    /// One line. Secrets are hidden before it is cut.
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview: Option<String>,
    pub state: BotExchangeLegState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<BotExchangeReason>,
    /// The answer, once there is one. Left out when the target holds private connector output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result: Option<BotExchangeResult>,
    /// The input it became in the target's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_input_id: Option<InputId>,
    /// It can be sent once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub can_resend: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub created_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub updated_at_ms: u64,
}

/// One exchange, small enough for a card. Its requests are read in pages (`bot_exchange_read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeSummary {
    pub exchange_id: String,
    /// Grows with every change. `continue` names the one on screen.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub revision: u64,
    /// The conversation where it started, which shows the card.
    pub origin: BotExchangeParty,
    /// The person's message that led to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin_input_id: Option<InputId>,
    /// At most [BOT_EXCHANGE_PARTICIPANTS_MAX], in the order they joined.
    pub participants: Vec<BotExchangeParty>,
    pub participant_count: u32,
    pub state: BotExchangeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<BotExchangeReason>,
    pub hop: u32,
    pub max_hops: u32,
    pub leg_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_leg: Option<BotExchangeLeg>,
    /// What a person can do with it now.
    #[serde(default)]
    pub actions: Vec<BotExchangeAction>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub updated_at_ms: u64,
}

/// bot_exchange.changed: an exchange that started in this conversation changed. The first line of an exchange is where its
/// card stands, and the newest one is what it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeChanged {
    pub exchange: BotExchangeSummary,
    /// The `seq` of the first line of this exchange. None: this is the first one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub first_seq: Option<u64>,
    /// Messages of this conversation the card stands for, the newest [BOT_EXCHANGE_INPUTS_MAX].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<InputId>>")]
    pub input_ids: Vec<InputId>,
}

/// Result of `bot_exchange_list`: the exchanges that started in one conversation, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeList {
    pub exchanges: Vec<BotExchangeSummary>,
}

/// Result of `bot_exchange_read`: the requests of one exchange, the oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangePage {
    pub exchange: BotExchangeSummary,
    /// At most [BOT_EXCHANGE_PAGE_MAX].
    pub legs: Vec<BotExchangeLeg>,
    /// Pass it as `after` for the next page. None: this is the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next: Option<String>,
}
