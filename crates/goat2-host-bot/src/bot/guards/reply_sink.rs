//! Reply-sink isolation for bot executions ([goat2_host_ports::bot::reply_sink]).
//!
//! An execution marked internal (board or bot-to-bot work: [ExecutionOrigin::InternalBoard], set
//! on the input that starts or joins it with [mark_input], or on the run with [mark_run]) never
//! delivers to the person: `goat_send_to_user` is refused ([super::may_send]), its final answer
//! is withheld ([finish_internal]) so neither the chat nor a connected channel mirroring it
//! receives a line, and it cannot change the person's memory ([may_deliver] with
//! [DeliveryTarget::PersonalMemory]). The sink is the boundary; no text the model writes (a
//! "no reply" marker or anything else) decides it.
//!
//! A person's message that ran inside such an execution still needs its reply: it becomes a
//! durable obligation (`<dataDir>/bot-reply-obligations.json`) that waits for the workers the
//! thread still runs, then wakes the bot to answer. The next reply that reaches the person on
//! that thread settles it exactly once ([after_run]); a run that ends with nothing to say while
//! the obligation is due and no work is left gets the fixed no-reply line, so the message is
//! never left without an answer. A restart wakes the bot again for every due obligation.

use std::collections::{BTreeSet, HashMap};

use goat2_contracts::{
    InputId, LogEvent, NotificationSource, NotifyKind, RunId, RunOutcome, ThreadId, UserNotified,
};
pub use goat2_host_ports::bot::reply_sink::{
    DeliveryTarget, ExecutionOrigin, OBLIGATIONS_FILE, ReplyObligations, ReplySink,
};

use super::super::receipt_lang::ReceiptLang;
use super::Guards;
use crate::bot::HostBots as _;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// Marks kept at most per kind; the oldest go first (a mark is consumed when its run starts).
const MARKS_MAX: usize = 4096;

/// The sinks set on inputs not yet run and on runs in flight. In memory: a run does not outlive
/// its process.
#[derive(Debug, Default)]
pub(super) struct Sinks {
    inputs: HashMap<InputId, ReplySink>,
    runs: HashMap<RunId, ReplySink>,
}

/// The obligations, read from disk on first use.
#[derive(Debug, Default)]
pub(super) struct Obligations {
    loaded: bool,
    book: ReplyObligations,
}

fn guards(host: &Host) -> std::sync::MutexGuard<'_, Guards> {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn bound<K: std::hash::Hash + Eq + Clone, V>(map: &mut HashMap<K, V>) {
    if map.len() > MARKS_MAX
        && let Some(k) = map.keys().next().cloned()
    {
        map.remove(&k);
    }
}

/// Mark an input before it is sent to a bot thread: the run that carries it gets the origin's
/// sink (the narrowest of all its inputs').
pub fn mark_input(host: &Host, input: &InputId, origin: ExecutionOrigin) {
    let mut g = guards(host);
    let sink = origin.reply_sink();
    let entry = g.sinks.inputs.entry(input.clone()).or_insert(sink);
    *entry = entry.narrowest(sink);
    bound(&mut g.sinks.inputs);
}

/// Mark a run that already started.
pub fn mark_run(host: &Host, run: &RunId, origin: ExecutionOrigin) {
    let mut g = guards(host);
    let sink = origin.reply_sink();
    let entry = g.sinks.runs.entry(run.clone()).or_insert(sink);
    *entry = entry.narrowest(sink);
    bound(&mut g.sinks.runs);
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

/// The inputs a run carries (start or steer): marked ones narrow its sink.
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
        bound(&mut g.sinks.runs);
    }
}

fn path(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join(OBLIGATIONS_FILE)
}

fn book_mut<'a>(host: &Host, g: &'a mut Guards) -> &'a mut ReplyObligations {
    if !g.obligations.loaded {
        g.obligations.loaded = true;
        match ReplyObligations::load(&path(host)) {
            Ok(book) => g.obligations.book = book,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::guards", %err, "bot reply obligations unreadable, starting empty");
                let file = path(host);
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
            }
        }
    }
    &mut g.obligations.book
}

fn save(host: &Host, book: &ReplyObligations) {
    if let Err(err) = book.save(&path(host)) {
        tracing::warn!(target: "goat2_host_core::bot::guards", %err, "bot reply obligations not written");
    }
}

