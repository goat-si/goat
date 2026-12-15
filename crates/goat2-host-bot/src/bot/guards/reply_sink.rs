//! Reply-sink isolation for bot executions ([goat2_host_ports::bot::reply_sink]).
//!
//! An execution marked internal (board or bot-to-bot work: [ExecutionOrigin::InternalBoard], set
//! on the input that starts or joins it with [mark_input] before it is sent, or on the run with
//! [mark_run]) never delivers to the person: `goat_send_to_user` is refused ([super::may_send]),
//! its final answer is withheld ([finish_internal]) so neither the chat nor a connected channel
//! mirroring it receives a line, and it cannot change the person's notes ([may_deliver] with
//! [DeliveryTarget::PersonalMemory]). The sink is the boundary; no text the model writes (a
//! "no reply" marker or anything else) decides it. Whoever marks the work reads its answer from
//! the thread itself.
//!
//! A person's message that ran inside such an execution still needs its reply: it becomes a
//! durable obligation (`<dataDir>/bot-reply-obligations.json`) that waits for the workers the
//! thread still runs, then wakes the bot with its own input ([OWED_REPLY_WAKE]). Only the run
//! that carries that wake settles it ([after_run]), once its reply is written: an unrelated
//! reply on the same thread never does. A wake run that ends with nothing to say while no work
//! is left gets the fixed no-reply line, so the message is never left without an answer. At
//! start the host reconciles: workers that reported while it was down release their
//! obligations, a reply already in the log settles its obligation, and every other due one wakes
//! the bot again.

use std::collections::{BTreeSet, HashMap, VecDeque};

use goat2_contracts::{
    InputId, InputSource, LogEvent, NotificationSource, NotifyKind, RunId, RunOutcome, ThreadId,
    UserNotified,
};
pub use goat2_host_ports::bot::reply_sink::{
    DeliveryTarget, ExecutionOrigin, OBLIGATIONS_FILE, OPEN_MAX, ReplyObligations, ReplySink,
};

use super::super::receipt_lang::ReceiptLang;
use super::Guards;
use crate::bot::HostBots as _;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// Input marks kept at most: a mark is consumed when its run starts, so only marks of inputs that
/// never ran pile up; the oldest of those go first.
const MARKS_MAX: usize = 16_384;
/// Log lines read back at start to find a wake run's reply.
const RECONCILE_LINES: usize = 400;

/// The line that wakes a bot to answer the person's owed message.
pub const OWED_REPLY_WAKE: &str = "[GOAT] The person's message in this conversation still needs your reply: the work it ran with was internal and nothing of it reached them. Answer the person now with your final message.";

/// The sinks set on inputs not yet run and on runs in flight, and the runs that answer owed
/// replies. In memory: a run does not outlive its process.
#[derive(Debug, Default)]
pub(super) struct Sinks {
    inputs: HashMap<InputId, ReplySink>,
    order: VecDeque<InputId>,
    runs: HashMap<RunId, ReplySink>,
    /// Runs that carry an owed-reply wake, with the thread they answer on.
    wake_runs: HashMap<RunId, ThreadId>,
}

/// The obligations, read from disk on first use.
#[derive(Debug, Default)]
pub(super) struct Obligations {
    loaded: bool,
    /// The last write failed: the next use writes again.
    dirty: bool,
    book: ReplyObligations,
}

/// What a run's lines did for the person ([super::run_lines]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reply {
    /// A result is written.
    Sent,
    /// No result.
    None,
    /// A result is being written again after a failed write ([late_reply] settles it).
    Pending,
}

