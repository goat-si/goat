//! Bot-to-bot collaboration over the board (C04): when one bot hands work to another, the work is
//! internal ([ExecutionOrigin::InternalBoard]): the target's run answers no person, posts to no
//! channel and changes no one's notes, and a person's message that runs with it is answered by
//! its own wake afterwards ([super::guards::reply_sink]).
//!
//! Every hand-off between two bots belongs to a flow: the board delivery ([open_root], hop 0) or
//! the person's run that started it is its root, and each hop records who sent it to whom and
//! which delivery the sender's run carried. The host takes the flow from what the sending run
//! carries, never from text or arguments a model writes, so no model can restart a count; an
//! internal run that carries no flow the host knows (its flow aged out, or its record was lost)
//! hands nothing on ([Refusal::FlowUnknown]). Per flow the host keeps:
//!
//! - a hop cap: hops 1 to [MAX_AUTO_HOPS] (the board's own limit) pass; the next one stops the
//!   flow for good ([Refusal::HopLimitExceeded]); only a person's new message starts a new one;
//! - rings: a bot may answer the bot that sent it the work, but handing work on to a bot that
//!   already sent work earlier in the same chain (A to B to C back to A) is refused;
//! - crossed messages: a bot cannot send a bot whose message to it in the same flow is still on
//!   its way (not yet taken by one of its runs); the first of two crossing messages wins and the
//!   other bot answers it. Other flows between the same bots are untouched;
//! - the external boundary: once a bot of an external boundary takes part, the flow never reaches
//!   a bot that serves its owner directly, so outside text cannot borrow that bot's permissions
//!   or read what only it may read.
//!
//! An internal run never messages another conversation of its own bot (one a channel mirrors
//! would carry internal work out). Flows are stored (`<dataDir>/bot-board-flows.json`) before the
//! input is sent, so a restart keeps every count (host start re-reads inputs accepted just before
//! a stop), and the target input's internal mark is stored before the send too
//! ([reply_sink::mark_request]); when either cannot be stored, or the stored flows cannot be read,
//! nothing is sent.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use goat2_board::limits::MAX_AUTO_HOPS;
use goat2_contracts::{BotId, InputId, LogEvent, LogLine, RunId, ThreadId};
use serde::{Deserialize, Serialize};

use super::HostBots as _;
use super::guards::reply_sink::{self, ExecutionOrigin, ReplySink};
use crate::core::Host;

/// The file the host keeps flows in.
pub const FLOWS_FILE: &str = "bot-board-flows.json";
/// Flows kept at most (the least recently active go first).
pub const FLOWS_MAX: usize = 256;
/// Hops kept per flow at most: the hop cap bounds a chain, this bounds the fan-out of one flow.
pub const FLOW_HOPS_MAX: usize = 64;
/// A flow nobody wrote to for this long is over.
pub const FLOW_TTL_MS: i64 = 24 * 60 * 60 * 1000;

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
}

/// One collaboration between bots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub id: String,
    /// The bot whose run started it.
    pub origin: BotId,
    /// A bot of an external boundary took part.
    #[serde(default)]
    pub external: bool,
    /// The hop cap stopped it: nothing more passes in it.
    #[serde(default)]
    pub halted: bool,
    #[serde(default)]
    pub hops: Vec<Hop>,
    pub updated_at_ms: i64,
}

/// A worker an internal run started: its reports stay internal and resume the run's place.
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
    pub at_ms: i64,
}

/// Internal workers kept at most (the oldest go first).
pub const WORKERS_MAX: usize = 1024;

impl Flow {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub flow: String,
    pub hop: u32,
    pub parent: Option<String>,
}

/// Why a hand-off between bots was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The flow reached its hop cap; it stays stopped and only the person starts a new one.
    HopLimitExceeded { hop: u32, max: u32 },
    /// The target already handed work along this chain: the work would go round.
    RingDetected { to: BotId },
    /// The target's message to the sender in this flow is still on its way.
    Crossed { with: BotId },
    /// The work would cross from an external boundary into a bot that serves its owner.
    ExternalBoundary,
    /// The sending run is internal but carries no flow the host knows: nothing is handed on.
    FlowUnknown,
    /// An internal run messaged another conversation of its own bot.
    OwnConversation,
    /// The flow or the internal mark could not be stored: nothing was sent.
    Unavailable(String),
}

