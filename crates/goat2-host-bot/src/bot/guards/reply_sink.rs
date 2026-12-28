//! Reply-sink isolation for bot executions ([goat2_host_ports::bot::reply_sink]).
//!
//! An execution marked internal (board or bot-to-bot work: [ExecutionOrigin::InternalBoard], set
//! on the input that starts or joins it with [mark_input] before it is sent, or on the run with
//! [mark_run]) never delivers to the person: `goat_send_to_user` is refused ([super::may_send]),
//! its final answer is withheld ([finish_internal]) so neither the chat nor a connected channel
//! mirroring it receives a line, and it cannot change the person's notes ([may_deliver] with
//! [DeliveryTarget::PersonalMemory]). The sink is the boundary; no text the model writes (a
//! "no reply" marker or anything else) decides it. Whoever marks the work reads its answer from
//! the thread itself. Input marks are stored (`<dataDir>/bot-reply-sinks.json`) before the input
//! may be sent, so a queued internal input stays internal across a restart; a mark that cannot be
//! stored is refused and the input must not be sent.
//!
//! A person's message that ran inside such an execution still needs its reply: it becomes a
//! durable obligation (`<dataDir>/bot-reply-obligations.json`). When it cannot be stored, the
//! person gets the fixed no-reply line at once instead. It waits for the workers the thread still
//! runs; then one wake at a time per thread ([OWED_REPLY_WAKE]) asks the bot to answer, and only
//! the run that carries that wake settles the obligations bound to it ([after_run]), once its
//! reply is written. A wake run without a reply releases them (to wait for the work left, or for
//! another wake); after [MAX_WAKES] wakes, or when a completed wake run left no work, the host
//! answers with the fixed no-reply line, so the message is never left without an answer. At start
//! the host reconciles: workers that reported while it was down release their obligations, a wake
//! run whose reply is already in the log (read from the seq the run took the wake at) settles its
//! obligations, lost wakes are released, and due ones are woken again.

use std::collections::{BTreeSet, HashMap};

use goat2_contracts::{
    InputId, InputSource, LogEvent, NotificationSource, NotifyKind, RunId, RunOutcome, ThreadId,
    UserNotified,
};
pub use goat2_host_ports::bot::reply_sink::{
    DeliveryTarget, ExecutionOrigin, InputMarks, MARKS_FILE, MAX_WAKES, OBLIGATIONS_FILE, OPEN_MAX,
    ReplyObligations, ReplySink,
};

use super::super::receipt_lang::ReceiptLang;
use super::Guards;
use crate::bot::HostBots as _;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// The line that wakes a bot to answer the person's owed message.
pub const OWED_REPLY_WAKE: &str = "[GOAT] The person's message in this conversation still needs your reply: the work it ran with was internal and nothing of it reached them. Answer the person now with your final message.";

/// The sinks of runs in flight and the runs that answer owed replies. In memory: a run does not
/// outlive its process.
#[derive(Debug, Default)]
pub(super) struct Sinks {
    runs: HashMap<RunId, ReplySink>,
    /// Runs that carry an owed-reply wake, with the thread they answer on.
    wake_runs: HashMap<RunId, ThreadId>,
}

/// A stored book, read from disk on first use; a write that failed is tried again on next use.
#[derive(Debug, Default)]
pub(super) struct Stored<T> {
    loaded: bool,
    dirty: bool,
    pub(super) book: T,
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

pub(super) trait Book: Default {
    fn load(path: &std::path::Path) -> std::io::Result<Self>;
    fn save(&self, path: &std::path::Path) -> std::io::Result<()>;
}

impl Book for ReplyObligations {
    fn load(path: &std::path::Path) -> std::io::Result<Self> {
        ReplyObligations::load(path)
    }
    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        ReplyObligations::save(self, path)
    }
}

impl Book for InputMarks {
    fn load(path: &std::path::Path) -> std::io::Result<Self> {
        InputMarks::load(path)
    }
    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        InputMarks::save(self, path)
    }
}

impl<T: Book> Stored<T> {
    pub(super) fn get(&mut self, path: std::path::PathBuf) -> &mut Self {
        if !self.loaded {
            self.loaded = true;
            match T::load(&path) {
                Ok(book) => self.book = book,
                Err(err) => {
                    tracing::error!(target: "goat2_host_core::bot::guards", %err, file = %path.display(), "bot reply state unreadable, kept aside as .bad");
                    let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                }
            }
        }
        if self.dirty {
            self.write(&path);
        }
        self
    }