fn guards(host: &Host) -> std::sync::MutexGuard<'_, Guards> {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Mark an input before it is sent to a bot thread: the run that carries it gets the origin's
/// sink (the narrowest of all its inputs').
pub fn mark_input(host: &Host, input: &InputId, origin: ExecutionOrigin) {
    let sink = origin.reply_sink();
    if sink == ReplySink::UserChat {
        return;
    }
    let mut g = guards(host);
    let s = &mut g.sinks;
    match s.inputs.get_mut(input) {
        Some(cur) => *cur = cur.narrowest(sink),
        None => {
            s.inputs.insert(input.clone(), sink);
            s.order.push_back(input.clone());
        }
    }
    while s.inputs.len() > MARKS_MAX {
        let Some(old) = s.order.pop_front() else {
            break;
        };
        if s.inputs.remove(&old).is_some() {
            tracing::warn!(target: "goat2_host_core::bot::guards", input = %old, "reply sink mark of an input that never ran dropped");
        }
    }
}

/// Mark a run that already started.
pub fn mark_run(host: &Host, run: &RunId, origin: ExecutionOrigin) {
    let sink = origin.reply_sink();
    let mut g = guards(host);
    let entry = g.sinks.runs.entry(run.clone()).or_insert(sink);
    *entry = entry.narrowest(sink);
}

pub(super) fn sink_in(g: &Guards, run: &RunId) -> ReplySink {
    g.sinks
        .runs
        .get(run)
        .copied()
        .unwrap_or(ReplySink::UserChat)
}

/// The sink of `run` (the person's chat unless something narrower was set).
pub fn run_sink(host: &Host, run: &RunId) -> ReplySink {
    sink_in(&guards(host), run)
}

/// Whether what `run` writes may reach `target`.
pub fn may_deliver(host: &Host, run: &RunId, target: DeliveryTarget) -> bool {
    run_sink(host, run).allows(target)
}

/// The inputs a run carries (start or steer): marked ones narrow its sink, and an owed-reply
/// wake makes it the run that answers.
pub(super) fn bind_marks(g: &mut Guards, run: &RunId, inputs: &[InputId]) {
    let mut sink: Option<ReplySink> = None;
    for id in inputs {
        if let Some(s) = g.sinks.inputs.remove(id) {
            sink = Some(sink.map_or(s, |cur| cur.narrowest(s)));
        }
    }
    if let Some(s) = sink {
        let entry = g.sinks.runs.entry(run.clone()).or_insert(s);
        *entry = entry.narrowest(s);
    }
    let woken = g
        .obligations
        .book
        .open
        .iter()
        .find(|o| o.wake_input.as_ref().is_some_and(|w| inputs.contains(w)))
        .map(|o| o.thread_id.clone());
    if let Some(thread) = woken {
        g.sinks.wake_runs.insert(run.clone(), thread);
    }
}

fn path(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join(OBLIGATIONS_FILE)
}

/// The obligations (loaded on first use; a write that failed is tried again).
fn obligations<'a>(host: &Host, g: &'a mut Guards) -> &'a mut Obligations {
    let o = &mut g.obligations;
    if !o.loaded {
        o.loaded = true;
        match ReplyObligations::load(&path(host)) {
            Ok(book) => o.book = book,
            Err(err) => {
                tracing::error!(target: "goat2_host_core::bot::guards", %err, "bot reply obligations unreadable, kept aside as .bad");
                let file = path(host);
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
            }
        }
    }
    if o.dirty {
        save(host, o);
    }
    o
}

fn save(host: &Host, o: &mut Obligations) {
    match o.book.save(&path(host)) {
        Ok(()) => o.dirty = false,
        Err(err) => {
            o.dirty = true;
            tracing::error!(target: "goat2_host_core::bot::guards", %err, "bot reply obligations not written; tried again on next use");
        }
    }
}

/// Whether a worker of a bot thread is still at work (its report comes back by itself).
fn at_work(host: &Host, id: &ThreadId) -> bool {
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
}

/// Worker threads of `thread` still at work.
fn workers_at_work(host: &Host, thread: &ThreadId) -> BTreeSet<ThreadId> {
    let Some(fold) = host.store().fold(thread) else {
        return BTreeSet::new();
    };
    fold.running_child_ids
        .iter()
        .filter(|id| at_work(host, id))
        .cloned()
        .collect()
}

