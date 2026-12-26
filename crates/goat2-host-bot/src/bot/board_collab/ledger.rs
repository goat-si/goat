//! The plain rules of bot-to-bot flows: what a flow and a hop are, which hand-off passes, and how flows are stored.
//! No clock, no host: [super] calls in with what it knows.

use std::collections::BTreeSet;
use std::path::Path;

use goat2_board::limits::MAX_AUTO_HOPS;
use goat2_contracts::{BotId, InputId, RunId, ThreadId};
use serde::{Deserialize, Serialize};

/// The file the host keeps flows in.
pub const FLOWS_FILE: &str = "bot-exchanges.json";
/// Where an older GOAT keeps them. It takes every flow for hidden board work, so it must not read the ones a person sees.
/// This file is read once, when [FLOWS_FILE] does not exist yet, and never written.
pub const OLD_FLOWS_FILE: &str = "bot-board-flows.json";
/// Flows kept at most (the least recently active go first).
pub const FLOWS_MAX: usize = 256;
/// Hops kept per flow at most: the hop cap bounds a chain, this bounds the fan-out of one flow.
pub const FLOW_HOPS_MAX: usize = 64;
/// A flow nobody wrote to for this long is over.
pub const FLOW_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether the work of a flow may be seen by the person. This is apart from belonging to a flow: every flow is counted,
/// and only an internal one hides the runs that take its work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Visibility {
    /// Board work. Also a stored flow without the field, which is from before it.
    #[default]
    Internal,
    /// Bots that talk in their own chats.
    Conversation,
}

impl Visibility {
    pub fn is_internal(&self) -> bool {
        *self == Self::Internal
    }
}

/// Where the result of a request stands on its way back to the bot that asked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Return {
    /// The request is not settled.
    #[default]
    Open,
    /// Settled, and the asker does not have the result yet.
    Owed,
    /// `run` read it. It counts as read once that run has ended, because a stop would take the text with the run.
    Read {
        run: RunId,
    },
    Done,
    /// The exchange was stopped first. The result stays in the thread that wrote it.
    Dropped,
}

/// What a message to another bot is about, for the person who follows along. Secrets are hidden already.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<goat2_contracts::BotMessagePurposeKnown>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// A hand-off that was refused, for the card. The checks do not look at it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    pub delivery: String,
    pub from: BotId,
    pub from_thread: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_run: Option<RunId>,
    pub to: BotId,
    pub to_thread: ThreadId,
    /// Where the sending run stood.
    pub at: Cursor,
    pub reason: goat2_contracts::BotExchangeReasonKnown,
    #[serde(default)]
    pub about: About,
    /// The other machine, when to_thread is not here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Remote>,
    pub at_ms: i64,
}

/// Refused hand-offs kept per exchange (the oldest go first).
pub const REFUSED_MAX: usize = 16;

/// What the card of an exchange last showed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub revision: u64,
    /// The `seq` of its first line in the log of the conversation where it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seq: Option<u64>,
    /// Of everything the card says, without its revision.
    pub digest: String,
}

impl Return {
    fn is_open(&self) -> bool {
        *self == Self::Open
    }
}

/// One hand-off from one bot to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hop {
    /// The send's idempotency key (the target input's `clientRequestId`).
    pub delivery: String,
    pub from: BotId,
    pub to: BotId,
    pub to_thread: ThreadId,
    /// 1 for a hop the flow's root run sent.
    pub hop: u32,
    /// The delivery the sender's run carried (none for the root's hops).
    #[serde(default)]
    pub parent: Option<String>,
    /// The input the target thread made of it, once accepted.
    #[serde(default)]
    pub input: Option<InputId>,
    /// A run of the target took it: it is no longer on its way.
    #[serde(default)]
    pub taken: bool,
    /// A worker's report carried back to the bot whose internal run started the worker: the run
    /// that takes it stands where the starting run stood (same hop, same parent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
    /// The run that sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_run: Option<RunId>,
    /// The run of the target that took it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_by: Option<RunId>,
    /// The thread that sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_thread: Option<ThreadId>,
    #[serde(default)]
    pub sent_at_ms: i64,
    /// A message back to the thread that asked. It is no request of its own and gets no result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answers: bool,
    #[serde(default, skip_serializing_if = "Return::is_open")]
    pub ret: Return,
    /// `to_thread` belongs to no bot. Nothing it writes is hidden, whatever flow the work belongs to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_ordinary: bool,
    #[serde(default)]
    pub about: About,
    /// Settled: whether it was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<bool>,
    /// When it settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
    /// The answer in one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<goat2_contracts::QuotedMessage>,
    /// The machine `to_thread` is on, when it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Remote>,
    /// Who sent it, when it came from another machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<PeerAsker>,
}

impl Hop {
    /// Whether it only tells something and asks for nothing.
    pub fn is_note(&self) -> bool {
        self.about.purpose == Some(goat2_contracts::BotMessagePurposeKnown::Status)
    }

    /// The thread that asked, on whichever machine it is.
    pub fn asked_from(&self) -> Option<&ThreadId> {
        (self.from_thread.as_ref()).or(self.asker.as_ref().map(|a| &a.thread))
    }
}

/// A request that went to another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    /// The machine's node id.
    pub node: String,
    /// The bot there, when the thread is known to be one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<BotId>,
    /// The name of the bot or thread there, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// That machine cannot say how the request ends.
    #[serde(default)]
    pub outdated: bool,
    /// No receipt came, so nobody knows whether it arrived.
    #[serde(default)]
    pub unknown: bool,
    /// It was taken from the queue there before a run took it.
    #[serde(default)]
    pub not_started: bool,
    /// The run there that gave the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_run: Option<RunId>,
}

/// A request that came from another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerAsker {
    pub node: String,
    pub name: String,
    pub thread: ThreadId,
    /// Its id there. None: that machine takes no result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// An exchange another machine keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerFlow {
    pub node: String,
    pub exchange: String,
}

/// Stops of exchanges this machine had not heard of, kept for a message that arrives late: at most, and for how long.
pub const STOP_MARKS_MAX: usize = 256;
pub const STOP_MARK_TTL_MS: i64 = 7 * FLOW_TTL_MS;

/// One collaboration between bots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub id: String,
    /// The bot whose run started it.
    pub origin: BotId,
    #[serde(default, skip_serializing_if = "Visibility::is_internal")]
    pub visibility: Visibility,
    /// The conversation whose count this board flow goes on with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// A bot of an external boundary took part.
    #[serde(default)]
    pub external: bool,
    /// The hop cap stopped it: nothing more passes in it.
    #[serde(default)]
    pub halted: bool,
    /// Its cause is not known, so its work is done and nothing is handed on from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed: bool,
    /// Hand-offs of the board flows that go on with this one. They use up the same budget.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub linked: usize,
    #[serde(default)]
    pub hops: Vec<Hop>,
    /// The bot's conversation where it started, which shows its card. None: it has no card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_in: Option<ThreadId>,
    #[serde(default)]
    pub shown: Shown,
    /// Hand-offs a person allowed beyond the first [MAX_AUTO_HOPS].
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub extra_hops: u32,
    /// A person stopped it. It never goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
    /// Another machine keeps it, and this is the part that came here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<PeerFlow>,
    /// Machines that have not said yet that their part has stopped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unconfirmed: Vec<String>,
    /// Machines a thread of this exchange was launched on. What it hands on there counts here, and stops with this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launched_on: Vec<String>,
    /// Past its age: its card offers nothing any more, and then the flow goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

/// A worker a run in a flow started: its reports resume the run's place, and stay internal when the run was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalWorker {
    pub thread: ThreadId,
    /// The flow the starting run stood in, its hop and parent (none: the run carried no flow).
    #[serde(default)]
    pub flow: Option<String>,
    #[serde(default)]
    pub hop: u32,
    #[serde(default)]
    pub parent: Option<String>,
    /// Kept here because the worker can outlive its flow.
    #[serde(default, skip_serializing_if = "Visibility::is_internal")]
    pub visibility: Visibility,
    /// The person's own work that the starting run carried too. The worker is theirs when the exchange is stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<Cursor>,
    pub at_ms: i64,
}

/// Whom visible work is done for. A run works for one of them at a time, besides what a person writes to it. Otherwise its
/// answer, its count and a stop of one exchange would reach another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorksFor {
    /// The person of this conversation: what follows from their own messages and routines.
    Person,
    /// The conversation that asked in this exchange, when it is known.
    Asker(String, Option<ThreadId>),
}

