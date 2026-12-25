//! The plain rules of bot-to-bot flows: what a flow and a hop are, which hand-off passes, and how flows are stored.
//! No clock, no host: [super] calls in with what it knows.

use std::collections::BTreeSet;
use std::path::Path;

use goat2_board::limits::MAX_AUTO_HOPS;
use goat2_contracts::{BotId, InputId, RunId, ThreadId};
use serde::{Deserialize, Serialize};

/// The file the host keeps flows in.
pub const FLOWS_FILE: &str = "bot-board-flows.json";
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
}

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
    pub at_ms: i64,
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
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// How the id of an exchange a person started begins. The rest is the id of the person's message.
const ROOT_PREFIX: &str = "root_";

/// Places kept at most, for inputs and for runs (the oldest go first). What lost its place hands nothing on.
pub const PLACES_MAX: usize = 4096;

/// Waits, processes and watches whose place is kept, at most, and for how long. A wait or a watch can take weeks.
pub const WORK_MAX: usize = 1024;
pub const WORK_TTL_MS: i64 = 90 * FLOW_TTL_MS;

/// Internal workers kept at most (the oldest go first).
pub const WORKERS_MAX: usize = 1024;

impl Flow {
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
        let result = self.admit_known(r);
        if let Some(id) = &opened
            && result.is_err()
        {
            // A refusal opens nothing, except one that stops the exchange.
            self.flows.retain(|f| &f.id != id || f.halted);
        }
        if result.is_ok() {
            self.prune(r.now_ms);
        }
        result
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
        if (found.as_ref()).is_some_and(|(index, _)| self.flows[*index].sealed) {
            return Err(Refusal::FlowUnknown);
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
        let result = Self::admit_in(&mut self.flows[index], r, hop, parent);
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
        if from.halted || hop > MAX_AUTO_HOPS {
            from.halted = true;
            from.updated_at_ms = r.now_ms;
            return Err(Refusal::HopLimitExceeded {
                hop,
                max: MAX_AUTO_HOPS,
            });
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
            hops: Vec::new(),
            updated_at_ms: r.now_ms,
        };
        let admitted = Self::admit_in(&mut flow, r, hop, None)?;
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
    pub fn place(&mut self, input: &InputId, at: Cursor, ordinary: bool, now_ms: i64) -> bool {
        if self.inputs.iter().any(|p| &p.id == input) {
            return false;
        }
        self.inputs.push(Placed {
            id: input.clone(),
            at,
            at_ms: now_ms,
            ordinary,
        });
        if self.inputs.len() > PLACES_MAX {
            self.inputs.remove(0);
        }
        true
    }

    /// A further wake was joined to the queued `input`: the higher hop of the two holds.
    pub fn join(&mut self, input: &InputId, at: Cursor, ordinary: bool, now_ms: i64) -> bool {
        match self.inputs.iter_mut().find(|p| &p.id == input) {
            Some(known) if known.at.hop >= at.hop => false,
            Some(known) => {
                known.at = at;
                true
            }
            None => self.place(input, at, ordinary, now_ms),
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
    pub fn start_work(&mut self, work: &str, at: Cursor, now_ms: i64) -> bool {
        if self.work.iter().any(|p| p.id == work) {
            return false;
        }
        self.work.push(Placed {
            id: work.to_owned(),
            at,
            at_ms: now_ms,
            ordinary: false,
        });
        if self.work.len() > WORK_MAX {
            self.work.remove(0);
        }
        true
    }

    pub fn work_at(&self, work: &str) -> Option<Cursor> {
        (self.work.iter().find(|p| p.id == work)).map(|p| p.at.clone())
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
        if let Some(known) = self.inputs.iter().find(|p| &p.id == original).cloned() {
            changed |= self.place(again, known.at, known.ordinary, known.at_ms);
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
            .filter(|h| !h.carried && !h.answers && h.from_thread.is_some())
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
    ) -> Result<Admitted, Refusal> {
        if let Some(done) = flow.hop(r.delivery) {
            // The same send again (a retry): the hop it made stands.
            return Ok(Admitted {
                flow: flow.id.clone(),
                hop: done.hop,
            });
        }
        if flow.halted || hop > MAX_AUTO_HOPS {
            flow.halted = true;
            flow.updated_at_ms = r.now_ms;
            return Err(Refusal::HopLimitExceeded {
                hop,
                max: MAX_AUTO_HOPS,
            });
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
        let back = (parent.as_deref().and_then(|d| flow.hop(d))).is_some_and(|h| {
            !h.answers && !h.carried && h.from_thread.as_ref() == Some(r.to_thread)
        });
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
            taken: false,
            carried: false,
            from_run: r.from_run.cloned(),
            taken_by: None,
            from_thread: r.from_thread.cloned(),
            sent_at_ms: r.now_ms,
            answers: back,
            ret: Return::Open,
            to_ordinary: r.to_ordinary,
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

    fn drop_if_empty(&mut self, flow: &str) {
        (self.flows).retain(|f| f.id != flow || f.halted || f.linked > 0 || !f.hops.is_empty());
    }

    /// `thread` accepted the input `delivery` made.
    pub fn accepted(&mut self, thread: &ThreadId, delivery: &str, input: &InputId) -> bool {
        let mut changed = false;
        for hop in self.flows.iter_mut().flat_map(|f| f.hops.iter_mut()) {
            if &hop.to_thread == thread && hop.delivery == delivery && hop.input.is_none() {
                hop.input = Some(input.clone());
                changed = true;
            }
        }
        changed
    }

    /// Whether the work of `flow` is hidden from the person. A flow the host no longer has counts as hidden, except one
    /// a person's message starts, which may not have opened yet.
    pub fn is_internal(&self, flow: &str) -> bool {
        (self.flows.iter().find(|f| f.id == flow)).map_or(!flow.starts_with(ROOT_PREFIX), |f| {
            f.visibility.is_internal()
        })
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

    /// Flows past their age go; past [FLOWS_MAX] the least recently active go.
    pub fn prune(&mut self, now_ms: i64) {
        self.flows
            .retain(|f| now_ms.saturating_sub(f.updated_at_ms) < FLOW_TTL_MS);
        if self.flows.len() > FLOWS_MAX {
            self.flows
                .sort_by_key(|f| std::cmp::Reverse(f.updated_at_ms));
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
    }

    /// Read them; a missing file is none.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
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