    /// Write the book; returns whether it is on disk.
    pub(super) fn write(&mut self, path: &std::path::Path) -> bool {
        match self.book.save(path) {
            Ok(()) => {
                self.dirty = false;
                true
            }
            Err(err) => {
                self.dirty = true;
                tracing::error!(target: "goat2_host_core::bot::guards", %err, file = %path.display(), "bot reply state not written; tried again on next use");
                false
            }
        }
    }
}

fn obligations_path(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join(OBLIGATIONS_FILE)
}

fn marks_path(host: &Host) -> std::path::PathBuf {
    host.options().data_dir.join(MARKS_FILE)
}

/// Run `f` on the obligations and write them when it says they changed; returns its value and
/// whether the change is on disk.
fn with_obligations<T>(
    host: &Host,
    f: impl FnOnce(&mut ReplyObligations) -> (bool, T),
) -> (T, bool) {
    let path = obligations_path(host);
    let mut g = guards(host);
    let o = g.obligations.get(path.clone());
    let (changed, out) = f(&mut o.book);
    let stored = !changed || o.write(&path);
    (out, stored)
}

/// Mark an input before it is sent to a bot thread: the run that carries it gets the origin's
/// sink (the narrowest of all its inputs'). Err: the mark could not be stored, and the input
/// must not be sent (it would run with the person's sink).
pub fn mark_input(host: &Host, input: &InputId, origin: ExecutionOrigin) -> Result<(), String> {
    let sink = origin.reply_sink();
    if sink == ReplySink::UserChat {
        return Ok(());
    }
    let path = marks_path(host);
    let now = chrono::Utc::now().timestamp_millis();
    let mut g = guards(host);
    let m = g.marks.get(path.clone());
    m.book
        .mark(input, sink, now)
        .map_err(|_| "too many internal inputs wait to run; nothing was marked".to_owned())?;
    if m.write(&path) {
        Ok(())
    } else {
        m.book.take(std::slice::from_ref(input));
        m.dirty = false;
        Err("the reply sink mark could not be stored; send nothing".to_owned())
    }
}

/// Mark a run that already started.
pub fn mark_run(host: &Host, run: &RunId, origin: ExecutionOrigin) {
    let sink = origin.reply_sink();
    let mut g = guards(host);
    let entry = g.sinks.runs.entry(run.clone()).or_insert(sink);
    *entry = entry.narrowest(sink);
}

/// Prefix of a mark kept under a send's idempotency key until the input it makes is accepted
/// ([mark_request]); never a real input id (those start `in_`).
const REQUEST_MARK: &str = "request\u{1f}";

fn request_mark_id(thread: &ThreadId, client_request_id: &str) -> InputId {
    InputId::new(format!("{REQUEST_MARK}{thread}\u{1f}{client_request_id}"))
}

/// [mark_input] for an input not made yet: the input `client_request_id` makes on `thread` gets
/// the origin's sink the moment the thread accepts it (before any run can take it). Err: nothing
/// was stored, and the input must not be sent.
pub fn mark_request(
    host: &Host,
    thread: &ThreadId,
    client_request_id: &str,
    origin: ExecutionOrigin,
) -> Result<(), String> {
    mark_input(host, &request_mark_id(thread, client_request_id), origin)
}

/// The send [mark_request] was for did not happen: its mark goes.
pub fn unmark_request(host: &Host, thread: &ThreadId, client_request_id: &str) {
    let path = marks_path(host);
    let mut g = guards(host);
    let m = g.marks.get(path.clone());
    if m.book
        .take(&[request_mark_id(thread, client_request_id)])
        .is_some()
    {
        m.write(&path);
    }
}

/// Move request marks onto the inputs `thread` accepted for them. Returns whether a mark moved.
fn resolve_requests<'a>(
    host: &Host,
    thread: &ThreadId,
    accepted: impl Iterator<Item = (&'a str, &'a InputId)>,
) -> bool {
    let path = marks_path(host);
    let now = chrono::Utc::now().timestamp_millis();
    let mut g = guards(host);
    let m = g.marks.get(path.clone());
    if !m
        .book
        .marks
        .iter()
        .any(|k| k.input_id.as_str().starts_with(REQUEST_MARK))
    {
        return false;
    }
    let mut moved = false;
    for (key, input) in accepted {
        if let Some(sink) = m.book.take(&[request_mark_id(thread, key)]) {
            // Room was taken by the request mark itself: this cannot be refused.
            let _ = m.book.mark(input, sink, now);
            moved = true;
        }
    }
    if moved {
        m.write(&path);
    }
    moved
}