impl Refusal {
    /// The wire reason.
    pub fn code(&self) -> &'static str {
        match self {
            Self::HopLimitExceeded { .. } => "board_hop_limit_exceeded",
            Self::RingDetected { .. } => "board_ring_detected",
            Self::Crossed { .. } => "board_crossed_message",
            Self::ExternalBoundary => "board_external_boundary",
            Self::FlowUnknown => "board_flow_unknown",
            Self::OwnConversation => "board_own_conversation",
            Self::Unavailable(_) => "board_state_unavailable",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::HopLimitExceeded { hop, max } => format!(
                "This bot-to-bot exchange reached its limit of {max} hand-offs (this would be hop {hop}) and is stopped; only the person can start a new one."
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
    pub from_external: bool,
    pub to_external: bool,
    pub now_ms: i64,
}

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
}

impl Ledger {
    /// Check a hand-off and record it. A refusal at the hop cap also stops the flow (the caller
    /// stores that too).
    pub fn admit(&mut self, r: &HopRequest<'_>) -> Result<Admitted, Refusal> {
        self.prune(r.now_ms);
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
        let (index, hop, parent) = match found {
            Some((index, c)) => (index, c.hop.saturating_add(1), c.parent.clone()),
            None => {
                self.flows.push(Flow {
                    id: format!("flow_{}", r.delivery),
                    origin: r.from.clone(),
                    external: false,
                    halted: false,
                    hops: Vec::new(),
                    updated_at_ms: r.now_ms,
                });
                (self.flows.len() - 1, 1, None)
            }
        };
        let result = Self::admit_in(&mut self.flows[index], r, hop, parent);
        if found.is_none() && result.is_err() {
            self.flows.pop();
        }
        if result.is_ok() {
            self.prune(r.now_ms);
        }
        result
    }