/// Hook (run end, before any line): when `run` was internal its answer is withheld and the
/// person's messages it carried become obligations. Returns whether it was internal.
pub(super) fn finish_internal(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let owed: Vec<(InputId, ReceiptLang)> = {
        let mut g = guards(host);
        if g.sinks.runs.remove(run) != Some(ReplySink::InternalBoard) {
            return false;
        }
        g.sinks.wake_runs.remove(run);
        let state = g.runs.remove(run).unwrap_or_default();
        let owed = state
            .inputs
            .iter()
            .filter(|i| !state.answered.contains(i))
            .map(|i| {
                let lang = g.pending.get(i).map(|p| p.lang).unwrap_or_default();
                (i.clone(), lang)
            })
            .collect();
        g.pending.retain(|_, p| p.run.as_ref() != Some(run));
        g.scheduled_runs.remove(run);
        owed
    };
    if owed.is_empty() {
        return true;
    }
    let waiting = workers_at_work(host, thread);
    let now = chrono::Utc::now().timestamp_millis();
    {
        let mut g = guards(host);
        let o = obligations(host, &mut g);
        if o.book.open.len() + owed.len() > OPEN_MAX {
            tracing::error!(target: "goat2_host_core::bot::guards", %thread, "too many owed bot replies; the oldest are dropped");
        }
        let mut opened = false;
        for (input, lang) in &owed {
            opened |= o.book.open(thread, input, lang.tag(), waiting.clone(), now);
        }
        if opened {
            save(host, o);
        }
    }
    tracing::info!(target: "goat2_host_core::bot::guards", %thread, %run, owed = owed.len(), "internal bot run: its answer is withheld, the person's reply is owed");
    // A worker that reported between the read above and the obligation is released now (its own
    // report found no obligation to release).
    for worker in waiting.iter().filter(|w| !at_work(host, w)) {
        work_finished(host, worker);
    }
    let due = guards(host).obligations.book.has_due(thread);
    if due {
        wake(host, thread);
    }
    true
}

/// Settle `thread`'s due obligations: their reply reached the person.
fn settle(host: &Host, thread: &ThreadId) {
    let mut g = guards(host);
    let o = obligations(host, &mut g);
    if !o.book.deliver(thread).is_empty() {
        save(host, o);
    }
}

/// Hook (after a run's lines): the run that carries an owed-reply wake settles its thread's due
/// obligations once its reply is written. When it wrote none, ended complete and no work is
/// left, the fixed no-reply line answers them. Any other run changes nothing here.
pub(super) fn after_run(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    reply: Reply,
) {
    let (woken, lang) = {
        let mut g = guards(host);
        g.sinks.runs.remove(run);
        let woken = g.sinks.wake_runs.remove(run);
        if woken.is_some() && reply == Reply::Pending {
            g.sinks.wake_runs.insert(run.clone(), thread.clone());
        }
        let lang = g
            .obligations
            .book
            .owed(thread)
            .into_iter()
            .find(|o| o.is_due())
            .map(|o| ReceiptLang::from_tag(&o.lang));
        (woken, lang)
    };
    if woken.as_ref() != Some(thread) {
        return;
    }
    match reply {
        Reply::Sent => settle(host, thread),
        Reply::Pending => {}
        Reply::None => {
            let Some(lang) = lang else {
                return;
            };
            if !matches!(outcome, RunOutcome::Completed)
                || !workers_at_work(host, thread).is_empty()
            {
                return;
            }
            let event = LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: Some(run.clone()),
                kind: NotifyKind::Result,
                text: lang.session_no_reply().to_owned(),
                source: Some(NotificationSource::Fixed),
            });
            match host.append(thread, vec![event]) {
                Ok(_) => settle(host, thread),
                Err(err) => {
                    tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "owed bot reply line not written; it stays owed")
                }
            }
        }
    }
}

/// A wake run's result that failed to write at first is written now ([Reply::Pending]).
pub(super) fn late_reply(host: &Host, thread: &ThreadId, run: &RunId) {
    let woken = guards(host).sinks.wake_runs.remove(run);
    if woken.as_ref() == Some(thread) {
        settle(host, thread);
    }
}