/// Host start: a request mark whose input was accepted just before the host stopped moves onto
/// that input now (read from the thread's log; only threads with such a mark are read).
fn resolve_requests_at_start(host: &Host) {
    let threads: BTreeSet<ThreadId> = {
        let path = marks_path(host);
        let mut g = guards(host);
        let m = g.marks.get(path);
        m.book
            .marks
            .iter()
            .filter_map(|k| k.input_id.as_str().strip_prefix(REQUEST_MARK))
            .filter_map(|rest| rest.split_once('\u{1f}'))
            .map(|(thread, _)| ThreadId::new(thread))
            .collect()
    };
    for thread in threads {
        let Ok(lines) = host.store().read_after(&thread, 0) else {
            continue;
        };
        let accepted = lines.iter().filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i) => Some((i.client_request_id.as_str(), &i.input_id)),
            _ => None,
        });
        resolve_requests(host, &thread, accepted);
    }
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

/// Hook (a run took inputs: its start or an accepted steer): marked inputs narrow its sink, and
/// an owed-reply wake makes it the run that answers (stored with the log seq it took it at).
pub(super) fn bind_marks(host: &Host, run: &RunId, inputs: &[InputId]) {
    let wake_thread = {
        let path = marks_path(host);
        let mut g = guards(host);
        let m = g.marks.get(path.clone());
        if let Some(sink) = m.book.take(inputs) {
            m.write(&path);
            let entry = g.sinks.runs.entry(run.clone()).or_insert(sink);
            *entry = entry.narrowest(sink);
        }
        let o = g.obligations.get(obligations_path(host));
        o.book
            .open
            .iter()
            .find(|o| o.wake_input.as_ref().is_some_and(|w| inputs.contains(w)))
            .map(|o| {
                (
                    o.thread_id.clone(),
                    o.wake_input.clone().unwrap_or_else(|| inputs[0].clone()),
                )
            })
    };
    let Some((thread, wake)) = wake_thread else {
        return;
    };
    // Read outside the guards' lock.
    let seq = host.store().last_seq(&thread).unwrap_or(0);
    with_obligations(host, |b| (b.bound_run(&wake, run, seq).is_some(), ()));
    guards(host).sinks.wake_runs.insert(run.clone(), thread);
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

/// Write a fixed line on `thread` (for `run`, when one answers): the host's no-reply line, or why
/// GOAT's permissions stopped the run (`stop`, taken once its line is written).
fn write_fixed(
    host: &Host,
    thread: &ThreadId,
    run: Option<&RunId>,
    lang: ReceiptLang,
    stop: &mut Option<super::PolicyStop>,
) -> bool {
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: run.cloned(),
        kind: NotifyKind::Result,
        text: stop.as_ref().map_or_else(
            || lang.session_no_reply().to_owned(),
            |stop| stop.text(lang),
        ),
        source: Some(NotificationSource::Fixed),
    });
    match host.append(thread, vec![event]) {
        Ok(_) => {
            *stop = None;
            true
        }
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "owed bot reply line not written; it stays owed");
            false
        }
    }
}

