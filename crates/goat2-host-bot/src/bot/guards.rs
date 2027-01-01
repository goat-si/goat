//! Receipt guards for a person's message to a bot (PRD bot-reply.md, part2 done criterion 3).
//!
//! Every message a person sends a bot gets one receipt: the bot's own `goat_send_to_user` ack or
//! result (`session`), else at 20 s a host progress line (`fallback`) unless the session is
//! already composing its answer, else at 55 s the fixed line (`fixed`). A run that ends with a
//! final answer but no `result` sends that answer as the result.
//! Results of background work the bot has not told the person are held across a restart
//! ([held_results]).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2):
//! - `channels/ChannelSessionFirst.ts:59-62` ACK_MS 20_000, FIXED_LINE_MS 55_000,
//!   CHECK_INTERVAL_MS 5_000; check() skips a session that is answering or composing; one
//!   receipt per message (commit only while no receipt is committed); from 55 s the fixed line
//!   owns the receipt.
//! - `channels/channelSessionProgress.ts` sessionProgress (answering / composing / working with
//!   the last 3 steps of 120 chars / queued) and workStep wording.
//! - `channels/channelCopy.ts:10` sessionWorking, verbatim.
//! - `channels/channelSessionReceipt.ts` sessionFinalText: a final answer that repeats the
//!   session's first line sends only what follows.
//! - `channels/ChannelSessionFirst.ts:393-416` (observe) with `channelSessionReceipt.ts`
//!   sealedSessionReceipt: the session's first top-level assistant message of the run is the
//!   message's receipt (source session) once a later item of the run that is neither a message
//!   nor reasoning shows it was not the final answer. So a session that writes "I'll check the
//!   logs" and goes on to work acks the person even when it never calls goat_send_to_user.
//!
//! Adapted: v1's 20 s line is written by the reception model from progressSummary; GOAT 2 has
//! no reception model, so the host writes the line from the same progress facts, told as kinds
//! of work in plain words ([Step]): the session's raw commands, tool names, paths and search
//! text never reach the person (argv can hold secrets). Not carried:
//! deadlines across a restart (quitting the app ends the work, PART1 fixed decision). v1 seals
//! the message when the next item exists; the GOAT 2 log records items when they complete, so
//! the next item seals it when that item completes.
//!
//! A message the person cancels while it waits in the queue (`input.changed {cancelled: true}`,
//! from any cancel path) will never run: its guard ends without a line ([Cancelled]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use goat2_contracts::{
    InputId, LogEvent, NotificationSource, NotifyKind, RunId, RunOutcome, ThreadId, TurnItemBody,
    UserNotified,
};

use crate::bot::HostBots as _;
use crate::core::Host;
use goat2_host_kit::push::silence::{is_no_reply_placeholder, visible_bot_reply};
use goat2_host_ports::bot::empty_prompt::EmptyPromptFilter;

use super::receipt_lang::ReceiptLang;
pub use goat2_host_core::bot::guards::GuardOptions;

/// v1 CHANNEL_COPY.sessionWorking.
pub const SESSION_WORKING: &str = "Working on it — I'll reply here.";
const STEPS_TOLD: usize = 3;
/// The most result messages (bubbles) one message of the person gets in a run: one short reply,
/// or a short lead-in plus a separate draft, report or code to copy (GOAT 2, owner 2026-12-05).
/// A run with no person's message (a worker's wake) sends at most as many.
pub const MAX_RESULT_BUBBLES: usize = 3;

/// Who wrote a receipt (v1 commit source).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Session,
    Fallback,
    Fixed,
}

impl Source {
    /// `UserNotified.source`.
    pub fn wire(self) -> NotificationSource {
        match self {
            Self::Session => NotificationSource::Session,
            Self::Fallback => NotificationSource::Fallback,
            Self::Fixed => NotificationSource::Fixed,
        }
    }
}

#[derive(Debug, Clone)]
struct Pending {
    thread: ThreadId,
    accepted: Instant,
    /// Where the message stands in the thread's log.
    seq: u64,
    run: Option<RunId>,
    /// The line that took this message's receipt slot ([may_send] grants one ack per slot).
    receipt: Option<Source>,
    /// A line of its run already told the person ([cover_run]), so the host writes none of its own.
    /// Taken back when the message leaves that run ([unbind]).
    covered: bool,
    /// The language the person wrote in: the host's wait lines use it (#4245).
    lang: ReceiptLang,
}