    /// A board delivery starts a flow at `to` (hop 0): the run that takes it is the flow's root.
    /// The same delivery again keeps its flow.
    pub fn open_root(
        &mut self,
        to: &BotId,
        to_thread: &ThreadId,
        delivery: &str,
        external: bool,
        now_ms: i64,
    ) -> Admitted {
        self.prune(now_ms);
        let id = format!("flow_{delivery}");
        if !self.flows.iter().any(|f| f.id == id) {
            self.flows.push(Flow {
                id: id.clone(),
                origin: to.clone(),
                external,
                halted: false,
                hops: vec![Hop {
                    delivery: delivery.to_owned(),
                    from: to.clone(),
                    to: to.clone(),
                    to_thread: to_thread.clone(),
                    hop: 0,
                    parent: None,
                    input: None,
                    taken: false,
                    carried: false,
                }],
                updated_at_ms: now_ms,
            });
            self.prune(now_ms);
        }
        Admitted { flow: id, hop: 0 }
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
        if flow.halted || hop > MAX_AUTO_HOPS || flow.hops.len() >= FLOW_HOPS_MAX {
            flow.halted = true;
            flow.updated_at_ms = r.now_ms;
            return Err(Refusal::HopLimitExceeded {
                hop,
                max: MAX_AUTO_HOPS,
            });
        }
        if (flow.external || r.from_external) && !r.to_external {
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
        if self.flows[index].hops.is_empty() && !self.flows[index].halted {
            self.flows.remove(index);
        }
        changed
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

    /// A run took `inputs`: the hops they carry are no longer on their way. Returns whether
    /// anything changed and where the run stands (the highest hop it carries), if anywhere.
    pub fn take(&mut self, inputs: &[InputId]) -> (bool, Option<Cursor>) {
        let mut changed = false;
        let mut best: Option<Cursor> = None;
        for flow in &mut self.flows {
            for hop in &mut flow.hops {
                if !hop.input.as_ref().is_some_and(|i| inputs.contains(i)) {
                    continue;
                }
                changed |= !hop.taken;
                hop.taken = true;
                if best.as_ref().is_none_or(|b| hop.hop > b.hop) {
                    best = Some(Cursor {
                        flow: flow.id.clone(),
                        hop: hop.hop,
                        parent: if hop.carried {
                            hop.parent.clone()
                        } else {
                            Some(hop.delivery.clone())
                        },
                    });
                }
            }
        }
        (changed, best)
    }

    /// An internal run standing at `at` (none: in no flow) started `thread`.
    pub fn add_worker(&mut self, thread: &ThreadId, at: Option<&Cursor>, now_ms: i64) -> bool {
        if self.workers.iter().any(|w| &w.thread == thread) {
            return false;
        }
        self.workers.push(InternalWorker {
            thread: thread.clone(),
            flow: at.map(|c| c.flow.clone()),
            hop: at.map_or(0, |c| c.hop),
            parent: at.and_then(|c| c.parent.clone()),
            at_ms: now_ms,
        });
        if self.workers.len() > WORKERS_MAX {
            self.workers.remove(0);
        }
        true
    }

    /// The internal worker `thread`, if one.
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

/// The host's flows and where its runs stand in them. Runs live in memory: a run does not
/// outlive its process.
#[derive(Debug, Default)]
pub struct Flows {
    loaded: bool,
    /// The stored flows could not be read: they stay on disk as they are and nothing is handed
    /// on (no count may restart from an empty ledger).
    broken: bool,
    dirty: bool,
    ledger: Ledger,
    runs: HashMap<RunId, Cursor>,
    /// Reports of internal workers not yet taken by a run ([bound] marks that run internal).
    reports: std::collections::HashSet<InputId>,
    /// The run that wrote each recent bot post and where it stood then ([note_post]).
    posts: std::collections::VecDeque<PostedBy>,
}

/// Who wrote a bot's board post: its board, request key and thread, the run, and the run's standing
/// (flow place, internal work) when it posted.
#[derive(Debug, Clone)]
struct PostedBy {
    board: goat2_contracts::BoardId,
    key: String,
    thread: ThreadId,
    run: RunId,
    standing: (Option<Cursor>, bool),
}

impl PostedBy {
    fn is(&self, board: &goat2_contracts::BoardId, key: &str, thread: &ThreadId) -> bool {
        self.board == *board && self.key == key && self.thread == *thread
    }
}

/// Bot posts whose writing run the host keeps (the oldest go first).
pub const POSTS_MAX: usize = 4096;

/// Before a bot's run posts on a board (`board.post` keyed `request`): remember which run writes it
/// and where that run stands now (its flow place, whether it is internal work), so a wake the post
/// causes is checked as that run's hand-off even after the run ended. A post already on record is
/// kept (a replay of the same key commits nothing new). True when this call recorded it: the caller
/// takes it back with [forget_post] when the post committed no new event.
pub fn note_post(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
    run: &RunId,
) -> bool {
    if !is_bot_conversation(host, thread) {
        return false;
    }
    let standing = run_standing(host, run);
    with_flows(host, |f| {
        if f.posts.iter().any(|p| p.is(board, request, thread)) {
            return (false, false);
        }
        f.posts.push_back(PostedBy {
            board: board.clone(),
            key: request.to_owned(),
            thread: thread.clone(),
            run: run.clone(),
            standing,
        });
        while f.posts.len() > POSTS_MAX {
            f.posts.pop_front();
        }
        (false, true)
    })
    .0
}

/// Takes back the record [note_post] made for `run` when its post committed no new event (a refusal
/// or a replay).
pub fn forget_post(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
    run: &RunId,
) {
    if !super::runtime::installed(host) {
        return;
    }
    with_flows(host, |f| {
        f.posts
            .retain(|p| !(p.is(board, request, thread) && p.run == *run));
        (false, ())
    });
}

/// The run that wrote `thread`'s post keyed `request` on `board` and its standing then, when the
/// host recorded it.
fn posted_by(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
) -> Option<(RunId, (Option<Cursor>, bool))> {
    if !super::runtime::installed(host) {
        return None;
    }
    with_flows(host, |f| {
        let found = f
            .posts
            .iter()
            .find(|p| p.is(board, request, thread))
            .map(|p| (p.run.clone(), p.standing.clone()));
        (false, found)
    })
    .0
}

/// The run on record for `thread`'s post keyed `request` on `board` (tests).
pub fn posting_run(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
) -> Option<RunId> {
    posted_by(host, board, request, thread).map(|(run, _)| run)
}

/// Run `f` on the flows and write the ledger when it says it changed (or an earlier write
/// failed); returns its value and whether the ledger is on disk (never, while it is unreadable).
fn with_flows<T>(host: &Host, f: impl FnOnce(&mut Flows) -> (bool, T)) -> (T, bool) {
    let path = host.options().data_dir.join(FLOWS_FILE);
    let mut g = host
        .bot_services()
        .board_flows
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !g.loaded {
        g.loaded = true;
        match Ledger::load(&path) {
            Ok(ledger) => g.ledger = ledger,
            Err(err) => {
                tracing::error!(target: "goat2_host_core::bot::board_collab", %err, "bot board flows unreadable: no bot-to-bot hand-off passes until the file is repaired");
                g.broken = true;
            }
        }
    }
    let (changed, out) = f(&mut g);
    if g.broken {
        return (out, false);
    }
    if !changed && !g.dirty {
        return (out, true);
    }
    match g.ledger.save(&path) {
        Ok(()) => {
            g.dirty = false;
            (out, true)
        }
        Err(err) => {
            g.dirty = true;
            tracing::error!(target: "goat2_host_core::bot::board_collab", %err, "bot board flows not written; tried again on next use");
            (out, false)
        }
    }
}

/// A hand-off that passed and whose input is marked internal. Report its send with [Self::sent];
/// dropped without it (the send failed, or the caller returned early) the hop and the input's
/// mark go.
#[must_use = "report the send with sent(), or drop it when nothing was sent"]
pub struct Prepared {
    host: Host,
    flow: String,
    delivery: String,
    to_thread: ThreadId,
    /// Its hop in the flow.
    pub hop: u32,
    sent: bool,
}

impl Prepared {
    /// The target accepted the input.
    pub fn sent(mut self, input: &InputId) {
        self.sent = true;
        with_flows(&self.host, |f| {
            (
                f.ledger.accepted(&self.to_thread, &self.delivery, input),
                (),
            )
        });
        // The actor may bind a run before its acknowledgment reaches this sender.
        if let Some(fold) = self.host.store().fold(&self.to_thread)
            && fold.active_run_input_ids.contains(input)
            && let Some(run) = fold.active_run_id
        {
            bound(&self.host, &run, std::slice::from_ref(input));
        }
    }
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("flow", &self.flow)
            .field("delivery", &self.delivery)
            .field("to_thread", &self.to_thread)
            .field("hop", &self.hop)
            .finish_non_exhaustive()
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        // The actor may have committed the input even if its acknowledgment was lost.
        let accepted = with_flows(&self.host, |f| {
            (
                false,
                f.ledger
                    .flows
                    .iter()
                    .flat_map(|flow| &flow.hops)
                    .any(|hop| {
                        hop.delivery == self.delivery
                            && hop.to_thread == self.to_thread
                            && hop.input.is_some()
                    }),
            )
        })
        .0;
        if accepted {
            return;
        }
        reply_sink::unmark_request(&self.host, &self.to_thread, &self.delivery);
        with_flows(&self.host, |f| {
            (f.ledger.revoke(&self.flow, &self.delivery), ())
        });
    }
}

/// Record the accepted wake before the actor can bind it to a new run. The sender's
/// acknowledgment can arrive after the actor starts that run.
pub(crate) fn input_accepted(host: &Host, thread: &ThreadId, input: &InputId) {
    let lines = match host.store().read_after(thread, 0) {
        Ok(lines) => lines,
        Err(error) => {
            tracing::warn!(%error, %thread, "could not bind accepted board wake");
            return;
        }
    };
    let request = lines.into_iter().find_map(|line| match line.event {
        LogEvent::InputAccepted(accepted) if &accepted.input_id == input => {
            Some(accepted.client_request_id)
        }
        _ => None,
    });
    if let Some(request) = request {
        with_flows(host, |f| (f.ledger.accepted(thread, &request, input), ()));
    }
}

/// Before `from_run` (on `from_thread`) sends `to_thread` an input keyed `delivery`: when it is a
/// hand-off between two bots that is board work (`board`: a board delivery says so; otherwise the
/// sending run is internal or carries a flow), check it against its flow, store it and mark the
/// input internal. Ok(None): not board work between two bots, send as usual. Err: send nothing.
pub fn prepare(
    host: &Host,
    from_thread: &ThreadId,
    from_run: &RunId,
    to_thread: &ThreadId,
    delivery: &str,
    board: bool,
) -> Result<Option<Prepared>, Refusal> {
    // A host without bot services has no flows to read (and no bot conversations).
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    let standing = run_standing(host, from_run);
    prepare_from(
        host,
        from_thread,
        from_run,
        to_thread,
        delivery,
        board,
        standing,
    )
}

/// Where `run` stands now: its place in a flow and whether it is internal work.
fn run_standing(host: &Host, run: &RunId) -> (Option<Cursor>, bool) {
    let internal = reply_sink::run_sink(host, run) == ReplySink::InternalBoard;
    (run_cursor(host, run), internal)
}

/// [prepare] with the sending run's standing given: a board post's wake uses the standing the run
/// had when it posted ([note_post]), which outlives the run.
fn prepare_from(
    host: &Host,
    from_thread: &ThreadId,
    from_run: &RunId,
    to_thread: &ThreadId,
    delivery: &str,
    board: bool,
    (cursor, internal): (Option<Cursor>, bool),
) -> Result<Option<Prepared>, Refusal> {
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    let (Some(from), Some(to)) = (
        conversation_bot(host, from_thread),
        conversation_bot(host, to_thread),
    ) else {
        return Ok(None);
    };
    if from.bot_id == to.bot_id {
        // Internal work never moves into another conversation of its own bot.
        return match (internal || cursor.is_some()) && from_thread != to_thread {
            true => Err(Refusal::OwnConversation),
            false => Ok(None),
        };
    }
    if !board && cursor.is_none() && !internal {
        return Ok(None);
    }
    if internal && cursor.is_none() {
        return Err(Refusal::FlowUnknown);
    }
    let request = HopRequest {
        cursor: cursor.as_ref(),
        from: &from.bot_id,
        to: &to.bot_id,
        to_thread,
        delivery,
        from_external: crate::bot::capabilities::is_external_boundary(host, from_thread),
        to_external: crate::bot::capabilities::is_external_boundary(host, to_thread),
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    let (admitted, stored) = with_flows(host, |f| {
        let before = f.ledger.clone();
        let admitted = f.ledger.admit(&request);
        (f.ledger != before, admitted)
    });
    let admitted = match admitted {
        // The stop must outlive a restart: unstored, it is refused as unavailable (the stop
        // stays in memory and its write is tried again on next use).
        Err(Refusal::HopLimitExceeded { .. }) if !stored => {
            return Err(Refusal::Unavailable(
                "the stop of this bot-to-bot exchange could not be stored".to_owned(),
            ));
        }
        other => other?,
    };
    let prepared = Prepared {
        host: host.clone(),
        flow: admitted.flow.clone(),
        delivery: delivery.to_owned(),
        to_thread: to_thread.clone(),
        hop: admitted.hop,
        sent: false,
    };
    if !stored {
        drop(prepared);
        return Err(Refusal::Unavailable(
            "the bot-to-bot exchange could not be stored".to_owned(),
        ));
    }
    if let Err(why) =
        reply_sink::mark_request(host, to_thread, delivery, ExecutionOrigin::InternalBoard)
    {
        drop(prepared);
        return Err(Refusal::Unavailable(why));
    }
    if cursor.is_none() {
        // The sending run is the flow's root: its next hand-offs stay in this flow.
        with_flows(host, |f| {
            f.runs.insert(
                from_run.clone(),
                Cursor {
                    flow: admitted.flow.clone(),
                    hop: 0,
                    parent: None,
                },
            );
            (false, ())
        });
    }
    tracing::info!(target: "goat2_host_core::bot::board_collab", flow = %admitted.flow, hop = admitted.hop, from = %from.bot_id, to = %to.bot_id, "bot-to-bot board hand-off");
    Ok(Some(prepared))
}

/// Whether `thread` is a bot's conversation with the bot runtime installed: only such a thread takes
/// board work through a flow ([admit_board_wake]).
pub(crate) fn is_bot_conversation(host: &Host, thread: &ThreadId) -> bool {
    super::runtime::installed(host) && conversation_bot(host, thread).is_some()
}

/// The bot a conversation thread belongs to: its chats and its external channel conversations
/// (never a worker: a bot's worker reports to its bot, it is not a bot of its own).
fn conversation_bot(host: &Host, thread: &ThreadId) -> Option<goat2_contracts::BotProfile> {
    let card = host.store().card(thread)?;
    if card.kind != goat2_contracts::ThreadKind::Bot {
        return None;
    }
    crate::core::actor::resolve_owning_bot(host, &card)
}

/// A board delivery about to send `to_thread` an input keyed `delivery`: when `to_thread` is a
/// bot's conversation, the delivery starts a flow there (hop 0; the run that takes it is the
/// flow's root) and the input is marked internal. Report the send as with [prepare]. Ok(None):
/// not a bot's conversation (the caller marks it with [reply_sink::mark_request] when it is
/// internal work). Err: send nothing.
pub fn open_root(
    host: &Host,
    to_thread: &ThreadId,
    delivery: &str,
) -> Result<Option<Prepared>, Refusal> {
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    let Some(to) = conversation_bot(host, to_thread) else {
        return Ok(None);
    };
    let external = crate::bot::capabilities::is_external_boundary(host, to_thread);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (admitted, stored) = with_flows(host, |f| {
        let before = f.ledger.clone();
        let admitted = f
            .ledger
            .open_root(&to.bot_id, to_thread, delivery, external, now_ms);
        (f.ledger != before, admitted)
    });
    let prepared = Prepared {
        host: host.clone(),
        flow: admitted.flow,
        delivery: delivery.to_owned(),
        to_thread: to_thread.clone(),
        hop: 0,
        sent: false,
    };
    if !stored {
        drop(prepared);
        return Err(Refusal::Unavailable(
            "the bot-to-bot exchange could not be stored".to_owned(),
        ));
    }
    if let Err(why) =
        reply_sink::mark_request(host, to_thread, delivery, ExecutionOrigin::InternalBoard)
    {
        drop(prepared);
        return Err(Refusal::Unavailable(why));
    }
    Ok(Some(prepared))
}

/// Host start, before queued inputs run: a hand-off whose input was accepted just before the host
/// stopped gets that input (read from the target thread's log; only threads with such a hop are
/// read), and one whose input never arrived was never sent: its hop and mark go.
pub(crate) fn start(host: &Host) {
    let threads = with_flows(host, |f| (false, f.ledger.threads_awaiting_input())).0;
    for thread in threads {
        let Ok(lines) = host.store().read_after(&thread, 0) else {
            continue;
        };
        let unsent = with_flows(host, |f| {
            let mut changed = false;
            for line in &lines {
                if let LogEvent::InputAccepted(i) = &line.event {
                    changed |= f
                        .ledger
                        .accepted(&thread, &i.client_request_id, &i.input_id);
                }
            }
            let unsent: Vec<(String, String)> = f
                .ledger
                .flows
                .iter()
                .flat_map(|flow| flow.hops.iter().map(move |h| (flow, h)))
                .filter(|(_, h)| h.to_thread == thread && h.input.is_none())
                .map(|(flow, h)| (flow.id.clone(), h.delivery.clone()))
                .collect();
            for (flow, delivery) in &unsent {
                changed |= f.ledger.revoke(flow, delivery);
            }
            (changed, unsent)
        })
        .0;
        for (_, delivery) in unsent {
            reply_sink::unmark_request(host, &thread, &delivery);
        }
    }
}

/// Hook (lines appended to a thread): a hand-off's input was accepted; an internal run started a
/// worker; such a worker's report reached its bot (marked internal before any run takes it).
pub(crate) fn observed(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    for line in lines {
        match &line.event {
            LogEvent::ChildStarted(started) => {
                worker_started(host, &started.child_thread_id, started.by_item_id.as_str());
            }
            LogEvent::InputAccepted(i) => {
                if let goat2_contracts::InputSource::Child { thread_id } = &i.from {
                    worker_reported(host, thread, thread_id, &i.input_id);
                }
            }
            _ => {}
        }
    }
    let accepted: Vec<(&str, &InputId)> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i) if i.created_by == Some(goat2_contracts::Actor::Agent) => {
                Some((i.client_request_id.as_str(), &i.input_id))
            }
            _ => None,
        })
        .collect();
    if accepted.is_empty() {
        return;
    }
    with_flows(host, |f| {
        if !f.ledger.awaits_input(thread) {
            return (false, ());
        }
        let mut changed = false;
        for (key, input) in &accepted {
            changed |= f.ledger.accepted(thread, key, input);
        }
        (changed, ())
    });
}

/// `worker` was started by the tool call `by_item` (`mcp:<run>:...`): when that run is internal
/// work, the worker is recorded with the run's place in its flow.
fn worker_started(host: &Host, worker: &ThreadId, by_item: &str) {
    let Some(run) = by_item
        .strip_prefix("mcp:")
        .and_then(|rest| rest.split(':').next())
        .map(RunId::new)
    else {
        return;
    };
    let cursor = run_cursor(host, &run);
    if cursor.is_none() && reply_sink::run_sink(host, &run) != ReplySink::InternalBoard {
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        (f.ledger.add_worker(worker, cursor.as_ref(), now_ms), ())
    });
}