fn lang_of(book: &ReplyObligations, thread: &ThreadId) -> ReceiptLang {
    book.owed(thread)
        .first()
        .map(|o| ReceiptLang::from_tag(&o.lang))
        .unwrap_or_default()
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
    // Still under the actor fence. No scheduler fallback may publish an
    // internal answer after this run's sink has been removed.
    host.scheduled_tasks().withhold_bot_result(thread, run);
    if owed.is_empty() {
        return true;
    }
    let waiting = workers_at_work(host, thread);
    let now = chrono::Utc::now().timestamp_millis();
    let (full, stored) = with_obligations(host, |b| {
        let full = b.open.len() + owed.len() > OPEN_MAX;
        let mut opened = false;
        for (input, lang) in &owed {
            opened |= b.open(thread, input, lang.tag(), waiting.clone(), now);
        }
        (opened, full)
    });
    if full {
        tracing::error!(target: "goat2_host_core::bot::guards", %thread, "too many owed bot replies; the oldest are dropped");
    }
    if !stored {
        // Not durable: the person is answered now with the fixed line instead of an obligation a
        // crash could lose.
        let inputs: Vec<InputId> = owed.iter().map(|(i, _)| i.clone()).collect();
        let lang = owed.first().map(|(_, l)| *l).unwrap_or_default();
        if write_fixed(host, thread, None, lang, &mut None) {
            with_obligations(host, |b| (b.settle_inputs(&inputs) > 0, ()));
        }
        return true;
    }
    tracing::info!(target: "goat2_host_core::bot::guards", %thread, %run, owed = owed.len(), "internal bot run: its answer is withheld, the person's reply is owed");
    // A worker that reported between the read above and the obligation is released now (its own
    // report found no obligation to release).
    for worker in waiting.iter().filter(|w| !at_work(host, w)) {
        release_worker(host, worker);
    }
    try_wake(host, thread);
    true
}

/// Hook (after a run's lines): the run that carries an owed-reply wake settles the obligations
/// bound to it once its reply is written. Without a reply they are released: answered with the
/// fixed line when the run completed and no work is left, else left to wait for that work or
/// another wake. Any other run changes nothing here.
pub(super) fn after_run(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    reply: Reply,
    stop: &mut Option<super::PolicyStop>,
) {
    let woken = {
        let mut g = guards(host);
        g.sinks.runs.remove(run);
        let woken = g.sinks.wake_runs.remove(run);
        if woken.is_some() && reply == Reply::Pending {
            g.sinks.wake_runs.insert(run.clone(), thread.clone());
        }
        woken
    };
    if woken.as_ref() != Some(thread) {
        return;
    }
    match reply {
        Reply::Pending => {}
        Reply::Sent => {
            with_obligations(host, |b| (!b.deliver_run(run).is_empty(), ()));
            try_wake(host, thread);
        }
        Reply::None => {
            let waiting = workers_at_work(host, thread);
            let lang = with_obligations(host, |b| (false, lang_of(b, thread))).0;
            if matches!(outcome, RunOutcome::Completed)
                && waiting.is_empty()
                && write_fixed(host, thread, Some(run), lang, stop)
            {
                with_obligations(host, |b| (!b.deliver_run(run).is_empty(), ()));
            } else {
                with_obligations(host, |b| (!b.release_run(run, &waiting).is_empty(), ()));
            }
            try_wake(host, thread);
        }
    }
}

/// A wake run's result that failed to write at first is written now ([Reply::Pending]).
pub(super) fn late_reply(host: &Host, thread: &ThreadId, run: &RunId) {
    let woken = guards(host).sinks.wake_runs.remove(run);
    if woken.as_ref() == Some(thread) {
        with_obligations(host, |b| (!b.deliver_run(run).is_empty(), ()));
        try_wake(host, thread);
    }
}

/// Hook (lines appended to a thread): the bot's own owed-reply wake is recorded on the
/// obligations its pending wake is for, and a request mark moves onto the input it was for.
pub(super) fn observe_inputs(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
    // An agent's send is the only kind a request mark is made for.
    let agent_inputs = lines.iter().filter_map(|l| match &l.event {
        LogEvent::InputAccepted(i) if i.created_by == Some(goat2_contracts::Actor::Agent) => {
            Some((i.client_request_id.as_str(), &i.input_id))
        }
        _ => None,
    });
    if agent_inputs.clone().next().is_some() {
        resolve_requests(host, thread, agent_inputs);
    }
    for line in lines {
        let LogEvent::InputAccepted(input) = &line.event else {
            continue;
        };
        if input.from != InputSource::System || input.text != OWED_REPLY_WAKE {
            continue;
        }
        with_obligations(host, |b| (b.woken(thread, &input.input_id), ()));
    }
}

/// A worker finished: obligations waiting on it stop waiting. Returns the threads now due.
fn release_worker(host: &Host, work: &ThreadId) -> Vec<ThreadId> {
    with_obligations(host, |b| b.work_finished(work)).0
}

/// Hook (a worker's report reached its bot): obligations waiting on it may be due now.
pub fn work_finished(host: &Host, work: &ThreadId) {
    for thread in release_worker(host, work) {
        try_wake(host, &thread);
    }
}