impl Pending {
    /// Whether the person still waits for a sign that this message arrived.
    fn owes_receipt(&self) -> bool {
        self.receipt.is_none() && !self.covered
    }
}

/// One line is the receipt of every message its run carries: a burst of steers gets one.
fn cover_run(pending: &mut HashMap<InputId, Pending>, inputs: &[InputId]) {
    for id in inputs {
        if let Some(p) = pending.get_mut(id) {
            p.covered = true;
        }
    }
}

/// What a bot run owes: the person's messages it carries and which got their result.
#[derive(Debug, Clone, Default)]
struct RunState {
    inputs: Vec<InputId>,
    answered: Vec<InputId>,
    /// The messages the run carried when its last result was written. One result can answer them all,
    /// so none of them gets [SESSION_NO_REPLY]; only `answered` decides about a real final answer.
    heard: Vec<InputId>,
    /// Result messages each answered message got ([MAX_RESULT_BUBBLES]).
    bubbles: HashMap<InputId, usize>,
    results: usize,
    acks: usize,
    /// The session's last ack line (sessionFinalText).
    ack: Option<String>,
    /// The run's first top-level assistant message, not yet sent as a receipt (v1 observe).
    first_message: Option<String>,
    /// The first message was looked at (sent, or a receipt already existed): later messages of
    /// the run are never receipts.
    first_settled: bool,
}

/// Per-host guard state.
#[derive(Debug, Default)]
pub struct Guards {
    pending: HashMap<InputId, Pending>,
    runs: HashMap<RunId, RunState>,
    /// Where the host's last line for a run stands in the log of its thread. Messages accepted before it that join the
    /// run later have it as their receipt too ([bind]).
    told: HashMap<ThreadId, (RunId, u64)>,
    promise_nudged_chains: HashMap<ThreadId, ChainState>,
    scheduled_runs: HashSet<RunId>,
    fast_tier_runs: HashSet<RunId>,
    /// Reply sinks set on inputs and runs ([reply_sink]).
    sinks: reply_sink::Sinks,
    /// The person's replies owed after internal runs ([reply_sink]).
    obligations: reply_sink::Stored<goat2_host_ports::bot::reply_sink::ReplyObligations>,
    /// Internal marks of inputs not yet run ([reply_sink]).
    marks: reply_sink::Stored<goat2_host_ports::bot::reply_sink::InputMarks>,
    /// Results of background work the person has not been told ([held_results]).
    held: reply_sink::Stored<goat2_host_ports::bot::held_results::HeldResults>,
    /// Threads whose held results a task looks after.
    held_watched: HashSet<ThreadId>,
}

pub mod held_results;
mod policy_stop;
mod promise;
pub mod reply_sink;
pub use held_results::{format_child_fallback, watch_child_report};
use policy_stop::PolicyStop;
pub use promise::{check_promise, mark_fast_tier, schedule_created, schedule_finished};

#[derive(Debug)]
struct ChainState {
    anchor: InputId,
    nudged: bool,
    noticed: bool,
}
const MAX_PROMISE_CHAINS: usize = 1024;

/// Inputs of a bot thread a log line cancelled (`input.changed {cancelled: true}`), noted while
/// that line is published ([observed]), so no guard writes a line for them after the cancel is
/// on disk ([commit], [forget_cancelled]). Its own lock, never held while the guards lock is
/// taken: [observed] runs inside an append the guards lock may be holding. Bounded: cancelled
/// inputs no guard watched (a worker's report, a wake) leave oldest first.
#[derive(Debug, Default)]
pub struct Cancelled {
    order: VecDeque<InputId>,
    ids: HashSet<InputId>,
}
const MAX_CANCELLED: usize = 1024;

impl Cancelled {
    fn note(&mut self, id: &InputId) {
        if !self.ids.insert(id.clone()) {
            return;
        }
        self.order.push_back(id.clone());
        while self.order.len() > MAX_CANCELLED {
            if let Some(old) = self.order.pop_front() {
                self.ids.remove(&old);
            }
        }
    }