/// The report `input` of `worker` reached `thread`: an internal worker's report is internal.
fn worker_reported(host: &Host, thread: &ThreadId, worker: &ThreadId, input: &InputId) {
    let Some(found) = with_flows(host, |f| (false, f.ledger.worker(worker).cloned())).0 else {
        return;
    };
    if let Err(err) = reply_sink::mark_input(host, input, ExecutionOrigin::InternalBoard) {
        // The run that takes it is still marked when it binds ([bound]).
        tracing::error!(target: "goat2_host_core::bot::board_collab", %thread, %err, "internal worker report not marked on disk");
    }
    with_flows(host, |f| (false, f.reports.insert(input.clone())));
    let Some(bot) = conversation_bot(host, thread) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        (
            f.ledger.carry(&found, &bot.bot_id, thread, input, now_ms),
            (),
        )
    });
}

/// Whether `worker` was started by internal work (its reports never reach a person).
pub fn is_internal_worker(host: &Host, worker: &ThreadId) -> bool {
    with_flows(host, |f| (false, f.ledger.worker(worker).is_some())).0
}

/// Whether `run` is internal board work: nothing it writes reaches a person, a channel or the
/// person's notes (false on a host without bot services).
pub fn is_internal_run(host: &Host, run: &RunId) -> bool {
    super::runtime::installed(host) && reply_sink::run_sink(host, run) == ReplySink::InternalBoard
}

