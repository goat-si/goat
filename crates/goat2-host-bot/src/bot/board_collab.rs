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
//! would carry internal work out). Flows are stored (`<dataDir>/bot-exchanges.json`) before the
//! input is sent, so a restart keeps every count (host start re-reads inputs accepted just before
//! a stop), and the target input's internal mark is stored before the send too
//! ([reply_sink::mark_request]); when either cannot be stored, or the stored flows cannot be read,
//! nothing is sent.

use std::collections::{BTreeSet, HashMap};

use goat2_board::limits::MAX_AUTO_HOPS;
use goat2_contracts::{BotId, InputId, LogEvent, LogLine, RunId, ThreadId};

use super::HostBots as _;
use super::guards::reply_sink::{self, ExecutionOrigin, ReplySink};
use crate::core::Host;

mod actions;
mod approvals;
mod cards;
mod ledger;
mod origin;
mod post_wakes;
mod remote;
mod resend;
mod returns;
pub use actions::{act, list, read};
pub use approvals::before_approval;
pub(crate) use approvals::{approval_refused, approved_hand_off};
pub use cards::about;
pub use ledger::*;
pub(crate) use origin::{launch_arrives, routine_arrives, routine_fires, routine_is_persons};
pub use origin::{routine_changed, routine_ran, thread_launched, work_ended, work_started};
pub(crate) use post_wakes::admit_board_wake;
pub use remote::{RemoteTarget, launch_place, prepare_remote, surface};
pub(crate) use remote::{receive, take_result, take_stop};
pub use resend::{keep_text, unsent_reason};
pub(crate) use returns::recheck;
pub(crate) use returns::thread_gone;
pub use returns::{Awaited, expect_reply, expect_result_of, returns_by_itself};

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
    /// Requests whose sending run waits for the result ([returns::Awaited]).
    waiting: std::collections::HashSet<String>,
    /// Requests of other machines whose end is being told to them now ([remote::report]).
    reporting: std::collections::HashSet<String>,
}

/// Before a run posts on a board (`board.post` keyed `request`): store which run writes it and where that run stands now,
/// so a wake the post causes is checked as that run's hand-off, also after the run ended or the host restarted. A post
/// already on record is kept (a replay of the same key commits nothing new). True when this call recorded it: the caller
/// takes it back with [forget_post] when the post committed no new event.
pub fn note_post(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
    run: &RunId,
) -> bool {
    if !super::runtime::installed(host) {
        return false;
    }
    let (at, internal) = run_standing(host, thread, run);
    with_flows(host, |f| {
        if (f.ledger.posts.iter()).any(|p| p.is(board, request, thread)) {
            return (false, false);
        }
        f.ledger.posts.push(PostedBy {
            board: board.clone(),
            key: request.to_owned(),
            thread: thread.clone(),
            run: run.clone(),
            at,
            internal,
            at_ms: chrono::Utc::now().timestamp_millis(),
        });
        if f.ledger.posts.len() > POSTS_MAX {
            f.ledger.posts.remove(0);
        }
        (true, true)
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
        let before = f.ledger.posts.len();
        (f.ledger.posts).retain(|p| !(p.is(board, request, thread) && p.run == *run));
        (f.ledger.posts.len() != before, ())
    });
}