    fn take(&mut self, id: &InputId) -> bool {
        if !self.ids.remove(id) {
            return false;
        }
        self.order.retain(|i| i != id);
        true
    }
}

/// Whether a published line cancelled this input. Read inside the append's publication order, so
/// a cancel appended before the receipt line is always seen ([commit]).
fn is_cancelled(host: &Host, input: &InputId) -> bool {
    host.bot_services()
        .cancelled
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ids
        .contains(input)
}

/// Under the guards lock: when this message was cancelled, its guard ends here (no line).
fn forget_cancelled(host: &Host, guards: &mut Guards, input: &InputId) -> bool {
    let cancelled = host
        .bot_services()
        .cancelled
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take(input);
    if cancelled && let Some(p) = guards.pending.remove(input) {
        // A queued message is in no run; one a start carried leaves that run's list too.
        if let Some(run) = p.run {
            forget_inputs(guards, &run, std::slice::from_ref(input));
        }
    }
    cancelled
}

fn stale_promise_nudge(
    lines: &[goat2_contracts::LogLine],
    run: &RunId,
    queued_human: bool,
) -> bool {
    if queued_human {
        return true;
    }
    let Some(finished) = lines
        .iter()
        .position(|line| matches!(&line.event, LogEvent::RunFinished(f) if &f.run_id == run))
    else {
        return true;
    };
    lines[finished + 1..]
        .iter()
        .any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.from.is_human()))
}

pub(crate) fn nudge_is_stale(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let Some(fold) = host.store().fold(thread) else {
        return true;
    };
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return true;
    };
    stale_promise_nudge(
        &lines,
        run,
        fold.queued_inputs
            .iter()
            .any(|input| input.source.is_human()),
    )
}

fn reset_promise_chain(guards: &mut Guards, thread: &ThreadId, anchor: InputId) {
    if !guards.promise_nudged_chains.contains_key(thread)
        && guards.promise_nudged_chains.len() >= MAX_PROMISE_CHAINS
        && let Some(old) = guards.promise_nudged_chains.keys().next().cloned()
    {
        guards.promise_nudged_chains.remove(&old);
    }
    guards
        .promise_nudged_chains
        .insert(thread.clone(), ChainState::new(anchor));
}
#[derive(Debug, PartialEq, Eq)]
enum PromiseAction {
    Nudge,
    Notice,
    None,
}
impl ChainState {
    fn new(anchor: InputId) -> Self {
        Self {
            anchor,
            nudged: false,
            noticed: false,
        }
    }
    fn violation(&mut self) -> PromiseAction {
        if !self.nudged {
            self.nudged = true;
            PromiseAction::Nudge
        } else if !self.noticed {
            self.noticed = true;
            PromiseAction::Notice
        } else {
            PromiseAction::None
        }
    }
}

/// Items of a bot run seen in the log, in order, for [observe].
#[derive(Debug)]
pub(crate) enum Seen {
    Message {
        run: RunId,
        text: String,
    },
    Work {
        thread: ThreadId,
        run: RunId,
    },
    /// Queued inputs a log line cancelled ([note_cancelled]).
    Cancelled {
        inputs: Vec<InputId>,
    },
}