/// Hook (a run took inputs): the hand-offs among them place the run in their flow, and a run
/// that takes one is internal work whatever else it carries.
pub(crate) fn bound(host: &Host, run: &RunId, inputs: &[InputId]) {
    let internal = with_flows(host, |f| {
        let (changed, cursor) = f.ledger.take(inputs);
        let mut report = false;
        for input in inputs {
            report |= f.reports.remove(input);
        }
        let internal = cursor.is_some() || report;
        if let Some(cursor) = cursor
            && f.runs.get(run).is_none_or(|c| c.hop < cursor.hop)
        {
            f.runs.insert(run.clone(), cursor);
        }
        (changed, internal)
    })
    .0;
    if internal {
        reply_sink::mark_run(host, run, ExecutionOrigin::InternalBoard);
    }
}

/// Hook (a run ended): it stands nowhere any more.
pub(crate) fn run_ended(host: &Host, run: &RunId) {
    with_flows(host, |f| (false, f.runs.remove(run)));
}

/// Where `run` stands in a flow, if it does.
pub fn run_cursor(host: &Host, run: &RunId) -> Option<Cursor> {
    with_flows(host, |f| (false, f.runs.get(run).cloned())).0
}

/// The flows `bot` takes part in, newest first (at most `limit`).
pub fn flows_of(host: &Host, bot: &BotId, limit: usize) -> Vec<Flow> {
    with_flows(host, |f| {
        let out = f
            .ledger
            .of_bot(bot)
            .into_iter()
            .filter(|flow| chrono::Utc::now().timestamp_millis() - flow.updated_at_ms < FLOW_TTL_MS)
            .take(limit)
            .cloned()
            .collect();
        (false, out)
    })
    .0
}