/// The place an input or a run has in an exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placed<Id> {
    pub id: Id,
    pub at: Cursor,
    pub at_ms: i64,
    /// Its thread belongs to no bot, so nothing the thread writes is hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ordinary: bool,
    /// The thread an input went to, or that work wakes later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadId>,
    /// For an input: the run that took it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_by: Option<RunId>,
    /// The person's own work the same run carried. It stays theirs when the exchange is stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<Cursor>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// How the id of the visible part of another machine's exchange begins.
const PEER_PREFIX: &str = "peer_";

/// How the id of an exchange a person started begins. The rest is the id of the person's message.
const ROOT_PREFIX: &str = "root_";

/// Places kept at most, for inputs and for runs (the oldest go first). What lost its place hands nothing on.
pub const PLACES_MAX: usize = 4096;

/// How long a flow past its age stays, so its card can say so.
const CARD_CLOSES_MS: i64 = 60 * 60 * 1000;

/// Waits, processes and watches whose place is kept, at most, and for how long. A wait or a watch can take weeks.
pub const WORK_MAX: usize = 1024;
pub const WORK_TTL_MS: i64 = 90 * FLOW_TTL_MS;

/// How the id of the place of a routine begins.
pub const ROUTINE: &str = "routine";

/// Internal workers kept at most (the oldest go first).
pub const WORKERS_MAX: usize = 1024;

impl Flow {
    /// Whether the result of a request in it is still to come. Hidden board work is answered on the board.
    pub fn has_open_request(&self) -> bool {
        !self.visibility.is_internal()
            && self.hops.iter().any(|h| {
                !h.carried
                    && !h.answers
                    && matches!(h.ret, Return::Open | Return::Owed)
                    && h.about.purpose != Some(goat2_contracts::BotMessagePurposeKnown::Status)
                    && !h.machine.as_ref().is_some_and(|m| m.unknown)
            })
    }

    /// The id all machines know the exchange by.
    pub fn name(&self) -> &str {
        self.peer.as_ref().map_or(&self.id, |p| &p.exchange)
    }

    pub fn max_hops(&self) -> u32 {
        MAX_AUTO_HOPS + self.extra_hops
    }

    /// Whether its budget is used up.
    pub fn is_spent(&self) -> bool {
        self.spent() >= FLOW_HOPS_MAX
    }

    /// The hand-offs that count against [FLOW_HOPS_MAX]. Reports of workers and a board delivery do not.
    fn spent(&self) -> usize {
        self.linked + (self.hops.iter().filter(|h| !h.carried && h.hop > 0)).count()
    }

    fn hop(&self, delivery: &str) -> Option<&Hop> {
        self.hops.iter().find(|h| h.delivery == delivery)
    }

    /// The bots that sent the hops of the chain ending in `delivery`.
    fn senders_up_to(&self, delivery: Option<&str>) -> Vec<&BotId> {
        let mut out = Vec::new();
        let mut at = delivery;
        while let Some(hop) = at.and_then(|d| self.hop(d)) {
            if out.len() > FLOW_HOPS_MAX {
                break;
            }
            out.push(&hop.from);
            at = hop.parent.as_deref();
        }
        out
    }
}

/// Where a run stands in a flow: the delivery it carries (none: it is the flow's root) and that
/// delivery's hop (0 for the root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub flow: String,
    pub hop: u32,
    pub parent: Option<String>,
}

impl Cursor {
    /// The start of the exchange that the person's message `input` leads to. The exchange itself opens with its first
    /// hand-off. All work the message caused has this id, so it shares one count and one budget.
    pub fn root(input: &InputId) -> Self {
        Self {
            flow: format!("{ROOT_PREFIX}{input}"),
            hop: 0,
            parent: None,
        }
    }

    /// Whether this is work for the request `delivery` of `flow`.
    pub fn serves(&self, flow: &str, delivery: &str) -> bool {
        self.flow == flow && self.parent.as_deref() == Some(delivery)
    }

    /// The person's message an exchange with the id `flow` started from.
    pub fn root_input(flow: &str) -> Option<InputId> {
        flow.strip_prefix(ROOT_PREFIX).map(InputId::new)
    }

    /// Whether this work leads back to a person with no hand-off in between.
    pub fn is_root(&self) -> bool {
        self.parent.is_none() && self.flow.starts_with(ROOT_PREFIX)
    }
}

/// Why a hand-off between bots was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The flow reached its hop cap; it stays stopped and only the person starts a new one.
    HopLimitExceeded { hop: u32, max: u32 },
    /// The exchange used up its hand-offs, also when no single chain in it got long.
    RequestLimit { max: usize },
    /// A person stopped the exchange.
    Stopped,
    /// The other machine cannot keep the count, so it gets one message and no more.
    RemoteOutdated { name: String },
    /// The target already handed work along this chain: the work would go round.
    RingDetected { to: BotId },
    /// The target's message to the sender in this flow is still on its way.
    Crossed { with: BotId },
    /// The work would cross from an external boundary into a bot that serves its owner.
    ExternalBoundary,
    /// The sending run is internal but carries no flow the host knows: nothing is handed on.
    FlowUnknown,
    /// The host does not know what caused the sending run: it hands nothing on until a person writes.
    UnknownOrigin,
    /// An internal run messaged another conversation of its own bot.
    OwnConversation,
    /// The flow or the internal mark could not be stored: nothing was sent.
    Unavailable(String),
    /// The same refusal for bots that talk in their own chats, under the reasons their card shows.
    InConversation(Box<Refusal>),
}

impl Refusal {
    /// The wire reason.
    pub fn code(&self) -> &'static str {
        match self {
            Self::HopLimitExceeded { .. } => "board_hop_limit_exceeded",
            Self::RequestLimit { .. } => "board_request_limit",
            Self::Stopped => "exchange_stopped",
            Self::RemoteOutdated { .. } => "remote_outdated",
            Self::RingDetected { .. } => "board_ring_detected",
            Self::Crossed { .. } => "board_crossed_message",
            Self::ExternalBoundary => "board_external_boundary",
            Self::FlowUnknown => "board_flow_unknown",
            Self::UnknownOrigin => "unknown_origin",
            Self::OwnConversation => "board_own_conversation",
            Self::Unavailable(_) => "board_state_unavailable",
            Self::InConversation(refusal) => match refusal.as_ref() {
                Self::HopLimitExceeded { .. } => "hop_limit",
                Self::RequestLimit { .. } => "request_limit",
                Self::Stopped => "exchange_stopped",
                Self::RemoteOutdated { .. } => "remote_outdated",
                Self::RingDetected { .. } => "ring",
                Self::Crossed { .. } => "crossed",
                Self::ExternalBoundary => "external_boundary",
                Self::FlowUnknown => "exchange_unknown",
                Self::UnknownOrigin => "unknown_origin",
                Self::OwnConversation => "own_conversation",
                Self::Unavailable(_) => "exchange_unavailable",
                Self::InConversation(inner) => inner.code(),
            },
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::HopLimitExceeded { hop, max } => format!(
                "This bot-to-bot exchange reached its limit of {max} hand-offs (this would be hop {hop}) and is stopped; only the person can start a new one."
            ),
            Self::RequestLimit { max } => format!(
                "This bot-to-bot exchange used all of its {max} hand-offs and is stopped. A new one starts when a person writes."
            ),
            Self::RemoteOutdated { name } => format!(
                "GOAT on {name} must be updated before bots can go on talking to each other across these machines. Nothing was sent."
            ),
            Self::Stopped => "The person stopped this bot-to-bot exchange. Hand nothing on, and answer in this conversation. A new message of the person starts a new exchange.".to_owned(),
            Self::RingDetected { to } => format!(
                "Bot {to} already handed work along this exchange; sending it there would go round in a ring. Answer the bot that sent you the work instead."
            ),
            Self::Crossed { with } => format!(
                "Bot {with} sent you a message in this exchange that has not reached you yet; answer it when it arrives instead of sending a new one."
            ),
            Self::ExternalBoundary => {
                "Work from an external conversation cannot be handed to a bot that serves its owner."
                    .to_owned()
            }
            Self::Unavailable(why) => format!("Nothing was sent: {why}"),
            Self::InConversation(refusal) => refusal.message(),
            Self::UnknownOrigin => "GOAT cannot tell what started this run, so it cannot hand work to another bot. Answer in this conversation. It is possible again once a person writes here.".to_owned(),
            Self::FlowUnknown => "This internal run belongs to no bot-to-bot exchange GOAT still knows, so it cannot hand work on; finish it and answer on the board.".to_owned(),
            Self::OwnConversation => "Internal board work cannot message another conversation of this bot; answer on the board.".to_owned(),
        }
    }
}