/// Hook (every appended batch, inside Host::publish): pass the run items on to the observer
/// task. Takes no lock here, since a receipt is written while the guards lock is held and that
/// append publishes again. Only a bot's own session thread is looked at (a cheap memory check
/// first), so other threads' items are never copied; the channel is unbounded and carries only
/// those threads' items.
pub(crate) fn observed(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
    reply_sink::observe_inputs(host, thread, lines);
    held_results::observe_inputs(host, lines);
    crate::bot::work_ledger::observe_person_resume(host, thread, lines);
    note_cancelled(host, thread, lines);
    if !lines
        .iter()
        .any(|l| matches!(l.event, LogEvent::ItemCompleted(_)))
        || !super::registry::is_bot_thread(host, thread)
    {
        return;
    }
    let mut seen = Vec::new();
    for line in lines {
        let LogEvent::ItemCompleted(done) = &line.event else {
            continue;
        };
        match &done.item.body {
            TurnItemBody::AssistantMessage { text, .. } => {
                if done.item.parent_item_id.is_none() {
                    seen.push(Seen::Message {
                        run: done.run_id.clone(),
                        text: text.clone(),
                    });
                }
            }
            TurnItemBody::Reasoning { .. } => {}
            _ => seen.push(Seen::Work {
                thread: thread.clone(),
                run: done.run_id.clone(),
            }),
        }
    }
    if seen.is_empty() {
        return;
    }
    if let Some(tx) = host
        .bot_services()
        .seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        && tx.send(seen).is_ok()
    {
        host.bot_services()
            .seen_batches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// [observed]: the queued inputs of a bot thread this batch cancelled. Takes only the
/// [Cancelled] lock; [Seen::Cancelled] then ends their guards at once on the observer task.
fn note_cancelled(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
    let ids: Vec<InputId> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputChanged(c) if c.cancelled == Some(true) => Some(c.input_id.clone()),
            _ => None,
        })
        .collect();
    // Every thread whose person's messages get a guard ([crate::bot::input_accepted]): the
    // session, its tabs and channel conversations.
    if ids.is_empty() || !host.is_bot_conversation(thread) {
        return;
    }
    {
        let mut cancelled = host
            .bot_services()
            .cancelled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in &ids {
            cancelled.note(id);
        }
    }
    if let Some(tx) = host
        .bot_services()
        .seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        let _ = tx.send(vec![Seen::Cancelled { inputs: ids }]);
    }
}

/// Batches [observed] passed on (tests: other threads' appends pass nothing).
pub fn seen_batches(host: &Host) -> u64 {
    host.bot_services()
        .seen_batches
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// Host start: the one task that turns a session's first message into its receipt, in log order.
pub(crate) fn start(host: &Host) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<Seen>>();
    *host
        .bot_services()
        .seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
    let h = host.clone();
    let task = tokio::spawn(async move {
        while let Some(batch) = rx.recv().await {
            for seen in batch {
                observe(&h, seen).await;
            }
        }
    });
    host.track(&task);
    reply_sink::start(host);
    held_results::start(host);
}

fn guards(host: &Host) -> std::sync::MutexGuard<'_, Guards> {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

mod receipts;
pub use receipts::*;

/// The inputs a run carries (start or accepted steer).
pub(crate) fn bind(host: &Host, run: &RunId, inputs: &[InputId]) {
    reply_sink::bind_marks(host, run, inputs);
    held_results::bind(host, run, inputs);
    let mut guards = guards(host);
    let Guards { pending, told, .. } = &mut *guards;
    let mut bound = Vec::new();
    for id in inputs {
        if let Some(p) = pending.get_mut(id) {
            p.run = Some(run.clone());
            // A steer is accepted and on disk before it is bound, and the host can write its line in between.
            let told = told.get(&p.thread);
            p.covered |= told.is_some_and(|(told, line)| told == run && p.seq < *line);
            bound.push(id.clone());
        }
    }
    // Only runs that carry a person's message to a bot keep state (no entry for other threads).
    if bound.is_empty() {
        return;
    }
    let state = guards.runs.entry(run.clone()).or_default();
    for id in bound {
        if !state.inputs.contains(&id) {
            state.inputs.push(id);
        }
    }
}

/// The start or steer that carried these inputs was not taken: they wait in the queue again
/// (their guard goes on as queued, a receipt already sent stays).
pub(crate) fn unbind(host: &Host, run: &RunId, inputs: &[InputId]) {
    held_results::unbind(host, run, inputs);
    let mut guards = guards(host);
    for id in inputs {
        if let Some(p) = guards.pending.get_mut(id)
            && p.run.as_ref() == Some(run)
        {
            p.run = None;
            p.covered = false;
        }
    }
    forget_inputs(&mut guards, run, inputs);
}

/// These inputs will never run (refused for good, or held behind a resend request the person
/// answers): their guards end without a line.
pub(crate) fn drop_inputs(host: &Host, run: &RunId, inputs: &[InputId]) {
    held_results::unbind(host, run, inputs);
    let mut guards = guards(host);
    for id in inputs {
        guards.pending.remove(id);
    }
    forget_inputs(&mut guards, run, inputs);
}