/// The brief's open-work rows for `bot` (id, title, status): its newest flows, at most three,
/// with the other bots named. Reads only the flow ledger, never the bot's workers.
pub fn open_work(host: &Host, bot: &BotId) -> Vec<(ThreadId, String, String)> {
    let flows = flows_of(host, bot, 3);
    if flows.is_empty() {
        return Vec::new();
    }
    let names: HashMap<BotId, String> = host
        .bots_snapshot()
        .into_iter()
        .map(|b| (b.bot_id, b.name))
        .collect();
    flows
        .iter()
        .map(|flow| {
            let top = flow.hops.iter().map(|h| h.hop).max().unwrap_or(0);
            let open = flow.hops.iter().filter(|h| !h.taken).count();
            let peers: BTreeSet<&str> = flow
                .hops
                .iter()
                .flat_map(|h| [&h.from, &h.to])
                .filter(|b| *b != bot)
                .map(|b| names.get(b).map_or(b.as_str(), String::as_str))
                .collect();
            let peers: Vec<&str> = peers.into_iter().take(3).collect();
            (
                ThreadId::new("board"),
                format!("exchange with {}", peers.join(", ")),
                format!(
                    "hop {top}/{MAX_AUTO_HOPS}, {open} on the way{}",
                    if flow.halted {
                        ", stopped at its limit"
                    } else {
                        ""
                    }
                ),
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "board_collab_tests.rs"]
mod tests;

/// Prepare a committed board wake before it enters its target actor.
pub(crate) async fn admit_board_wake(
    host: &Host,
    wake: &goat2_board::BoardWake,
) -> goat2_host_core::bot::runtime::BoardWakeAdmit {
    use goat2_board::{BoardError, WakeConfirm, store::BoardStore};
    use goat2_contracts::{BoardMembersInput, BoardPrincipal, BoardReadInput};
    use goat2_host_core::bot::runtime::BoardWakeAdmit;
    use goat2_host_ports::board::AuthenticatedPrincipal;

    // Who wrote the event a delivery wakes for, and under which request key.
    enum Author {
        /// A waiter wake, or a post by a person or the host: no bot hand-off to check.
        NotABot,
        Thread(ThreadId, Option<String>),
        /// The event or its author is gone (compacted while its delivery waited): nothing to check
        /// it against, so a bot target is not woken for it.
        Unknown,
    }
    let author = if let WakeConfirm::Delivery(delivery) = &wake.confirm {
        let board = wake.board_id.clone();
        let event_id = delivery.event_id.clone();
        let found = host
            .board()
            .with_store(move |store| {
                // The event's seq from the board's index, then that one event: no journal scan.
                let Some(seq) = store.event_seq(&board, &event_id)? else {
                    return Ok(Author::Unknown);
                };
                let epoch = store.summary(&board)?.ok_or(BoardError::NotFound)?.epoch;
                let page = match store.read(
                    &AuthenticatedPrincipal::Person,
                    &BoardReadInput {
                        tail: None,
                        seqs: Vec::new(),
                        channel: None,
                        compact: false,
                        board_id: board.clone(),
                        after_seq: Some(seq.saturating_sub(1)),
                        epoch: Some(epoch),
                        limit: Some(1),
                        query: None,
                    },
                ) {
                    Ok(page) => page,
                    Err(BoardError::EventCompacted { .. }) => return Ok(Author::Unknown),
                    Err(error) => return Err(error),
                };
                let Some(event) = page.events.into_iter().find(|e| e.event_id == event_id) else {
                    return Ok(Author::Unknown);
                };
                let BoardPrincipal::Member { member_id } = event.author else {
                    return Ok(Author::NotABot);
                };
                let members = store.members(
                    &AuthenticatedPrincipal::Person,
                    &BoardMembersInput {
                        board_id: board,
                        include_inactive: true,
                    },
                )?;
                Ok(members
                    .members
                    .into_iter()
                    .find(|m| m.member_id == member_id)
                    .map_or(Author::Unknown, |m| {
                        Author::Thread(m.thread_key, event.client_request_id)
                    }))
            })
            .await;
        match found {
            Ok(author) => author,
            Err(error) => {
                tracing::warn!(%error, "board wake author unavailable");
                return BoardWakeAdmit::Hold;
            }
        }
    } else {
        Author::NotABot
    };
    // A bot's post is a hand-off of the run that wrote it, recorded when it posted ([note_post]);
    // without that record (the host restarted since) it is refused like any flow the host does not
    // know, never re-rooted.
    let result = match author {
        Author::Unknown => Err(Refusal::FlowUnknown),
        Author::Thread(thread, key) if conversation_bot(host, &thread).is_some() => {
            match key.and_then(|key| posted_by(host, &wake.board_id, &key, &thread)) {
                Some((run, standing)) => {
                    let (to, request) = (&wake.thread, &wake.request_id);
                    prepare_from(host, &thread, &run, to, request, true, standing)
                }
                None => Err(Refusal::FlowUnknown),
            }
        }
        Author::Thread(..) | Author::NotABot => open_root(host, &wake.thread, &wake.request_id),
    };
    // A wake that also answers a parked board.wait ([goat2_board::merge_wakes]) still wakes the
    // thread as that waiter's own wake would, so the waiter is never closed without a wake.
    let result = match result {
        Err(refusal) if !matches!(refusal, Refusal::Unavailable(_)) && wake.wakes_waiter() => {
            open_root(host, &wake.thread, &wake.request_id)
        }
        other => other,
    };
    match result {
        Ok(ticket) => BoardWakeAdmit::Deliver(ticket.map(|ticket| {
            Box::new(ticket) as Box<dyn goat2_host_core::bot::runtime::BoardWakeTicket>
        })),
        Err(Refusal::Unavailable(error)) => {
            tracing::warn!(%error, "board wake admission unavailable");
            BoardWakeAdmit::Hold
        }
        Err(refusal) => {
            tracing::info!(kind = refusal.code(), "board wake refused");
            BoardWakeAdmit::Drop
        }
    }
}