/// A hand-off to check.
#[derive(Debug, Clone)]
pub struct HopRequest<'a> {
    /// What the sending run carries (None: it starts a new flow).
    pub cursor: Option<&'a Cursor>,
    pub from: &'a BotId,
    pub to: &'a BotId,
    pub to_thread: &'a ThreadId,
    pub delivery: &'a str,
    /// Internal for board work. It also decides the flow this hand-off starts when it stands in none.
    pub visibility: Visibility,
    pub from_run: Option<&'a RunId>,
    pub from_thread: Option<&'a ThreadId>,
    pub from_external: bool,
    pub to_external: bool,
    /// `to_thread` belongs to no bot, so it is no bot that serves its owner.
    pub to_ordinary: bool,
    /// The conversation that shows the exchange this hand-off may open.
    pub shown_in: Option<&'a ThreadId>,
    pub about: &'a About,
    /// The other machine, when to_thread is not here.
    pub machine: Option<&'a Remote>,
    pub now_ms: i64,
}

/// Where the work of a board delivery starts.
#[derive(Debug, Clone, Default)]
pub struct BoardStart {
    pub hop: u32,
    /// The exchange that pays for what it hands on (None: it is a new one).
    pub continues: Option<String>,
    pub external: bool,
    pub sealed: bool,
}

/// Who wrote a post on a board: its board, request key and thread, the run, and where that run stood when it posted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostedBy {
    pub board: goat2_contracts::BoardId,
    pub key: String,
    pub thread: ThreadId,
    pub run: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Cursor>,
    /// The run was internal work.
    #[serde(default)]
    pub internal: bool,
    pub at_ms: i64,
}

impl PostedBy {
    pub fn is(&self, board: &goat2_contracts::BoardId, key: &str, thread: &ThreadId) -> bool {
        self.board == *board && self.key == key && self.thread == *thread
    }
}

/// Posts whose writing run is kept (the oldest go first). A wake of a post without it is refused.
pub const POSTS_MAX: usize = 1024;

/// A hand-off that passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub flow: String,
    pub hop: u32,
}

/// Every flow. Pure state: no clock, no disk access beyond [Self::load] and [Self::save].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    #[serde(default)]
    pub flows: Vec<Flow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<InternalWorker>,
    /// Inputs whose place no hand-off or worker says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<Placed<InputId>>,
    /// Where runs in an exchange stood, for work that goes on after they ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stood: Vec<Placed<RunId>>,
    /// Where waits, background processes and pull request watches go on when they wake their thread.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<Placed<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<PostedBy>,
    /// Exchanges of other machines that were stopped before their work came here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_marks: Vec<StopMark>,
    /// Stopped exchanges the host no longer keeps, while work a run of theirs set up can still wake a bot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<StoppedFlow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedFlow {
    pub id: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopMark {
    pub peer: PeerFlow,
    pub at_ms: i64,
}

impl Ledger {
    /// Check a hand-off and record it. A refusal at the hop cap also stops the flow (the caller
    /// stores that too).
    pub fn admit(&mut self, r: &HopRequest<'_>) -> Result<Admitted, Refusal> {
        self.prune(r.now_ms);
        // The first hand-off of a person's work opens its exchange.
        let opened = (r.cursor)
            .filter(|c| c.is_root() && self.open_exchange(&c.flow, r.from, r.now_ms))
            .map(|c| c.flow.clone());
        if let Some(flow) = (r.cursor)
            .filter(|c| c.is_root())
            .and_then(|c| self.flows.iter_mut().find(|f| f.id == c.flow))
            && flow.shown_in.is_none()
        {
            flow.shown_in = r.shown_in.cloned();
        }
        let result = self.admit_known(r);
        // One that was refused before is sent again.
        if let Ok(ok) = &result
            && let Some(flow) = self.flows.iter_mut().find(|f| f.id == ok.flow)
        {
            flow.refused.retain(|known| known.delivery != r.delivery);
        }
        if let Err(refusal) = &result {
            self.note_refused(r, refusal);
        }
        if let Some(id) = &opened
            && result.is_err()
        {
            // A refusal opens nothing, except one that stops the exchange or that its card shows.
            (self.flows).retain(|f| &f.id != id || f.halted || !f.refused.is_empty());
        }
        if result.is_ok() {
            self.prune(r.now_ms);
        }
        result
    }

    /// The card of a visible exchange also shows what was refused, and why.
    pub fn note_refused(&mut self, r: &HopRequest<'_>, refusal: &Refusal) {
        use goat2_contracts::BotExchangeReasonKnown as Reason;
        let reason = match refusal {
            Refusal::HopLimitExceeded { .. } => Reason::HopLimit,
            Refusal::RequestLimit { .. } => Reason::RequestLimit,
            Refusal::RingDetected { .. } => Reason::Ring,
            Refusal::Crossed { .. } => Reason::Crossed,
            Refusal::ExternalBoundary => Reason::ExternalBoundary,
            Refusal::RemoteOutdated { .. } => Reason::RemoteOutdated,
            _ => return,
        };
        let (Some(at), Some(from_thread)) = (r.cursor, r.from_thread) else {
            return;
        };
        let Some(flow) = (self.flows.iter_mut())
            .find(|f| f.id == at.flow && f.shown_in.is_some() && !r.visibility.is_internal())
        else {
            return;
        };
        flow.refused.retain(|known| known.delivery != r.delivery);
        flow.refused.push(Refused {
            delivery: r.delivery.to_owned(),
            from: r.from.clone(),
            from_thread: from_thread.clone(),
            from_run: r.from_run.cloned(),
            to: r.to.clone(),
            to_thread: r.to_thread.clone(),
            at: at.clone(),
            reason,
            about: r.about.clone(),
            machine: r.machine.cloned(),
            at_ms: r.now_ms,
        });
        if flow.refused.len() > REFUSED_MAX {
            flow.refused.remove(0);
        }
        flow.updated_at_ms = r.now_ms;
    }

    /// The flow that pays for the hand-offs of `flow`: the conversation it goes on with, else itself. None: that
    /// conversation is gone.
    fn payer(&self, flow: &Flow) -> Option<usize> {
        let id = flow.continues.as_ref().unwrap_or(&flow.id);
        self.flows.iter().position(|f| &f.id == id)
    }

    fn admit_known(&mut self, r: &HopRequest<'_>) -> Result<Admitted, Refusal> {
        let found = match r.cursor {
            Some(c) => Some((
                self.flows
                    .iter()
                    .position(|f| f.id == c.flow)
                    // Aged out or lost: never a fresh count.
                    .ok_or(Refusal::FlowUnknown)?,
                c,
            )),
            None => None,
        };
        if let Some((index, _)) = &found {
            if self.flows[*index].sealed {
                return Err(Refusal::FlowUnknown);
            }
            let again = self.flows[*index].hop(r.delivery).is_some();
            if !again && self.is_stopped(&self.flows[*index].id) {
                return Err(Refusal::Stopped);
            }
        }
        // Board work that starts in a conversation gets a hidden flow of its own that goes on with the count.
        let linked = found.as_ref().is_some_and(|(index, _)| {
            r.visibility.is_internal() && !self.flows[*index].visibility.is_internal()
        });
        if linked && let Some((index, c)) = found {
            return self.admit_linked(index, c, r);
        }
        let (index, hop, parent) = match found {
            Some((index, c)) => (index, c.hop.saturating_add(1), c.parent.clone()),
            None => {
                self.flows.push(Flow {
                    id: format!("flow_{}", r.delivery),
                    origin: r.from.clone(),
                    visibility: r.visibility,
                    continues: None,
                    external: false,
                    halted: false,
                    sealed: false,
                    linked: 0,
                    shown_in: None,
                    shown: Shown::default(),
                    extra_hops: 0,
                    stopped_at_ms: None,
                    refused: Vec::new(),
                    peer: None,
                    unconfirmed: Vec::new(),
                    over_at_ms: None,
                    launched_on: Vec::new(),
                    hops: Vec::new(),
                    updated_at_ms: r.now_ms,
                });
                (self.flows.len() - 1, 1, None)
            }
        };
        let payer = self.payer(&self.flows[index]).ok_or(Refusal::FlowUnknown)?;
        let again = self.flows[index].hop(r.delivery).is_some();
        if !again && self.flows[payer].spent() >= FLOW_HOPS_MAX {
            return Err(self.used_up(payer, r.now_ms));
        }
        let max = self.flows[payer].max_hops();
        let result = Self::admit_in(&mut self.flows[index], r, hop, parent, max);
        if found.is_none() && result.is_err() {
            self.flows.pop();
        }
        if result.is_ok() && !again && payer != index {
            self.flows[payer].linked += 1;
            self.flows[payer].updated_at_ms = r.now_ms;
        }
        result
    }