fn forget_inputs(guards: &mut Guards, run: &RunId, inputs: &[InputId]) {
    if let Some(state) = guards.runs.get_mut(run) {
        state.inputs.retain(|i| !inputs.contains(i));
        state.answered.retain(|i| !inputs.contains(i));
        state.heard.retain(|i| !inputs.contains(i));
        state.bubbles.retain(|i, _| !inputs.contains(i));
        if state.inputs.is_empty() && state.acks == 0 && state.results == 0 {
            guards.runs.remove(run);
        }
    }
}

/// Scheduled system turns have one result slot. A tool may run before the
/// watcher has seen RunStarted, so also match the active input in that window.
pub(crate) fn is_firing(host: &Host, run: &RunId) -> bool {
    let pending: Vec<_> = {
        let active = host
            .scheduled_tasks()
            .active_runs()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active
            .values()
            .any(|firing| firing.run_id.as_ref() == Some(run))
        {
            return true;
        }
        active
            .values()
            .filter(|firing| firing.run_id.is_none())
            .filter_map(|firing| Some((firing.thread_id.clone(), firing.input_id.clone()?)))
            .collect()
    };
    pending.into_iter().any(|(thread, input)| {
        host.store().fold(&thread).is_some_and(|fold| {
            fold.active_run_id.as_ref() == Some(run) && fold.active_run_input_ids.contains(&input)
        })
    })
}

/// Whether `goat_send_to_user` may send `kind` for a bot run now (under the fence). A bot run
/// can carry several messages (steered in), so the Part 1 "once per run per kind" becomes once
/// per message: an ack while a message of the run has no receipt. A result answers a message
/// that has none yet; once every message has one, a further result is another bubble of the
/// newest answered message, up to [MAX_RESULT_BUBBLES] each. A run with no person's message (a
/// worker's wake) sends one ack and up to [MAX_RESULT_BUBBLES] results, or one result for a routine.
pub(crate) fn may_send(host: &Host, run: &RunId, kind: NotifyKind) -> bool {
    let guards = guards(host);
    // An internal execution never writes to the person, whatever it asks ([reply_sink]).
    if !reply_sink::sink_in(&guards, run).allows(reply_sink::DeliveryTarget::UserChat) {
        return false;
    }
    let state = guards.runs.get(run).cloned().unwrap_or_default();
    if state.inputs.is_empty() {
        drop(guards);
        return match kind {
            NotifyKind::Ack => state.acks == 0,
            NotifyKind::Result => {
                state.results == 0 || (state.results < MAX_RESULT_BUBBLES && !is_firing(host, run))
            }
            // A kind this host does not know is never sent (never grants a line); a notice is the
            // host's own (the watchdog), never a session's.
            NotifyKind::Notice | NotifyKind::Unknown(_) => false,
        };
    }
    match kind {
        NotifyKind::Ack => state
            .inputs
            .iter()
            .any(|i| guards.pending.get(i).is_some_and(|p| p.receipt.is_none())),
        NotifyKind::Result => {
            state.inputs.iter().any(|i| !state.answered.contains(i))
                || state.answered.last().is_some_and(|newest| {
                    state.bubbles.get(newest).copied().unwrap_or(1) < MAX_RESULT_BUBBLES
                })
        }
        NotifyKind::Notice | NotifyKind::Unknown(_) => false,
    }
}