/// Hook (lines appended to a thread): the bot's own owed-reply wake is recorded on the
/// obligations it answers, so only the run that carries it settles them.
pub(super) fn observe_inputs(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
    for line in lines {
        let LogEvent::InputAccepted(input) = &line.event else {
            continue;
        };
        if input.from != InputSource::System || input.text != OWED_REPLY_WAKE {
            continue;
        }
        let mut g = guards(host);
        let o = obligations(host, &mut g);
        if o.book.woken(thread, &input.input_id) {
            save(host, o);
        }
    }
}

/// Hook (a worker's report reached its bot): obligations waiting on it may be due now.
pub fn work_finished(host: &Host, work: &ThreadId) {
    let due = {
        let mut g = guards(host);
        let o = obligations(host, &mut g);
        let (changed, due) = o.book.work_finished(work);
        if changed {
            save(host, o);
        }
        due
    };
    for thread in due {
        wake(host, &thread);
    }
}

/// The person's replies still owed on `thread`.
pub fn owed(host: &Host, thread: &ThreadId) -> usize {
    let mut g = guards(host);
    obligations(host, &mut g).book.owed(thread).len()
}

/// Whether the log of `thread` already holds a result of the run that carried `wake` (written
/// before the host could record it).
fn replied_in_log(host: &Host, thread: &ThreadId, wake: &InputId) -> bool {
    let store = host.store();
    let Some(last) = store.last_seq(thread) else {
        return false;
    };
    let Ok((lines, _)) = store.read_page(thread, last + 1, RECONCILE_LINES) else {
        return false;
    };
    let mut runs: Vec<RunId> = Vec::new();
    for line in &lines {
        match &line.event {
            LogEvent::RunStarted(s) if s.input_ids.contains(wake) => runs.push(s.run_id.clone()),
            LogEvent::UserNotified(n)
                if n.kind == NotifyKind::Result
                    && n.run_id.as_ref().is_some_and(|r| runs.contains(r)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Host start: workers that reported while the host was down release their obligations; a due
/// obligation whose wake already got its reply is settled; every other due one wakes the bot.
pub(super) fn start(host: &Host) {
    let waiting = {
        let mut g = guards(host);
        obligations(host, &mut g).book.waiting_workers()
    };
    for worker in waiting.iter().filter(|w| !at_work(host, w)) {
        work_finished(host, worker);
    }
    let due: Vec<(ThreadId, Option<InputId>)> = {
        let mut g = guards(host);
        let o = obligations(host, &mut g);
        o.book
            .due_threads()
            .into_iter()
            .map(|t| {
                let wake = o
                    .book
                    .owed(&t)
                    .into_iter()
                    .find(|ob| ob.is_due())
                    .and_then(|ob| ob.wake_input.clone());
                (t, wake)
            })
            .collect()
    };
    for (thread, wake_input) in due {
        if wake_input.is_some_and(|w| replied_in_log(host, &thread, &w)) {
            settle(host, &thread);
        } else {
            wake(host, &thread);
        }
    }
}

/// Wake the bot's thread to answer its due obligations, with a key of its own per wake.
fn wake(host: &Host, thread: &ThreadId) {
    let key = {
        let mut g = guards(host);
        let o = obligations(host, &mut g);
        let Some((input, n)) = o.book.next_wake(thread) else {
            return;
        };
        save(host, o);
        format!("reply-owed:{thread}:{input}:{n}")
    };
    if crate::bot::registry::bot_of_thread(host, thread).is_none_or(|b| b.archived_at.is_some()) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (h, thread) = (host.clone(), thread.clone());
    let task = runtime.spawn(async move {
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: OWED_REPLY_WAKE.to_owned(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: None,
            client_request_id: key,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        if let Err(err) = crate::core::commands::ask(&h, &thread, |tx| Msg::Input(input, tx)).await
        {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, err = %err.message, "owed bot reply wake not sent; the next start sends it again");
        }
    });
    host.track(&task);
}

#[cfg(test)]
#[path = "reply_sink_tests.rs"]
mod tests;