    /// Stops the exchange at `payer`, whose budget is spent.
    fn used_up(&mut self, payer: usize, now_ms: i64) -> Refusal {
        self.flows[payer].halted = true;
        self.flows[payer].updated_at_ms = now_ms;
        Refusal::RequestLimit { max: FLOW_HOPS_MAX }
    }

    /// Board work from the conversation at `index`, whose sending run stands at `c`.
    fn admit_linked(
        &mut self,
        index: usize,
        c: &Cursor,
        r: &HopRequest<'_>,
    ) -> Result<Admitted, Refusal> {
        let id = format!("flow_{}", r.delivery);
        if let Some(done) = (self.flows.iter().find(|f| f.id == id)).and_then(|f| f.hop(r.delivery))
        {
            return Ok(Admitted {
                flow: id,
                hop: done.hop,
            });
        }
        if self.flows[index].spent() >= FLOW_HOPS_MAX {
            return Err(self.used_up(index, r.now_ms));
        }
        let hop = c.hop.saturating_add(1);
        let from = &mut self.flows[index];
        let max = from.max_hops();
        if from.halted || hop > max {
            from.halted = true;
            from.updated_at_ms = r.now_ms;
            return Err(Refusal::HopLimitExceeded { hop, max });
        }
        let mut flow = Flow {
            id,
            origin: r.from.clone(),
            visibility: Visibility::Internal,
            continues: Some(from.id.clone()),
            external: from.external,
            halted: false,
            sealed: false,
            linked: 0,
            shown_in: None,
            shown: Shown::default(),
            extra_hops: 0,
            stopped_at_ms: None,
            refused: Vec::new(),
            peer: None,
            unconfirmed: Vec::new(),
            over_at_ms: None,
            launched_on: Vec::new(),
            hops: Vec::new(),
            updated_at_ms: r.now_ms,
        };
        let admitted = Self::admit_in(&mut flow, r, hop, None, max)?;
        self.flows[index].linked += 1;
        self.flows[index].updated_at_ms = r.now_ms;
        self.flows.push(flow);
        Ok(admitted)
    }

    /// The highest hop among the hand-offs `run` sent that `settled` says are answered.
    pub fn reached_by(&self, run: &RunId, settled: impl Fn(&Hop) -> bool) -> u32 {
        (self.flows.iter().flat_map(|f| &f.hops))
            .filter(|h| h.from_run.as_ref() == Some(run) && settled(h))
            .map(|h| h.hop)
            .max()
            .unwrap_or(0)
    }

    /// `input` stands at `at`. The first place it got stays.
    pub fn place(
        &mut self,
        input: &InputId,
        at: Cursor,
        (thread, ordinary): (&ThreadId, bool),
        now_ms: i64,
    ) -> bool {
        if self.inputs.iter().any(|p| &p.id == input) {
            return false;
        }
        let person = self.worker(thread).and_then(|w| w.person.clone());
        self.inputs.push(Placed {
            id: input.clone(),
            at,
            at_ms: now_ms,
            ordinary,
            thread: Some(thread.clone()),
            taken_by: None,
            person,
        });
        if self.inputs.len() > PLACES_MAX {
            self.inputs.remove(0);
        }
        true
    }

    /// A further wake was joined to the queued `input`: the higher hop of the two holds.
    pub fn join(
        &mut self,
        input: &InputId,
        at: Cursor,
        to: (&ThreadId, bool),
        now_ms: i64,
    ) -> bool {
        match self.inputs.iter_mut().find(|p| &p.id == input) {
            Some(known) if known.at.hop >= at.hop => false,
            Some(known) => {
                known.at = at;
                true
            }
            None => self.place(input, at, to, now_ms),
        }
    }

    /// Whether `inputs` carry work whose run must stay hidden: some of it is internal and its thread is a bot's.
    pub fn hides(&self, inputs: &[InputId]) -> bool {
        let hop = (self.flows.iter().filter(|f| f.visibility.is_internal()))
            .flat_map(|f| &f.hops)
            .any(|h| !h.to_ordinary && h.input.as_ref().is_some_and(|i| inputs.contains(i)));
        let placed = (self.inputs.iter())
            .any(|p| !p.ordinary && inputs.contains(&p.id) && self.is_internal(&p.at.flow));
        hop || placed
    }

    /// Whether the work `input` carries is hidden from the person (true) or belongs in the chat (false). None: it is a
    /// person's own message, or its thread is no bot's.
    pub fn hidden(&self, input: &InputId) -> Option<bool> {
        let hop = (self.flows.iter())
            .flat_map(|f| f.hops.iter().map(move |h| (f, h)))
            .find(|(_, h)| h.input.as_ref() == Some(input));
        if let Some((flow, hop)) = hop {
            return (!hop.to_ordinary).then(|| flow.visibility.is_internal());
        }
        let placed = self.inputs.iter().find(|p| &p.id == input)?;
        (!placed.ordinary).then(|| self.is_internal(&placed.at.flow))
    }

    /// `run` stands at `at`.
    pub fn stand(&mut self, run: &RunId, at: &Cursor, now_ms: i64) -> bool {
        if let Some(known) = self.stood.iter_mut().find(|p| &p.id == run) {
            let changed = &known.at != at;
            known.at = at.clone();
            return changed;
        }
        self.stood.push(Placed {
            id: run.clone(),
            at: at.clone(),
            at_ms: now_ms,
            ordinary: false,
            thread: None,
            taken_by: None,
            person: None,
        });
        if self.stood.len() > PLACES_MAX {
            self.stood.remove(0);
        }
        true
    }

    /// Where `run` stood, also after it ended.
    pub fn stood(&self, run: &RunId) -> Option<Cursor> {
        (self.stood.iter().find(|p| &p.id == run)).map(|p| p.at.clone())
    }

    /// A run standing at `at` set up `work`. The first place it got stays.
    pub fn start_work(
        &mut self,
        work: &str,
        at: Cursor,
        thread: &ThreadId,
        person: Option<Cursor>,
        now_ms: i64,
    ) -> bool {
        if self.work.iter().any(|p| p.id == work) {
            return false;
        }
        self.work.push(Placed {
            id: work.to_owned(),
            at,
            at_ms: now_ms,
            ordinary: false,
            thread: Some(thread.clone()),
            taken_by: None,
            person,
        });
        if self.work.len() > WORK_MAX {
            self.work.remove(0);
        }
        true
    }

    /// `work` goes on from `at`, or from where it already stands when that is further on.
    pub fn raise_work(&mut self, work: &str, at: Cursor, thread: &ThreadId, now_ms: i64) -> bool {
        match self.work.iter_mut().find(|p| p.id == work) {
            Some(known) => {
                known.at_ms = now_ms;
                if at.hop > known.at.hop {
                    known.at = at;
                }
                true
            }
            None => self.start_work(work, at, thread, None, now_ms),
        }
    }

    /// A thread of the exchange `at` stands in is about to be launched on the machine `node`.
    pub fn launch_on(&mut self, at: &Cursor, origin: &BotId, node: &str, now_ms: i64) -> bool {
        let mut changed = at.is_root() && self.open_exchange(&at.flow, origin, now_ms);
        if let Some(flow) = self.flows.iter_mut().find(|f| f.id == at.flow)
            && !flow.launched_on.iter().any(|n| n == node)
        {
            flow.launched_on.push(node.to_owned());
            changed = true;
        }
        changed
    }

    /// Where `work` goes on. In a stopped exchange that is the person's own work, if its run carried any.
    pub fn work_at(&self, work: &str) -> Option<Cursor> {
        let known = self.work.iter().find(|p| p.id == work)?;
        match (&known.person, self.is_withdrawn(&known.at)) {
            (Some(person), true) if !self.is_withdrawn(person) => Some(person.clone()),
            _ => Some(known.at.clone()),
        }
    }

    pub fn end_work(&mut self, work: &str) -> bool {
        let before = self.work.len();
        self.work.retain(|p| p.id != work);
        self.work.len() != before
    }