/// The session sent a line for `run` (under the fence, after it was written).
pub(crate) fn sent(host: &Host, thread: &ThreadId, run: &RunId, kind: NotifyKind, text: &str) {
    let mut guards = guards(host);
    let is_result = kind == NotifyKind::Result;
    let Guards { pending, runs, .. } = &mut *guards;
    let state = runs.entry(run.clone()).or_default();
    // Each line answers one message, the oldest still owed it (a run carries several messages
    // when the person's later ones were steered in).
    let receipted = |id: &InputId| pending.get(id).is_none_or(|p| p.receipt.is_some());
    let satisfied = match kind {
        NotifyKind::Ack => {
            state.acks += 1;
            state.ack = Some(text.to_owned());
            // The session's own ack: its first message is no longer a receipt.
            state.first_settled = true;
            state.first_message = None;
            state.inputs.iter().find(|i| !receipted(i)).cloned()
        }
        NotifyKind::Result => {
            state.results += 1;
            // The session answered: its first message is no longer a receipt either, so a tool
            // call after this result never seals an earlier message as a late ack.
            state.first_settled = true;
            state.first_message = None;
            let next = state
                .inputs
                .iter()
                .find(|i| !state.answered.contains(i))
                .cloned();
            if let Some(id) = &next {
                state.answered.push(id.clone());
                state.bubbles.insert(id.clone(), 1);
            } else if let Some(newest) = state.answered.last() {
                // Another bubble of the newest answered message.
                *state.bubbles.entry(newest.clone()).or_insert(1) += 1;
            }
            state.heard.clone_from(&state.inputs);
            next
        }
        NotifyKind::Notice | NotifyKind::Unknown(_) => return,
    };
    cover_run(pending, &state.inputs);
    if let Some(id) = satisfied
        && let Some(p) = pending.get_mut(&id)
        && p.receipt.is_none()
    {
        p.receipt = Some(Source::Session);
    }
    if is_result {
        drop(guards);
        held_results::answered(host, thread, run);
    }
}

/// The line for a bot run that failed before it answered a message (GOAT 2: v1 has no session
/// failure line; this keeps "every message gets a receipt" without claiming work goes on).
pub const SESSION_FAILED: &str =
    "I couldn't finish that. Open my thread in GOAT to see what happened.";

/// The line for a person's message whose bot run completed without a reply and handed no work
/// on (no worker, ask, watch or schedule left running): the person hears that the bot finished
/// without one, never silence, and never a placeholder the model wrote instead ("NO_REPLY",
/// "No response."). English; [ReceiptLang::session_no_reply] writes it in the person's language.
pub const SESSION_NO_REPLY: &str = "I finished without writing a reply. Please ask me again.";

/// A bot run ended (inside finish_run, under the fence, after `run.finished`): a final answer
/// still owed to a message of the run is sent as its result; a run that failed (or whose start
/// is unknown) without one says so; a run the person or the host stopped sends nothing. The
/// run's guards end either way, so no working line follows.
///
/// A final message that only says "nothing" ([is_no_reply_placeholder]: `NO_REPLY`,
/// "No response.", a silent marker) is no answer and never reaches the person. A person's
/// message whose run completed with no answer is never left in silence: with work handed on
/// ([work_handed_on]) the worker reports later, so only a message nobody acknowledged gets the
/// working line; with nothing handed on the person hears that the bot finished without a reply.
/// A run GOAT's permissions stopped says that instead of asking the person to ask again, or
/// beside its answer ([policy_stop]).
pub(crate) fn run_finished(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    last_answer: &str,
) {
    guards(host).told.remove(thread);
    // An internal execution's answer is withheld; the person's messages it carried stay owed.
    if reply_sink::finish_internal(host, thread, run) {
        return;
    }
    // A run someone stopped needs no reason.
    let mut stop = match outcome {
        RunOutcome::Interrupted => None,
        _ => PolicyStop::of_run(host, thread, run),
    };
    let replied = run_lines(host, thread, run, outcome, last_answer, &mut stop);
    reply_sink::after_run(host, thread, run, outcome, replied, &mut stop);
    if let Some(stop) = stop {
        stop.notice(host, thread, run);
    }
}