/// The record of `thread`'s post keyed `request` on `board`, when the host has one.
fn posted_by(
    host: &Host,
    board: &goat2_contracts::BoardId,
    request: &str,
    thread: &ThreadId,
) -> Option<PostedBy> {
    if !super::runtime::installed(host) {
        return None;
    }
    with_flows(host, |f| {
        let found = (f.ledger.posts.iter()).find(|p| p.is(board, request, thread));
        (false, found.cloned())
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
    posted_by(host, board, request, thread).map(|p| p.run)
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
            cards::changed(host);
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
    /// It has left for another machine: without an answer nobody knows whether it arrived.
    left: bool,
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
        if self.left {
            return self.may_have_arrived();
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
/// hand-off between two bots, check it against its flow and store it. A run in no flow starts one: hidden for board work
/// (`board`: a board delivery says so), else a conversation. The input of a hidden flow is marked internal. Ok(None):
/// not between two bots, send as usual. Err: send nothing.
pub fn prepare(
    host: &Host,
    from_thread: &ThreadId,
    from_run: &RunId,
    to_thread: &ThreadId,
    delivery: &str,
    board: bool,
) -> Result<Option<Prepared>, Refusal> {
    let about = About::default();
    prepare_about(
        host,
        from_thread,
        from_run,
        to_thread,
        delivery,
        board,
        &about,
    )
}

/// [prepare] with what the message is about, which its card shows.
pub fn prepare_about(
    host: &Host,
    from_thread: &ThreadId,
    from_run: &RunId,
    to_thread: &ThreadId,
    delivery: &str,
    board: bool,
    about: &About,
) -> Result<Option<Prepared>, Refusal> {
    // A host without bot services has no flows to read (and no bot conversations).
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    let mut standing = run_standing(host, from_thread, from_run);
    if let (Some(at), false) = (&standing.0, standing.1) {
        standing.0 = Some(for_asker(host, from_thread, from_run, to_thread, at));
    }
    let message = Message {
        from_thread,
        from_run,
        to_thread,
        delivery,
        board,
        about,
    };
    prepare_from(host, &message, standing)
}

/// Where a message to `to_thread` belongs that a run standing at `at` sends. A run can work on requests of several
/// exchanges. What it tells one asker belongs to the request of that asker.
fn for_asker(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    to_thread: &ThreadId,
    at: &Cursor,
) -> Cursor {
    let inputs = origin::inputs_of(host, thread, run);
    with_flows(host, |f| (false, f.ledger.asked_by(&inputs, to_thread, at)))
        .0
        .unwrap_or_else(|| at.clone())
}

/// A message about to be sent.
struct Message<'a> {
    from_thread: &'a ThreadId,
    from_run: &'a RunId,
    to_thread: &'a ThreadId,
    /// The key of the input it becomes.
    delivery: &'a str,
    /// A board delivery.
    board: bool,
    about: &'a About,
}

/// Where `run` stands now: its place in a flow and whether it is internal work.
fn run_standing(host: &Host, thread: &ThreadId, run: &RunId) -> (Option<Cursor>, bool) {
    let internal = reply_sink::run_sink(host, run) == ReplySink::InternalBoard;
    (origin::of_run(host, thread, run), internal)
}

/// [prepare] with the sending run's standing given: a board post's wake uses the standing the run
/// had when it posted ([note_post]), which outlives the run.
fn prepare_from(
    host: &Host,
    message: &Message<'_>,
    (cursor, internal): (Option<Cursor>, bool),
) -> Result<Option<Prepared>, Refusal> {
    let &Message {
        from_thread,
        from_run,
        to_thread,
        delivery,
        board,
        about,
    } = message;
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    if let (Some(from), Some(to)) = (
        conversation_bot(host, from_thread),
        conversation_bot(host, to_thread),
    ) && from.bot_id == to.bot_id
    {
        // Internal work never moves into another conversation of its own bot.
        let hidden = internal || cursor.as_ref().is_some_and(|c| flow_is_internal(host, c));
        return match hidden && from_thread != to_thread {
            true => Err(Refusal::OwnConversation),
            false => Ok(None),
        };
    }
    let (Some(from), Some(to)) = (participant(host, from_thread), participant(host, to_thread))
    else {
        return Ok(None);
    };
    if from.id == to.id || !(from.bot || to.bot) {
        return Ok(None);
    }
    if internal && cursor.is_none() {
        return Err(Refusal::FlowUnknown);
    }
    let hidden = internal || cursor.as_ref().is_some_and(|c| flow_is_internal(host, c));
    let in_conversation = !board && !hidden;
    let refuse = |refusal: Refusal| match in_conversation {
        true => Refusal::InConversation(Box::new(refusal)),
        false => refusal,
    };
    if cursor.is_none() {
        // Records that cannot be read say nothing about the run.
        let readable = with_flows(host, |f| (false, !f.broken)).0;
        return Err(refuse(match readable {
            true => Refusal::UnknownOrigin,
            false => Refusal::Unavailable("the bot-to-bot exchanges could not be read".to_owned()),
        }));
    }
    let shown_in = conversation_behind(host, from_thread);
    let request = HopRequest {
        cursor: cursor.as_ref(),
        from: &from.id,
        to: &to.id,
        to_thread,
        delivery,
        visibility: match in_conversation {
            true => Visibility::Conversation,
            false => Visibility::Internal,
        },
        from_run: Some(from_run),
        from_thread: Some(from_thread),
        from_external: crate::bot::capabilities::is_external_boundary(host, from_thread),
        to_external: crate::bot::capabilities::is_external_boundary(host, to_thread),
        to_ordinary: !to.bot,
        shown_in: shown_in.as_ref(),
        about,
        machine: None,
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
        Err(Refusal::HopLimitExceeded { .. } | Refusal::RequestLimit { .. }) if !stored => {
            return Err(refuse(Refusal::Unavailable(
                "the stop of this bot-to-bot exchange could not be stored".to_owned(),
            )));
        }
        other => other.map_err(refuse)?,
    };
    let prepared = Prepared {
        host: host.clone(),
        flow: admitted.flow.clone(),
        delivery: delivery.to_owned(),
        to_thread: to_thread.clone(),
        hop: admitted.hop,
        sent: false,
        left: false,
    };
    if !stored {
        drop(prepared);
        return Err(refuse(Refusal::Unavailable(
            "the bot-to-bot exchange could not be stored".to_owned(),
        )));
    }
    // Only the work of an internal flow is hidden: an answer in a conversation belongs in the chat.
    let internal_flow = with_flows(host, |f| (false, f.ledger.is_internal(&admitted.flow))).0;
    if internal_flow
        && to.bot
        && let Err(why) =
            reply_sink::mark_request(host, to_thread, delivery, ExecutionOrigin::InternalBoard)
    {
        drop(prepared);
        return Err(Refusal::Unavailable(why));
    }
    tracing::info!(target: "goat2_host_core::bot::board_collab", flow = %admitted.flow, hop = admitted.hop, from = %from.id, to = %to.id, "bot-to-bot board hand-off");
    Ok(Some(prepared))
}

/// Who a thread is in an exchange.
struct Participant {
    /// The bot it works for. A thread without one takes part under its own id.
    id: BotId,
    bot: bool,
}

/// How the id of a participant that is no bot begins.
const ORDINARY: &str = "thread:";

/// A worker, or another thread a bot started, counts as that bot: a bot and its own threads are one. None: the thread is
/// not on this machine.
fn participant(host: &Host, thread: &ThreadId) -> Option<Participant> {
    let card = host.store().card(thread)?;
    Some(match crate::core::actor::resolve_owning_bot(host, &card) {
        Some(bot) => Participant {
            id: bot.bot_id,
            bot: true,
        },
        None => Participant {
            id: BotId::new(format!("{ORDINARY}{thread}")),
            bot: false,
        },
    })
}

/// The bot's conversation `thread` is or works for, which shows the card of what starts there.
fn conversation_behind(host: &Host, thread: &ThreadId) -> Option<ThreadId> {
    let mut at = thread.clone();
    // Workers of workers: a bound, so a damaged tree ends.
    for _ in 0..16 {
        if conversation_bot(host, &at).is_some() {
            return Some(at);
        }
        at = super::routing::parent_thread_id(host, &host.store().card(&at)?)?;
    }
    None
}

/// The bot a thread works for: its own chat, a worker, or any other thread a bot started.
fn owning_bot(host: &Host, thread: &ThreadId) -> Option<goat2_contracts::BotProfile> {
    crate::core::actor::resolve_owning_bot(host, &host.store().card(thread)?)
}

/// Whether the run that took `hop` has ended. Read from the target's log: a waiter gets the answer before the hook of
/// that run's end is called.
fn is_answered(host: &Host, hop: &Hop) -> bool {
    hop.taken_by.as_ref().is_some_and(|run| {
        (host.store().fold(&hop.to_thread))
            .is_none_or(|fold| fold.active_run_id.as_ref() != Some(run))
    })
}

/// Whether the flow `at` stands in is hidden from the person.
fn flow_is_internal(host: &Host, at: &Cursor) -> bool {
    with_flows(host, |f| (false, f.ledger.is_internal(&at.flow))).0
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

/// A person's post is about to send `to_thread` an input keyed `delivery`: when `to_thread` is a bot's conversation, the
/// delivery starts a flow there (hop 0; the run that takes it is the flow's root) and the input is marked internal.
/// Report the send as with [prepare]. Ok(None): not a bot's conversation. Err: send nothing.
pub fn open_root(
    host: &Host,
    to_thread: &ThreadId,
    delivery: &str,
) -> Result<Option<Prepared>, Refusal> {
    open_board(host, to_thread, delivery, BoardStart::default())
}

/// [open_root] with the place where the woken run starts.
fn open_board(
    host: &Host,
    to_thread: &ThreadId,
    delivery: &str,
    start: BoardStart,
) -> Result<Option<Prepared>, Refusal> {
    if !super::runtime::installed(host) {
        return Ok(None);
    }
    let Some(to) = conversation_bot(host, to_thread) else {
        return Ok(None);
    };
    let start = BoardStart {
        external: start.external || crate::bot::capabilities::is_external_boundary(host, to_thread),
        ..start
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (admitted, stored) = with_flows(host, |f| {
        let before = f.ledger.clone();
        let admitted = (f.ledger).open_board(&to.bot_id, to_thread, delivery, start, now_ms);
        (f.ledger != before, admitted)
    });
    let prepared = Prepared {
        host: host.clone(),
        flow: admitted.flow,
        delivery: delivery.to_owned(),
        to_thread: to_thread.clone(),
        hop: admitted.hop,
        sent: false,
        left: false,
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
    returns::start(host);
    remote::start(host);
    cards::start(host);
}

/// Hook (lines appended to a thread): a hand-off's input was accepted; an internal run started a
/// worker; such a worker's report reached its bot (marked internal before any run takes it).
pub(crate) fn observed(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    let mut accepted: Vec<&InputId> = Vec::new();
    for line in lines {
        match &line.event {
            LogEvent::ChildStarted(started) => {
                worker_started(
                    host,
                    thread,
                    &started.child_thread_id,
                    started.by_item_id.as_str(),
                );
            }
            LogEvent::InputAccepted(i) => {
                origin::accepted(host, thread, i);
                if let goat2_contracts::InputSource::Child { thread_id } = &i.from {
                    worker_reported(host, thread, thread_id, &i.input_id);
                }
                accepted.push(&i.input_id);
            }
            // A cancelled input settles its request, and a question or a run's end changes a card.
            LogEvent::InputChanged(change) if change.cancelled == Some(true) => {
                recheck(host, thread);
            }
            // Archived: nobody goes on with what waits there.
            LogEvent::ThreadChanged(change) if matches!(change.archived_at, Some(Some(_))) => {
                recheck(host, thread);
            }
            LogEvent::RequestResolved(_) => {
                recheck(host, thread);
                cards::changed(host);
            }
            LogEvent::RequestOpened(_) | LogEvent::RunStarted(_) | LogEvent::RunFinished(_) => {
                cards::changed(host)
            }
            _ => {}
        }
    }
    let all = accepted;
    let accepted: Vec<(&str, &InputId)> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i) if i.created_by == Some(goat2_contracts::Actor::Agent) => {
                Some((i.client_request_id.as_str(), &i.input_id))
            }
            _ => None,
        })
        .collect();
    if !accepted.is_empty() {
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
    returns::said(host, thread, &all);
    // It was on its way when the person stopped the exchange.
    let late = |f: &Flows| all.iter().any(|input| f.ledger.withdrawn(input));
    if !all.is_empty() && with_flows(host, |f| (false, late(f))).0 {
        actions::withdraw_soon(host, thread);
    }
}

/// `worker` was started by the tool call `by_item` (`mcp:<run>:...`): when that run is internal
/// work, the worker is recorded with the run's place in its flow.
fn worker_started(host: &Host, thread: &ThreadId, worker: &ThreadId, by_item: &str) {
    let Some(run) = by_item
        .strip_prefix("mcp:")
        .and_then(|rest| rest.split(':').next())
        .map(RunId::new)
    else {
        return;
    };
    let hidden = reply_sink::run_sink(host, &run) == ReplySink::InternalBoard;
    let cursor = match hidden || owning_bot(host, thread).is_some() {
        true => origin::of_run(host, thread, &run),
        false => run_cursor(host, &run),
    };
    if cursor.is_none() && !hidden {
        return;
    }
    let visibility = match hidden || cursor.as_ref().is_some_and(|c| flow_is_internal(host, c)) {
        true => Visibility::Internal,
        false => Visibility::Conversation,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let person = (cursor.as_ref()).and_then(|at| origin::beside(host, thread, &run, at));
    with_flows(host, |f| {
        (
            f.ledger
                .add_worker(worker, cursor.as_ref(), visibility, person, now_ms),
            (),
        )
    });
}

/// The report `input` of `worker` reached `thread`: it resumes the place the worker was started from, and an internal
/// worker's report is internal.
fn worker_reported(host: &Host, thread: &ThreadId, worker: &ThreadId, input: &InputId) {
    let Some(found) = with_flows(host, |f| (false, f.ledger.worker(worker).cloned())).0 else {
        return;
    };
    if found.visibility.is_internal() && owning_bot(host, thread).is_some() {
        if let Err(err) = reply_sink::mark_input(host, input, ExecutionOrigin::InternalBoard) {
            // The run that takes it is still marked when it binds ([bound]).
            tracing::error!(target: "goat2_host_core::bot::board_collab", %thread, %err, "internal worker report not marked on disk");
        }
        with_flows(host, |f| (false, f.reports.insert(input.clone())));
    }
    let at = found.flow.clone().map(|flow| Cursor {
        flow,
        hop: found.hop,
        parent: found.parent.clone(),
    });
    // The exchange was stopped, and the worker was for other work too: that still gets its report.
    let stopped =
        (at.as_ref()).is_some_and(|at| with_flows(host, |f| (false, f.ledger.is_withdrawn(at))).0);
    if stopped && let Some(person) = &found.person {
        return origin::place(host, thread, input, Some(person.clone()));
    }
    // The exchange of a person's work may not have opened yet, so the report has nothing to be recorded in.
    if at.as_ref().is_some_and(Cursor::is_root) {
        return origin::place(host, thread, input, at);
    }
    let Some(bot) = conversation_bot(host, thread) else {
        return origin::place(host, thread, input, at);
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
    with_flows(host, |f| {
        let found = f.ledger.worker(worker);
        (false, found.is_some_and(|w| w.visibility.is_internal()))
    })
    .0
}

/// Whether `run` is internal board work: nothing it writes reaches a person, a channel or the
/// person's notes (false on a host without bot services).
pub fn is_internal_run(host: &Host, run: &RunId) -> bool {
    super::runtime::installed(host) && reply_sink::run_sink(host, run) == ReplySink::InternalBoard
}

/// Hook (a run took inputs): the hand-offs among them place the run in their flow, and a run
/// that takes one of an internal flow is internal work whatever else it carries.
pub(crate) fn bound(host: &Host, run: &RunId, inputs: &[InputId]) {
    let internal = with_flows(host, |f| {
        let (mut changed, cursor) = f.ledger.take(inputs);
        changed |= f.ledger.taken_by(inputs, run);
        let mut report = false;
        for input in inputs {
            report |= f.reports.remove(input);
        }
        let hidden = |f: &Flows, at: &Cursor| f.ledger.is_internal(&at.flow);
        let mut cursor = cursor;
        for placed in f.ledger.inputs.iter().filter(|p| inputs.contains(&p.id)) {
            let at = placed.at.clone();
            let hop = cursor.as_ref().map_or(at.hop, |c| c.hop.max(at.hop));
            let first = cursor
                .as_ref()
                .is_none_or(|c| (hidden(f, &at), at.hop) > (hidden(f, c), c.hop));
            cursor = match cursor {
                Some(known) if !first => Some(Cursor { hop, ..known }),
                _ => Some(Cursor { hop, ..at }),
            };
        }
        let internal = report || f.ledger.hides(inputs);
        if let Some(mut cursor) = cursor {
            match f.runs.get(run).cloned() {
                // The run already stands somewhere: the hidden place wins, then the higher hop, and the hop never drops.
                Some(at) if (hidden(f, &at), at.hop) >= (hidden(f, &cursor), cursor.hop) => {
                    let hop = at.hop.max(cursor.hop);
                    f.runs.insert(run.clone(), Cursor { hop, ..at });
                }
                Some(at) => {
                    cursor.hop = cursor.hop.max(at.hop);
                    f.runs.insert(run.clone(), cursor);
                }
                None => {
                    f.runs.insert(run.clone(), cursor);
                }
            }
        }
        if let Some(at) = f.runs.get(run).cloned() {
            let now_ms = chrono::Utc::now().timestamp_millis();
            changed |= f.ledger.stand(run, &at, now_ms);
        }
        (changed, internal)
    })
    .0;
    if internal {
        reply_sink::mark_run(host, run, ExecutionOrigin::InternalBoard);
    }
}

fn hidden_input(f: &Flows, input: &InputId) -> Option<bool> {
    match f.reports.contains(input) {
        true => Some(true),
        false => f.ledger.hidden(input),
    }
}

/// Whether `input` may go into the turn of `run`. Hidden work would hide the answer of a visible run, and the answer to a
/// visible request would stay hidden in an internal run, so each waits for a run of its own. A person's own message may
/// always go in: the host sees to it that it gets its reply.
pub(crate) fn may_join(host: &Host, run: &RunId, input: &InputId) -> bool {
    let internal = is_internal_run(host, run);
    with_flows(host, |f| {
        let visible =
            !internal && (f.runs.get(run)).is_some_and(|at| !f.ledger.is_internal(&at.flow));
        let joins = match hidden_input(f, input) {
            Some(true) => !visible,
            Some(false) => !internal,
            None => true,
        };
        (false, joins)
    })
    .0
}

/// How many of the queued `inputs`, from the first, may share a run ([may_join]).
pub(crate) fn batch_len(host: &Host, inputs: &[InputId]) -> usize {
    with_flows(host, |f| {
        let mut kind = None;
        let other = inputs.iter().position(|input| {
            // Work of a stopped exchange is about to be taken back ([actions::withdraw]).
            if f.ledger.withdrawn(input) {
                return true;
            }
            let hidden = hidden_input(f, input);
            let differs = kind.is_some() && hidden.is_some() && kind != hidden;
            kind = kind.or(hidden);
            differs
        });
        (false, other.unwrap_or(inputs.len()))
    })
    .0
}

/// Hook (the engine declined a steer): its hand-offs are on their way again. The run keeps its place, so its count never
/// drops.
pub(crate) fn unbound(host: &Host, run: &RunId, inputs: &[InputId]) {
    with_flows(host, |f| (f.ledger.untake(inputs, run), ()));
}

/// Hook (a run ended): it stands nowhere any more.
pub(crate) fn run_ended(host: &Host, run: &RunId) {
    with_flows(host, |f| {
        f.runs.remove(run);
        (f.ledger.read_for_good(run), ())
    });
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
                .map(|b| match names.get(b) {
                    Some(name) => name.as_str(),
                    None if b.as_str().starts_with(ORDINARY) => "a thread",
                    None => b.as_str(),
                })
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