    /// The input `again` carries on what `original` was for.
    pub fn renew(&mut self, original: &InputId, again: &InputId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if hop.input.as_ref() == Some(original) {
                (hop.input, hop.taken, hop.taken_by) = (Some(again.clone()), false, None);
                changed = true;
            }
        }
        if let Some(known) = self.inputs.iter().find(|p| &p.id == original).cloned()
            && let Some(thread) = known.thread
        {
            changed |= self.place(again, known.at, (&thread, known.ordinary), known.at_ms);
        }
        changed
    }

    /// Whether `thread` was sent a hand-off or a result under `delivery`.
    pub fn has_delivery(&self, thread: &ThreadId, delivery: &str) -> bool {
        (self.flows.iter().flat_map(|f| &f.hops))
            .any(|h| h.delivery == delivery && &h.to_thread == thread)
    }

    /// The request `delivery` of a conversation.
    pub fn request(&self, delivery: &str) -> Option<(&Flow, &Hop)> {
        let flow = (self.flows.iter())
            .find(|f| !f.visibility.is_internal() && f.hop(delivery).is_some())?;
        let hop = flow.hop(delivery)?;
        (!hop.carried && !hop.answers).then_some((flow, hop))
    }

    /// The requests of conversations whose result did not reach the asker, sent to `thread` (none: to any).
    pub fn unreturned(&self, thread: Option<&ThreadId>) -> Vec<String> {
        (self.flows.iter().filter(|f| !f.visibility.is_internal()))
            .flat_map(|f| &f.hops)
            // A request on another machine is settled by that machine ([Ledger::peer_result]).
            .filter(|h| !h.carried && !h.answers && h.machine.is_none())
            .filter(|h| {
                h.from_thread.is_some() || h.asker.as_ref().is_some_and(|a| a.request.is_some())
            })
            .filter(|h| matches!(h.ret, Return::Open | Return::Owed))
            .filter(|h| thread.is_none_or(|t| &h.to_thread == t))
            .map(|h| h.delivery.clone())
            .collect()
    }

    /// The results read by a run that has not ended: the request, the thread that asked and that run.
    pub fn read_by_runs(&self) -> Vec<(String, ThreadId, RunId)> {
        (self.flows.iter().flat_map(|f| &f.hops))
            .filter_map(|h| match &h.ret {
                Return::Read { run } => {
                    Some((h.delivery.clone(), h.from_thread.clone()?, run.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// The inputs of `thread` that go on with the request `delivery` of `flow` (wakes of its commands and waits, answers to
    /// its questions), each with the run that took it.
    pub fn follow_ups(
        &self,
        flow: &str,
        delivery: &str,
        thread: &ThreadId,
    ) -> Vec<(InputId, Option<RunId>)> {
        (self.inputs.iter())
            .filter(|p| p.thread.as_ref() == Some(thread) && p.at.serves(flow, delivery))
            .map(|p| (p.id.clone(), p.taken_by.clone()))
            .collect()
    }

    /// Commands and waits a run set up for the request `delivery` of `flow`, with the thread each wakes.
    pub fn work_for(&self, flow: &str, delivery: &str) -> Vec<(String, ThreadId)> {
        (self.work.iter())
            .filter(|p| p.at.serves(flow, delivery))
            .filter_map(|p| Some((p.id.clone(), p.thread.clone()?)))
            .collect()
    }

    /// `delivery` is settled, with or without an answer. The first word stands.
    pub fn settle(
        &mut self,
        delivery: &str,
        answered: bool,
        result: Option<goat2_contracts::QuotedMessage>,
        now_ms: i64,
    ) -> bool {
        for flow in &mut self.flows {
            let hop = flow
                .hops
                .iter_mut()
                .find(|h| h.delivery == delivery && !h.carried);
            let Some(hop) = hop else { continue };
            if hop.answered.is_some() {
                return false;
            }
            (hop.answered, hop.settled_at_ms, hop.result) = (Some(answered), Some(now_ms), result);
            // The asker goes on with the result, however long it took.
            flow.updated_at_ms = flow.updated_at_ms.max(now_ms);
            return true;
        }
        false
    }

    /// The message with which the result of `delivery` came back, as a line of the card.
    pub fn sent_back(&self, delivery: &str) -> Option<goat2_contracts::QuotedMessage> {
        let answers = |h: &&Hop| h.answers && h.parent.as_deref() == Some(delivery);
        let back = self.flows.iter().flat_map(|f| &f.hops).filter(answers);
        let back = back.max_by_key(|h| h.sent_at_ms)?;
        let about = &back.about;
        Some(goat2_contracts::QuotedMessage {
            excerpt: about
                .preview
                .clone()
                .unwrap_or_else(|| about.subject.clone()),
            message_id: back.input.as_ref().map(ToString::to_string),
            source_thread_id: Some(back.to_thread.clone()),
            ..Default::default()
        })
    }

    /// The request a further request `delivery` was made for.
    pub fn made_for(&self, delivery: &str) -> Option<String> {
        self.request(delivery)?.1.parent.clone()
    }

    /// Whether a person stopped the exchange `flow` belongs to.
    pub fn is_stopped(&self, flow: &str) -> bool {
        let kept = self.flows.iter().find(|f| f.id == flow);
        let payer = kept.and_then(|f| f.continues.as_deref()).unwrap_or(flow);
        (self.flows.iter()).any(|f| f.id == payer && f.stopped_at_ms.is_some())
            || self.stopped.iter().any(|s| s.id == payer || s.id == flow)
    }

    /// Whether the work at `at` was made by a stopped exchange. Work of the person themselves was not.
    pub fn is_withdrawn(&self, at: &Cursor) -> bool {
        !at.is_root() && self.is_stopped(&at.flow)
    }

    /// Whether `input` carries work of a stopped exchange.
    pub fn withdrawn(&self, input: &InputId) -> bool {
        let hop = (self.flows.iter()).any(|f| {
            (f.hops.iter())
                .any(|h| h.input.as_ref() == Some(input) && !(h.carried && h.parent.is_none()))
                && self.is_stopped(&f.id)
        });
        hop || (self.inputs.iter())
            .any(|p| &p.id == input && !self.goes_on(&p.person) && self.is_withdrawn(&p.at))
    }

    /// Whether the work something was set up for besides still goes on.
    pub fn goes_on(&self, besides: &Option<Cursor>) -> bool {
        besides.as_ref().is_some_and(|at| !self.is_withdrawn(at))
    }

    /// Whom `input` is worked on for, when a person can see that work. None: it stands in no exchange, as a person's own
    /// message, or it is hidden.
    pub fn works_for(&self, input: &InputId) -> Option<WorksFor> {
        let hop = (self.flows.iter())
            .flat_map(|f| f.hops.iter().map(move |h| (f, h)))
            .find(|(_, h)| h.input.as_ref() == Some(input));
        let (flow, parent) = match hop {
            Some((flow, h)) if h.carried => (flow.id.as_str(), h.parent.as_deref()),
            Some((flow, h)) => (flow.id.as_str(), Some(h.delivery.as_str())),
            None => {
                let at = &self.inputs.iter().find(|p| &p.id == input)?.at;
                (at.flow.as_str(), at.parent.as_deref())
            }
        };
        (!self.is_internal(flow)).then(|| self.asker_of(flow, parent))
    }

    /// Who asked for the work that stands at `parent` of `flow`. An answer goes on with the work its request was made for.
    fn asker_of(&self, flow: &str, parent: Option<&str>) -> WorksFor {
        let hops = self
            .flows
            .iter()
            .filter(|f| f.id == flow)
            .flat_map(|f| &f.hops);
        let known: Vec<&Hop> = hops.collect();
        let mut at = parent;
        // As long as the exchange at most. The bound ends a damaged one.
        for _ in 0..=known.len() {
            let Some(delivery) = at else {
                break;
            };
            let Some(hop) = known.iter().find(|h| h.delivery == delivery) else {
                return WorksFor::Asker(flow.to_owned(), None);
            };
            if !hop.answers && !hop.carried {
                return WorksFor::Asker(flow.to_owned(), hop.asked_from().cloned());
            }
            let request = known
                .iter()
                .find(|h| Some(&h.delivery) == hop.parent.as_ref());
            at = match hop.answers {
                true => request.and_then(|h| h.parent.as_deref()),
                false => hop.parent.as_deref(),
            };
        }
        match flow.starts_with(ROOT_PREFIX) {
            true => WorksFor::Person,
            false => WorksFor::Asker(flow.to_owned(), None),
        }
    }

    /// Whom the run `run` works for so far.
    pub fn run_works_for(&self, run: &RunId) -> Option<WorksFor> {
        let hops = (self.flows.iter().flat_map(|f| &f.hops))
            .filter(|h| h.taken_by.as_ref() == Some(run))
            .filter_map(|h| h.input.as_ref());
        let placed = (self.inputs.iter())
            .filter(|p| p.taken_by.as_ref() == Some(run))
            .map(|p| &p.id);
        hops.chain(placed).find_map(|input| self.works_for(input))
    }

    /// The machines that got work of the exchange `id`.
    pub fn machines_of(&self, id: &str) -> Vec<String> {
        let mut nodes: Vec<String> = (self.flows.iter())
            .filter(|f| f.id == id || f.continues.as_deref() == Some(id))
            .flat_map(|f| &f.hops)
            .filter_map(|h| h.machine.as_ref())
            .map(|m| m.node.clone())
            .chain((self.flows.iter().filter(|f| f.id == id)).flat_map(|f| f.launched_on.clone()))
            .collect();
        nodes.sort();
        nodes.dedup();
        nodes
    }

    /// Every part this machine has of the exchange that all machines call `name`. More than one, when its work came here
    /// from several machines.
    pub fn parts_of(&self, name: &str) -> Vec<&Flow> {
        self.flows.iter().filter(|f| f.name() == name).collect()
    }

    /// The flow that holds the work of `peer`'s exchange here, opened when it is new. Err: it was stopped already.
    pub fn open_peer(
        &mut self,
        peer: &PeerFlow,
        origin: &BotId,
        visibility: Visibility,
        now_ms: i64,
    ) -> Result<String, Refusal> {
        self.prune(now_ms);
        if self.stop_marks.iter().any(|m| &m.peer == peer) {
            return Err(Refusal::Stopped);
        }
        if let Some(known) = self.flows.iter().find(|f| f.peer.as_ref() == Some(peer)) {
            return Ok(known.id.clone());
        }
        let kind = match visibility.is_internal() {
            true => "hidden-peer_",
            false => PEER_PREFIX,
        };
        let id = format!("{kind}{}_{}", peer.node, peer.exchange);
        self.open_exchange(&id, origin, now_ms);
        if let Some(flow) = self.flows.iter_mut().find(|f| f.id == id) {
            (flow.visibility, flow.peer) = (visibility, Some(peer.clone()));
        }
        Ok(id)
    }

    /// The threads that got work of the exchange `id`.
    pub fn threads_of(&self, id: &str) -> BTreeSet<ThreadId> {
        let ours = |flow: &str| {
            flow == id
                || (self.flows.iter()).any(|f| f.id == flow && f.continues.as_deref() == Some(id))
        };
        let hops = (self.flows.iter().filter(|f| ours(&f.id)))
            .flat_map(|f| &f.hops)
            .map(|h| h.to_thread.clone());
        let workers = (self.workers.iter())
            .filter(|w| !self.goes_on(&w.person))
            .filter(|w| {
                w.flow.as_deref().is_some_and(ours)
                    || w.person.as_ref().is_some_and(|at| ours(&at.flow))
            })
            .map(|w| w.thread.clone());
        let placed = (self.inputs.iter())
            .filter(|p| !self.goes_on(&p.person) && !p.at.is_root())
            .filter(|p| ours(&p.at.flow) || p.person.as_ref().is_some_and(|at| ours(&at.flow)))
            .filter_map(|p| p.thread.clone());
        hops.chain(workers).chain(placed).collect()
    }

    /// Waits, processes and watches stopped exchanges set up, with the thread each would wake. What a run set up that also
    /// carried a person's message stays theirs.
    pub fn withdrawn_work(&self) -> Vec<(String, ThreadId)> {
        (self.work.iter())
            // A routine is the person's to delete. What it starts from then on hands nothing on.
            .filter(|p| !p.id.starts_with(ROUTINE))
            .filter(|p| !self.goes_on(&p.person) && self.is_withdrawn(&p.at))
            .filter_map(|p| Some((p.id.clone(), p.thread.clone()?)))
            .collect()
    }

    /// A person stops the exchange `id`: no hand-off passes in it from now on, and no result comes back.
    pub fn stop(&mut self, id: &str, now_ms: i64) -> bool {
        let machines = self.machines_of(id);
        let Some(flow) = self.flows.iter_mut().find(|f| f.id == id) else {
            return false;
        };
        if flow.stopped_at_ms.is_some() {
            return false;
        }
        (flow.stopped_at_ms, flow.updated_at_ms) = (Some(now_ms), now_ms);
        flow.unconfirmed = machines;
        for hop in &mut flow.hops {
            if !hop.carried && matches!(hop.ret, Return::Open | Return::Owed) {
                hop.ret = Return::Dropped;
            }
        }
        true
    }

    /// A person lets the exchange `id` go on after its hop limit: four more hand-offs. The hand-off the limit refused last.
    pub fn allow_more(&mut self, id: &str, now_ms: i64) -> Option<Refused> {
        use goat2_contracts::BotExchangeReasonKnown::HopLimit;
        for flow in &mut self.flows {
            if flow.id == id || flow.continues.as_deref() == Some(id) {
                flow.halted = false;
            }
        }
        let flow = self.flows.iter_mut().find(|f| f.id == id)?;
        flow.extra_hops += MAX_AUTO_HOPS;
        flow.updated_at_ms = now_ms;
        let last = flow.refused.iter().rposition(|r| r.reason == HopLimit);
        let refused = last.map(|at| flow.refused.remove(at));
        flow.refused.retain(|r| r.reason != HopLimit);
        refused
    }

    pub fn set_return(&mut self, delivery: &str, ret: Return) -> bool {
        let found = (self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()))
            .find(|h| h.delivery == delivery && !h.carried);
        found.is_some_and(|h| std::mem::replace(&mut h.ret, ret.clone()) != ret)
    }

    /// `run` ended: what it read is read.
    pub fn read_for_good(&mut self, run: &RunId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if matches!(&hop.ret, Return::Read { run: by } if by == run) {
                hop.ret = Return::Done;
                changed = true;
            }
        }
        changed
    }

    /// The result of `delivery` goes back as the input `key`. The run that takes it stands where the asker stood, at the
    /// hop of the request. False when the result is not owed (any more).
    pub fn owe(&mut self, flow: &str, delivery: &str, key: &str) -> bool {
        let Some(flow) = self.flows.iter_mut().find(|f| f.id == flow) else {
            return false;
        };
        let Some(at) = (flow.hops.iter()).position(|h| h.delivery == delivery) else {
            return false;
        };
        if !matches!(flow.hops[at].ret, Return::Open | Return::Owed) {
            return false;
        }
        let Some(asker) = flow.hops[at].from_thread.clone() else {
            return false;
        };
        flow.hops[at].ret = Return::Owed;
        if flow.hop(key).is_none() {
            let request = &flow.hops[at];
            let back = Hop {
                delivery: key.to_owned(),
                to: request.from.clone(),
                to_thread: asker,
                input: None,
                taken: false,
                carried: true,
                from_run: None,
                taken_by: None,
                from_thread: None,
                asker: None,
                machine: None,
                ret: Return::Open,
                ..request.clone()
            };
            flow.hops.push(back);
        }
        true
    }

    /// The engine did not take `inputs` into `run`: they wait again.
    pub fn untake(&mut self, inputs: &[InputId], run: &RunId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if hop.taken_by.as_ref() == Some(run)
                && hop.input.as_ref().is_some_and(|i| inputs.contains(i))
            {
                (hop.taken, hop.taken_by) = (false, None);
                changed = true;
            }
        }
        for placed in self.inputs.iter_mut().filter(|p| inputs.contains(&p.id)) {
            changed |= placed.taken_by.take().is_some();
        }
        changed
    }

    /// `run` is the one that took `inputs`.
    pub fn taken_by(&mut self, inputs: &[InputId], run: &RunId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if hop.input.as_ref().is_some_and(|i| inputs.contains(i))
                && hop.taken_by.as_ref() != Some(run)
            {
                hop.taken_by = Some(run.clone());
                changed = true;
            }
        }
        for placed in self.inputs.iter_mut().filter(|p| inputs.contains(&p.id)) {
            changed |= placed.taken_by.as_ref() != Some(run);
            placed.taken_by = Some(run.clone());
        }
        changed
    }

    /// A board delivery starts a flow at `to`, where `start` says: the run that takes it stands there. The same delivery
    /// again keeps its flow.
    pub fn open_board(
        &mut self,
        to: &BotId,
        to_thread: &ThreadId,
        delivery: &str,
        start: BoardStart,
        now_ms: i64,
    ) -> Admitted {
        self.prune(now_ms);
        let id = format!("flow_{delivery}");
        if let Some(known) = self.flows.iter().find(|f| f.id == id) {
            let hop = known.hop(delivery).map_or(0, |h| h.hop);
            return Admitted { flow: id, hop };
        }
        self.flows.push(Flow {
            id: id.clone(),
            origin: to.clone(),
            visibility: Visibility::Internal,
            continues: start.continues,
            external: start.external,
            halted: false,
            sealed: start.sealed,
            linked: 0,
            shown_in: None,
            shown: Shown::default(),
            extra_hops: 0,
            stopped_at_ms: None,
            refused: Vec::new(),
            peer: None,
            unconfirmed: Vec::new(),
            over_at_ms: None,
            launched_on: Vec::new(),
            hops: vec![Hop {
                delivery: delivery.to_owned(),
                from: to.clone(),
                to: to.clone(),
                to_thread: to_thread.clone(),
                hop: start.hop,
                parent: None,
                input: None,
                taken: false,
                // No hand-off: it uses up nothing of the budget.
                carried: start.hop > 0,
                from_run: None,
                taken_by: None,
                from_thread: None,
                sent_at_ms: now_ms,
                answers: false,
                ret: Return::Open,
                to_ordinary: false,
                about: About::default(),
                answered: None,
                settled_at_ms: None,
                result: None,
                machine: None,
                asker: None,
            }],
            updated_at_ms: now_ms,
        });
        self.prune(now_ms);
        Admitted {
            flow: id,
            hop: start.hop,
        }
    }

    /// How a board delivery starts that goes on with the work at `at` of the same bot: hidden, at the same hop, and paid
    /// for by the same exchange. None: that exchange is gone.
    pub fn continue_on_board(
        &mut self,
        at: &Cursor,
        bot: &BotId,
        now_ms: i64,
    ) -> Option<BoardStart> {
        if at.is_root() {
            self.open_exchange(&at.flow, bot, now_ms);
        }
        let flow = self.flows.iter().find(|f| f.id == at.flow)?;
        Some(BoardStart {
            hop: at.hop,
            continues: flow.continues.clone().or_else(|| Some(flow.id.clone())),
            external: flow.external,
            sealed: flow.sealed,
        })
    }

    /// Opens the exchange `id` of a person's work, if it is not open yet. True when this call opened it.
    fn open_exchange(&mut self, id: &str, origin: &BotId, now_ms: i64) -> bool {
        if self.flows.iter().any(|f| f.id == id) {
            return false;
        }
        self.flows.push(Flow {
            id: id.to_owned(),
            origin: origin.clone(),
            visibility: Visibility::Conversation,
            continues: None,
            external: false,
            halted: false,
            sealed: false,
            linked: 0,
            shown_in: None,
            shown: Shown::default(),
            extra_hops: 0,
            // Forgotten after a person stopped it: it opens as it was.
            stopped_at_ms: (self.stopped.iter().find(|s| s.id == id)).map(|s| s.at_ms),
            refused: Vec::new(),
            peer: None,
            unconfirmed: Vec::new(),
            over_at_ms: None,
            launched_on: Vec::new(),
            hops: Vec::new(),
            updated_at_ms: now_ms,
        });
        true
    }

    fn admit_in(
        flow: &mut Flow,
        r: &HopRequest<'_>,
        hop: u32,
        parent: Option<String>,
        max: u32,
    ) -> Result<Admitted, Refusal> {
        if let Some(done) = flow.hop(r.delivery) {
            // The same send again (a retry): the hop it made stands.
            return Ok(Admitted {
                flow: flow.id.clone(),
                hop: done.hop,
            });
        }
        if flow.halted || hop > max {
            flow.halted = true;
            flow.updated_at_ms = r.now_ms;
            return Err(Refusal::HopLimitExceeded { hop, max });
        }
        if (flow.external || r.from_external) && !r.to_external && !r.to_ordinary {
            return Err(Refusal::ExternalBoundary);
        }
        let answers = parent
            .as_deref()
            .and_then(|d| flow.hop(d))
            .is_some_and(|h| &h.from == r.to);
        if !answers && flow.senders_up_to(parent.as_deref()).contains(&r.to) {
            return Err(Refusal::RingDetected { to: r.to.clone() });
        }
        if flow.hops.iter().any(|h| {
            &h.from == r.to
                && &h.to == r.from
                && !h.taken
                && Some(h.delivery.as_str()) != parent.as_deref()
        }) {
            return Err(Refusal::Crossed { with: r.to.clone() });
        }
        let back = (parent.as_deref().and_then(|d| flow.hop(d)))
            .is_some_and(|h| !h.answers && !h.carried && h.asked_from() == Some(r.to_thread));
        // A question back to the bot that asked is a request of its own.
        let back =
            back && r.about.purpose != Some(goat2_contracts::BotMessagePurposeKnown::Question);
        flow.external |= r.from_external || r.to_external;
        flow.updated_at_ms = r.now_ms;
        flow.hops.push(Hop {
            delivery: r.delivery.to_owned(),
            from: r.from.clone(),
            to: r.to.clone(),
            to_thread: r.to_thread.clone(),
            hop,
            parent,
            input: None,
            // Nothing here can take what went to another machine, so it is not on its way here either.
            taken: r.machine.is_some(),
            carried: false,
            from_run: r.from_run.cloned(),
            taken_by: None,
            from_thread: r.from_thread.cloned(),
            sent_at_ms: r.now_ms,
            answers: back,
            ret: match r.machine {
                // That machine says nothing about how it ends.
                Some(machine) if machine.outdated => Return::Done,
                _ => Return::Open,
            },
            to_ordinary: r.to_ordinary,
            about: r.about.clone(),
            answered: None,
            settled_at_ms: None,
            result: None,
            machine: r.machine.cloned(),
            asker: None,
        });
        Ok(Admitted {
            flow: flow.id.clone(),
            hop,
        })
    }

    /// The send of `delivery` did not happen: its hop goes (and its flow, when nothing is left).
    pub fn revoke(&mut self, flow: &str, delivery: &str) -> bool {
        let Some(index) = self.flows.iter().position(|f| f.id == flow) else {
            return false;
        };
        let before = self.flows[index].hops.len();
        self.flows[index].hops.retain(|h| h.delivery != delivery);
        let changed = self.flows[index].hops.len() != before;
        let continues = self.flows[index].continues.clone();
        self.drop_if_empty(flow);
        if changed && let Some(id) = continues {
            if let Some(payer) = self.flows.iter_mut().find(|f| f.id == id) {
                payer.linked = payer.linked.saturating_sub(1);
            }
            self.drop_if_empty(&id);
        }
        changed
    }

    /// The machine `delivery` went to did not take it: its hop goes, and the card shows it with the reason.
    pub fn not_taken(
        &mut self,
        flow: &str,
        delivery: &str,
        reason: goat2_contracts::BotExchangeReasonKnown,
        now_ms: i64,
    ) -> bool {
        use goat2_contracts::BotExchangeReasonKnown::{HopLimit, RequestLimit};
        if let Some(flow) = self.flows.iter_mut().find(|f| f.id == flow) {
            let hop = flow.hops.iter().find(|h| h.delivery == delivery).cloned();
            flow.halted |= matches!(reason, HopLimit | RequestLimit);
            if flow.shown_in.is_some()
                && !flow.visibility.is_internal()
                && let Some(hop) = hop
                && let Some(from_thread) = hop.from_thread
            {
                flow.refused.push(Refused {
                    delivery: hop.delivery,
                    from: hop.from,
                    from_thread,
                    from_run: hop.from_run,
                    to: hop.to,
                    to_thread: hop.to_thread,
                    at: Cursor {
                        flow: flow.id.clone(),
                        hop: hop.hop.saturating_sub(1),
                        parent: hop.parent,
                    },
                    reason,
                    about: hop.about,
                    machine: hop.machine,
                    at_ms: now_ms,
                });
                if flow.refused.len() > REFUSED_MAX {
                    flow.refused.remove(0);
                }
                flow.updated_at_ms = now_ms;
            }
        }
        self.revoke(flow, delivery)
    }

    fn drop_if_empty(&mut self, flow: &str) {
        (self.flows).retain(|f| {
            f.id != flow || f.halted || f.linked > 0 || !f.hops.is_empty() || !f.refused.is_empty()
        });
    }

    /// `thread` accepted the input `delivery` made.
    pub fn accepted(&mut self, thread: &ThreadId, delivery: &str, input: &InputId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if &hop.to_thread == thread && hop.delivery == delivery && hop.input.is_none() {
                hop.input = Some(input.clone());
                if let Some(machine) = &mut hop.machine {
                    machine.unknown = false;
                }
                changed = true;
            }
        }
        changed
    }

    /// Whether the work of `flow` is hidden from the person. A flow the host no longer has counts as hidden, unless its
    /// id says that a person could see it.
    pub fn is_internal(&self, flow: &str) -> bool {
        let visible = flow.starts_with(ROOT_PREFIX) || flow.starts_with(PEER_PREFIX);
        (self.flows.iter().find(|f| f.id == flow)).map_or(!visible, |f| f.visibility.is_internal())
    }

    /// A run took `inputs`: the hops they carry are no longer on their way. Returns whether anything changed and where
    /// the run stands, if anywhere: in an internal flow before a conversation, else at the highest hop. Its hop is the
    /// highest of all it carries, so taking two kinds of work never lowers a count.
    pub fn take(&mut self, inputs: &[InputId]) -> (bool, Option<Cursor>) {
        let mut changed = false;
        let mut best: Option<(bool, Cursor)> = None;
        let mut highest = 0;
        for flow in &mut self.flows {
            let internal = flow.visibility.is_internal();
            for hop in &mut flow.hops {
                if !hop.input.as_ref().is_some_and(|i| inputs.contains(i)) {
                    continue;
                }
                changed |= !hop.taken;
                hop.taken = true;
                highest = highest.max(hop.hop);
                if (best.as_ref()).is_none_or(|(i, b)| (internal, hop.hop) > (*i, b.hop)) {
                    let at = Cursor {
                        flow: flow.id.clone(),
                        hop: hop.hop,
                        parent: if hop.carried {
                            hop.parent.clone()
                        } else {
                            Some(hop.delivery.clone())
                        },
                    };
                    best = Some((internal, at));
                }
            }
        }
        let at = best.map(|(_, at)| Cursor { hop: highest, ..at });
        (changed, at)
    }

    /// A run standing at `at` (none: an internal run in no flow) started `thread`.
    pub fn add_worker(
        &mut self,
        thread: &ThreadId,
        at: Option<&Cursor>,
        visibility: Visibility,
        person: Option<Cursor>,
        now_ms: i64,
    ) -> bool {
        if self.workers.iter().any(|w| &w.thread == thread) {
            return false;
        }
        self.workers.push(InternalWorker {
            thread: thread.clone(),
            flow: at.map(|c| c.flow.clone()),
            hop: at.map_or(0, |c| c.hop),
            parent: at.and_then(|c| c.parent.clone()),
            visibility,
            person,
            at_ms: now_ms,
        });
        if self.workers.len() > WORKERS_MAX {
            self.workers.remove(0);
        }
        true
    }

    /// The worker `thread`, if a run in a flow or an internal run started it.
    pub fn worker(&self, thread: &ThreadId) -> Option<&InternalWorker> {
        self.workers.iter().find(|w| &w.thread == thread)
    }

    /// The report `input` of `worker` reached `to_thread` of bot `to`: the run that takes it
    /// stands where the run that started the worker stood. False when that flow is gone.
    pub fn carry(
        &mut self,
        worker: &InternalWorker,
        to: &BotId,
        to_thread: &ThreadId,
        input: &InputId,
        now_ms: i64,
    ) -> bool {
        let Some(flow) = worker
            .flow
            .as_ref()
            .and_then(|id| self.flows.iter_mut().find(|f| &f.id == id))
        else {
            return false;
        };
        let delivery = format!("worker:{}:{input}", worker.thread);
        if flow.hops.iter().any(|h| h.delivery == delivery) {
            return false;
        }
        flow.updated_at_ms = now_ms;
        flow.hops.push(Hop {
            delivery,
            from: to.clone(),
            to: to.clone(),
            to_thread: to_thread.clone(),
            hop: worker.hop,
            parent: worker.parent.clone(),
            input: Some(input.clone()),
            taken: false,
            carried: true,
            from_run: None,
            taken_by: None,
            from_thread: None,
            sent_at_ms: now_ms,
            answers: false,
            ret: Return::Open,
            to_ordinary: false,
            about: About::default(),
            answered: None,
            settled_at_ms: None,
            result: None,
            machine: None,
            asker: None,
        });
        true
    }

    /// Whether a hop sent to `thread` waits for its input.
    pub fn awaits_input(&self, thread: &ThreadId) -> bool {
        self.flows
            .iter()
            .flat_map(|f| f.hops.iter())
            .any(|h| &h.to_thread == thread && h.input.is_none())
    }

    /// The threads with a hop whose input is not known yet.
    pub fn threads_awaiting_input(&self) -> BTreeSet<ThreadId> {
        self.flows
            .iter()
            .flat_map(|f| f.hops.iter())
            .filter(|h| h.input.is_none())
            .map(|h| h.to_thread.clone())
            .collect()
    }

    /// The flows `bot` takes part in, most recently active first.
    pub fn of_bot(&self, bot: &BotId) -> Vec<&Flow> {
        let mut out: Vec<&Flow> = self
            .flows
            .iter()
            .filter(|f| &f.origin == bot || f.hops.iter().any(|h| &h.from == bot || &h.to == bot))
            .collect();
        out.sort_by_key(|f| std::cmp::Reverse(f.updated_at_ms));
        out
    }

    /// Flows past their age go, except one a request is still open in. One with a card first offers nothing on it any
    /// more. Past [FLOWS_MAX] the least recently active go, those with nothing open first.
    pub fn prune(&mut self, now_ms: i64) {
        for flow in &mut self.flows {
            let age = now_ms.saturating_sub(flow.updated_at_ms);
            let ttl = match flow.has_open_request() {
                true => WORK_TTL_MS,
                false => FLOW_TTL_MS,
            };
            flow.over_at_ms = (age >= ttl).then(|| flow.over_at_ms.unwrap_or(now_ms));
        }
        let stopped: Vec<StoppedFlow> = (self.flows.iter())
            .filter(|f| self.is_stopped(&f.id))
            .map(|f| StoppedFlow {
                id: f.id.clone(),
                at_ms: f.stopped_at_ms.unwrap_or(now_ms),
            })
            .collect();
        self.flows.retain(|f| match (f.over_at_ms, &f.shown_in) {
            (Some(over), Some(_)) => now_ms.saturating_sub(over) < CARD_CLOSES_MS,
            (Some(_), None) => false,
            (None, _) => true,
        });
        if self.flows.len() > FLOWS_MAX {
            (self.flows)
                .sort_by_key(|f| std::cmp::Reverse((f.has_open_request(), f.updated_at_ms)));
            self.flows.truncate(FLOWS_MAX);
        }
        self.workers
            .retain(|w| now_ms.saturating_sub(w.at_ms) < FLOW_TTL_MS);
        self.inputs
            .retain(|p| now_ms.saturating_sub(p.at_ms) < FLOW_TTL_MS);
        self.stood
            .retain(|p| now_ms.saturating_sub(p.at_ms) < FLOW_TTL_MS);
        self.work
            .retain(|p| now_ms.saturating_sub(p.at_ms) < WORK_TTL_MS);
        self.posts
            .retain(|p| now_ms.saturating_sub(p.at_ms) < FLOW_TTL_MS);
        let forgotten = |id: &String| !self.flows.iter().any(|f| &f.id == id);
        for stopped in stopped.into_iter().filter(|s| forgotten(&s.id)) {
            if !self.stopped.iter().any(|s| s.id == stopped.id) {
                self.stopped.push(stopped);
            }
        }
        let places = (self.work.iter().map(|p| &p.at.flow))
            .chain(self.inputs.iter().map(|p| &p.at.flow))
            .chain(self.stood.iter().map(|p| &p.at.flow));
        let in_use: std::collections::HashSet<&String> = places.collect();
        self.stopped.retain(|s| in_use.contains(&s.id));
        self.stop_marks
            .retain(|m| now_ms.saturating_sub(m.at_ms) < STOP_MARK_TTL_MS);
    }

    /// Read them; a missing file is none.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::read(path.with_file_name(OLD_FLOWS_FILE)) {
                    Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
                    Err(err) => Err(err),
                }
            }
            Err(err) => Err(err),
        }
    }

    /// Write them whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    }
}