/// [run_finished]'s lines for a run that may reach the person. Returns whether a result reached
/// the person in this run (sent by the session, or written now) or is still being written.
fn run_lines(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    last_answer: &str,
    stop: &mut Option<PolicyStop>,
) -> reply_sink::Reply {
    use reply_sink::Reply;
    let sent = |state: &RunState| {
        if state.results > 0 {
            Reply::Sent
        } else {
            Reply::None
        }
    };
    let (state, text, owed, unacknowledged, lang, scheduled) = {
        let mut guards = guards(host);
        let state = guards.runs.remove(run).unwrap_or_default();
        // The run's messages in the order they joined it: the oldest one's language, and whether
        // one of them has no receipt yet.
        let owned: Vec<(ReceiptLang, bool)> = state
            .inputs
            .iter()
            .filter_map(|id| guards.pending.get(id))
            .map(|p| (p.lang, p.owes_receipt()))
            .collect();
        let unacknowledged = owned.iter().find(|(_, none)| *none).map(|(lang, _)| *lang);
        let lang = owned.first().map(|(lang, _)| *lang).unwrap_or_default();
        let scheduled = guards.scheduled_runs.contains(run);
        guards.pending.retain(|_, p| p.run.as_ref() != Some(run));
        let text = answer_text(state.ack.as_deref(), last_answer);
        let owed = if state.inputs.is_empty() {
            state.results == 0
        } else {
            state.inputs.iter().any(|i| !state.answered.contains(i))
        };
        (state, text, owed, unacknowledged, lang, scheduled)
    };
    let persons = !state.inputs.is_empty();
    if !owed {
        // A run whose results were all sent earlier settles held results with a real final
        // answer. A result still owed settles them only once it is written (below); a placeholder
        // or an answer that only repeats the ack never does.
        if !text.is_empty() {
            held_results::answered(host, thread, run);
        }
        return sent(&state);
    }
    let (text, source, kind) = if !text.is_empty() {
        // The bot's own final answer (v1 commit source "session").
        (text, NotificationSource::Session, NotifyKind::Result)
    } else {
        match outcome {
            // The engine failed on a worker's wake: the lines of the results it carried say so
            // more usefully than a failure the person did not cause.
            RunOutcome::Failed | RunOutcome::KnownUnknown
                if !persons && held_results::run_failed(host, run) =>
            {
                return sent(&state);
            }
            RunOutcome::Failed | RunOutcome::KnownUnknown => (
                SESSION_FAILED.to_owned(),
                NotificationSource::Fixed,
                NotifyKind::Result,
            ),
            // The last result came after every message still open, so it can have answered them all.
            RunOutcome::Completed
                if !state.inputs.is_empty()
                    && (state.inputs.iter())
                        .all(|i| state.answered.contains(i) || state.heard.contains(i)) =>
            {
                return sent(&state);
            }
            // A person's message the run completed without answering.
            RunOutcome::Completed if !state.inputs.is_empty() => {
                if scheduled || work_handed_on(host, thread) {
                    let Some(lang) = unacknowledged else {
                        return sent(&state);
                    };
                    (
                        lang.session_working().to_owned(),
                        NotificationSource::Fixed,
                        NotifyKind::Ack,
                    )
                } else {
                    // Taken here: this line is tried again until it is written.
                    let text = stop.take().map_or_else(
                        || lang.session_no_reply().to_owned(),
                        |stop| stop.text(lang),
                    );
                    (text, NotificationSource::Fixed, NotifyKind::Result)
                }
            }
            // A worker's wake with nothing to say (its results stay held, [held_results]), or stopped:
            // no line.
            RunOutcome::Completed | RunOutcome::Interrupted | RunOutcome::Unknown(_) => {
                return sent(&state);
            }
        }
    };
    let session_answer = source == NotificationSource::Session;
    let result_line = kind == NotifyKind::Result;
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: Some(run.clone()),
        kind,
        text,
        source: Some(source),
    });
    if let Err(err) = host.append(thread, vec![event.clone()]) {
        // The run's only remaining obligation.
        tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "bot result not written; retrying");
        write_later(host, thread, run, event, move |host, thread, run| {
            if session_answer {
                held_results::answered(host, thread, run);
            }
            if result_line {
                reply_sink::late_reply(host, thread, run);
            }
        });
        return if result_line {
            Reply::Pending
        } else {
            sent(&state)
        };
    } else if session_answer {
        held_results::answered(host, thread, run);
    }
    if result_line {
        Reply::Sent
    } else {
        sent(&state)
    }
}

/// Write a run's line that could not be written: tried again a few times, then given up loudly.
fn write_later(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    event: LogEvent,
    written: impl FnOnce(&Host, &ThreadId, &RunId) + Send + 'static,
) {
    let (host, thread, run) = (host.clone(), thread.clone(), run.clone());
    // A scheduled fallback can settle this result before the retry. Only count
    // deliveries since this attempt: earlier bubbles may answer other inputs.
    let after = host.store().last_seq(&thread).unwrap_or_default();
    let tracker = host.clone();
    let task = tokio::spawn(async move {
        let every = host.options().bot_guards.check_every;
        for _ in 0..RESULT_RETRIES {
            tokio::time::sleep(every).await;
            match retry_line(&host, &thread, &run, after, &event).await {
                Ok(()) => return written(&host, &thread, &run),
                Err(err) => {
                    tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "bot result not written")
                }
            }
        }
        tracing::error!(target: "goat2_host_core::bot::guards", %thread, "bot result never written");
    });
    tracker.track(&task);
}