/// The person's replies still owed on `thread`.
pub fn owed(host: &Host, thread: &ThreadId) -> usize {
    with_obligations(host, |b| (false, b.owed(thread).len())).0
}

/// Whether `thread`'s log after `after_seq` holds a result of `run`.
pub(super) fn result_in_log(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    after_seq: u64,
) -> goat2_host_core::store::StoreResult<bool> {
    host.store().read_after(thread, after_seq).map(|lines| {
        lines.iter().any(|l| {
            matches!(&l.event, LogEvent::UserNotified(n)
                    if n.kind == NotifyKind::Result && n.run_id.as_ref() == Some(run) && super::visible_bot_reply(&n.text).is_some())
        })
    })
}

/// Host start: reconcile every obligation with what happened while the host was down, then wake
/// the bot for each thread with one due.
pub(super) fn start(host: &Host) {
    resolve_requests_at_start(host);
    let waiting = with_obligations(host, |b| (false, b.waiting_workers())).0;
    for worker in waiting.iter().filter(|w| !at_work(host, w)) {
        release_worker(host, worker);
    }
    type Pending = (ThreadId, Option<InputId>, Option<(RunId, u64)>);
    let pending: Vec<Pending> = with_obligations(host, |b| {
        let mut seen: Vec<Pending> = Vec::new();
        for o in b.open.iter().filter(|o| o.wake_pending) {
            let item = (
                o.thread_id.clone(),
                o.wake_input.clone(),
                o.wake_run
                    .clone()
                    .map(|r| (r, o.wake_after_seq.unwrap_or(0))),
            );
            if !seen.contains(&item) {
                seen.push(item);
            }
        }
        (false, seen)
    })
    .0;
    for (thread, input, run) in pending {
        match (input, run) {
            (_, Some((run, after))) => {
                if result_in_log(host, &thread, &run, after).unwrap_or(false) {
                    with_obligations(host, |b| (!b.deliver_run(&run).is_empty(), ()));
                } else {
                    let waiting = workers_at_work(host, &thread);
                    with_obligations(host, |b| (!b.release_run(&run, &waiting).is_empty(), ()));
                }
            }
            // Accepted and still queued: it runs and binds then.
            (Some(input), None)
                if host
                    .store()
                    .fold(&thread)
                    .is_some_and(|f| f.queued_inputs.iter().any(|q| q.input_id == input)) => {}
            _ => {
                with_obligations(host, |b| (b.release_unsent(&thread), ()));
            }
        }
    }
    let due = with_obligations(host, |b| (false, b.due_threads())).0;
    for thread in due {
        try_wake(host, &thread);
    }
}

/// Wake the bot's thread for its due obligations, unless a wake is under way there. Obligations
/// past [MAX_WAKES] are answered with the fixed line instead; a wake that cannot be sent is
/// released and tried again after the guards' check interval.
fn try_wake(host: &Host, thread: &ThreadId) {
    let (exhausted, lang) =
        with_obligations(host, |b| (false, (b.exhausted(thread), lang_of(b, thread)))).0;
    if exhausted && write_fixed(host, thread, None, lang, &mut None) {
        with_obligations(host, |b| (!b.settle_exhausted(thread).is_empty(), ()));
    }
    let (next, stored) = with_obligations(host, |b| {
        let next = b.next_wake(thread);
        (next.is_some(), next)
    });
    let Some((input, n)) = next else {
        return;
    };
    if !stored {
        with_obligations(host, |b| (b.release_unsent(thread), ()));
        return;
    }
    if crate::bot::registry::bot_of_thread(host, thread).is_none_or(|b| b.archived_at.is_some()) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        with_obligations(host, |b| (b.release_unsent(thread), ()));
        return;
    };
    let key = format!("reply-owed:{thread}:{input}:{n}");
    let (h, thread) = (host.clone(), thread.clone());
    let task = runtime.spawn(async move {
        let wake = NewInput {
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
            quoted_message: None, trigger: None,
        };
        if let Err(err) = crate::core::commands::ask(&h, &thread, |tx| Msg::Input(wake, tx)).await
        {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, err = %err.message, "owed bot reply wake not sent; tried again");
            with_obligations(&h, |b| (b.release_unsent(&thread), ()));
            tokio::time::sleep(h.options().bot_guards.check_every).await;
            try_wake(&h, &thread);
        }
    });
    host.track(&task);
}

#[cfg(test)]
#[path = "reply_sink_tests.rs"]
mod tests;