/// Worker threads of `thread` still at work (their reports come back by themselves).
fn workers_at_work(host: &Host, thread: &ThreadId) -> BTreeSet<ThreadId> {
    let Some(fold) = host.store().fold(thread) else {
        return BTreeSet::new();
    };
    fold.running_child_ids
        .iter()
        .filter(|id| {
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
        })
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
        let state = g.runs.remove(run).unwrap_or_default();
        let owed = state
            .inputs
            .iter()
            .filter(|i| !state.answered.contains(i))
            .map(|i| {
                (
                    i.clone(),
                    g.pending.get(i).map(|p| p.lang).unwrap_or_default(),
                )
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
    let due = {
        let mut g = guards(host);
        let book = book_mut(host, &mut g);
        let mut opened = false;
        for (input, lang) in &owed {
            opened |= book.open(thread, input, lang.tag(), waiting.clone(), now);
        }
        if opened {
            save(host, book);
        }
        book.has_due(thread)
    };
    tracing::info!(target: "goat2_host_core::bot::guards", %thread, %run, owed = owed.len(), "internal bot run: its answer is withheld, the person's reply is owed");
    if due {
        wake(host, thread);
    }
    true
}

/// Hook (after a run's lines): a reply that reached the person settles the thread's due
/// obligations, once. A completed run that wrote none while one is due and no work is left
/// sends the fixed no-reply line for it.
pub(super) fn after_run(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    replied: bool,
) {
    let lang = {
        let mut g = guards(host);
        g.sinks.runs.remove(run);
        let book = book_mut(host, &mut g);
        if !book.has_due(thread) {
            return;
        }
        if replied {
            let done = book.deliver(thread);
            if !done.is_empty() {
                save(host, book);
            }
            return;
        }
        book.owed(thread)
            .into_iter()
            .find(|o| o.is_due())
            .map(|o| ReceiptLang::from_tag(&o.lang))
            .unwrap_or_default()
    };
    if !matches!(outcome, RunOutcome::Completed) || !workers_at_work(host, thread).is_empty() {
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
        Ok(_) => {
            let mut g = guards(host);
            let book = book_mut(host, &mut g);
            book.deliver(thread);
            save(host, book);
        }
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "owed bot reply line not written; it stays owed")
        }
    }
}

/// Hook (a worker's report reached its bot): obligations waiting on it may be due now.
pub fn work_finished(host: &Host, work: &ThreadId) {
    let due = {
        let mut g = guards(host);
        let book = book_mut(host, &mut g);
        let due = book.work_finished(work);
        if !due.is_empty() {
            save(host, book);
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
    book_mut(host, &mut g).owed(thread).len()
}

/// Host start: every obligation due survives the restart and wakes its bot again.
pub(super) fn start(host: &Host) {
    let due = {
        let mut g = guards(host);
        book_mut(host, &mut g).due_threads()
    };
    for thread in due {
        wake(host, &thread);
    }
}

/// The line that wakes a bot to answer the person's owed message.
pub const OWED_REPLY_WAKE: &str = "[GOAT] The person's message in this conversation still needs your reply: the work it ran with was internal and nothing of it reached them. Answer the person now with your final message.";

/// Wake the bot's thread to answer (keyed, so a repeated wake for the same obligation is one
/// input).
fn wake(host: &Host, thread: &ThreadId) {
    let key = {
        let mut g = guards(host);
        let book = book_mut(host, &mut g);
        match book.owed(thread).into_iter().find(|o| o.is_due()) {
            Some(o) => format!("reply-owed:{thread}:{}", o.input_id),
            None => return,
        }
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
            from: goat2_contracts::InputSource::System,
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
        if let Err(err) = crate::core::commands::ask(&h, &thread, |tx| Msg::Input(input, tx)).await {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, err = %err.message, "owed bot reply wake not sent");
        }
    });
    host.track(&task);
}

/// Hook (lines appended to a thread): a message another bot's thread sent to this bot's thread
/// is bot-to-bot work, so the run that takes it is internal ([ExecutionOrigin::InternalBoard]):
/// its answer goes back to the sending bot through the thread, never to this bot's person, its
/// channels or memory. Messages between two threads of the same bot, and a parent's or child's
/// messages, are not marked.
pub(super) fn observe_inputs(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
    for line in lines {
        let LogEvent::InputAccepted(input) = &line.event else {
            continue;
        };
        let Some(sender) = input.sender_thread_id.as_ref().filter(|s| *s != thread) else {
            continue;
        };
        if from_another_bot(host, thread, sender) {
            mark_input(host, &input.input_id, ExecutionOrigin::InternalBoard);
        }
    }
}

/// Whether `sender` is a thread of a bot other than the one `thread` belongs to.
fn from_another_bot(host: &Host, thread: &ThreadId, sender: &ThreadId) -> bool {
    let to = crate::bot::registry::bot_of_thread(host, thread);
    let Some(to) = to else {
        return false;
    };
    crate::bot::registry::bot_of_thread(host, sender).is_some_and(|from| from.bot_id != to.bot_id)
}

#[cfg(test)]
#[path = "reply_sink_tests.rs"]
mod tests;