/// Race a late result only under the same fence as the scheduler. If the log
/// cannot be checked, retry later instead of assuming the result is absent.
async fn retry_line(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    after: u64,
    event: &LogEvent,
) -> goat2_host_core::store::StoreResult<()> {
    let _fenced = host.fence_lock(thread).lock_owned().await;
    if matches!(event, LogEvent::UserNotified(n) if n.kind == NotifyKind::Result)
        && reply_sink::result_in_log(host, thread, run, after)?
    {
        return Ok(());
    }
    host.append(thread, vec![event.clone()]).map(|_| ())
}

/// How often a bot run's final line is tried again after a failed write.
const RESULT_RETRIES: usize = 12;

/// What of a run's final message reaches the person: the text after the ack line it repeats
/// ([final_text]) without a closing footer that asks nothing (`NEEDS INPUT: none`,
/// [EmptyPromptFilter]), and nothing when that is only a placeholder ([is_no_reply_placeholder])
/// or only such a footer. A turn echo the agent leaked into its answer (`user` then
/// `<USER_REQUEST>...</USER_REQUEST>`, [visible_bot_reply]) is taken out first: a marker
/// with only an echo after it says nothing, and the answer around an echo is kept.
fn answer_text(ack: Option<&str>, last_answer: &str) -> String {
    let Some(text) = visible_bot_reply(last_answer) else {
        return String::new();
    };
    let text = goat2_contracts::leaf_directives::strip_leaf_directives(&text, false);
    let text = final_text(ack, &text);
    let text = EmptyPromptFilter::strip_empty_footer(&text).into_owned();
    if is_no_reply_placeholder(&text) {
        String::new()
    } else {
        text
    }
}

/// Whether the bot's thread still has work it handed on that reports back by itself: a child
/// thread at work (a run going, or its card queued, running or waiting on the person; an idle
/// child that has not ended is no work), a running or queued work-ledger entry of its bot, an ask
/// waiting for the person, or a pull request watch (the obligations [check_promise] counts).
fn work_handed_on(host: &Host, thread: &ThreadId) -> bool {
    let Some(fold) = host.store().fold(thread) else {
        return false;
    };
    let child_at_work = |id: &ThreadId| {
        host.runtime_of(id)
            .is_some_and(|rt| rt.active_run.is_some())
            || host.store().card(id).is_some_and(|card| {
                matches!(
                    card.status,
                    goat2_contracts::ThreadStatus::Queued
                        | goat2_contracts::ThreadStatus::Running
                        | goat2_contracts::ThreadStatus::NeedsYou
                )
            })
    };
    if fold.running_child_ids.iter().any(child_at_work)
        || fold
            .open_requests
            .iter()
            .any(crate::bot::asks::is_agent_ask)
        || host.pr_watch_count(thread) > 0
    {
        return true;
    }
    crate::bot::registry::bot_of_thread(host, thread).is_some_and(|bot| {
        crate::bot::work_ledger::with(host, |ledger| {
            ledger.entries.iter().any(|e| {
                e.bot_id == bot.bot_id
                    && matches!(
                        e.state,
                        crate::bot::work_ledger::WorkState::Running
                            | crate::bot::work_ledger::WorkState::Queued
                    )
            })
        })
    })
}

/// How many messages and runs the guards track now (tests).
#[doc(hidden)]
pub fn tracked(host: &Host) -> (usize, usize) {
    let guards = guards(host);
    (guards.pending.len(), guards.runs.len())
}

/// Person messages still owed a receipt: no session line and no host line yet (tests).
pub fn owed(host: &Host) -> usize {
    let guards = guards(host);
    guards.pending.values().filter(|p| p.owes_receipt()).count()
}

#[cfg(test)]
pub(super) mod tests;
