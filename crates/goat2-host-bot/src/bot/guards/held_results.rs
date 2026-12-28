//! Results of a bot's background work the person has not been told yet
//! ([goat2_host_ports::bot::held_results]).
//!
//! A worker's report wakes its bot ([watch_child_report]). A bot that ends that wake without a
//! word has read the report and may be waiting for other work, so the host holds the result
//! (`<dataDir>/bot-held-results.json`, which survives a restart) instead of posting the worker's
//! text as the bot's message. One task per thread looks at the held results every check interval:
//! it waits while work is left, then wakes the bot once for all of them, and writes one short line
//! for each result only when that wake brings no answer or the bot cannot run. The line names the
//! work ([UserNotified::work]) and never quotes the report.
//!
//! A real answer settles results ([answered]); an acknowledgement or a placeholder never does.
//! An answer about one worker never settles another worker's failure. A wake that still waits when
//! its results are settled is taken back ([withdrawn_wakes]).
//! When the person stops the bot, the bot is not woken again: the lines go out at once
//! ([person_stopped]).

use goat2_contracts::{
    ChildResultStatus, InputId, InputSource, LogEvent, LogLine, NotificationSource, NotifiedWork,
    NotifiedWorkKind, NotifyKind, RunId, ThreadId, UserNotified,
};
use goat2_host_ports::bot::held_results::{
    HELD_RESULTS_FILE, HELD_WAKE_HEAD, HELD_WAKE_KEY, HeldResult, HeldResults, HoldLimits, Next,
    Reader, ThreadNow, wake_text,
};

use super::super::receipt_lang::ReceiptLang;
use super::Guards;
use super::reply_sink::Book;
use crate::bot::HostBots as _;
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// A result this machine may not write for this long is given up: another machine of the Pool
/// speaks for the bot then.
const FENCED_MAX_MS: i64 = 24 * 60 * 60 * 1000;
/// Check intervals between two looks while this machine may not write.
const FENCED_CHECKS: u32 = 12;

impl Book for HeldResults {
    fn load(path: &std::path::Path) -> std::io::Result<Self> {
        HeldResults::load(path)
    }
    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        HeldResults::save(self, path)
    }
}

fn guards(host: &Host) -> std::sync::MutexGuard<'_, Guards> {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Run `f` on the held results and write them when it says they changed. A write that failed is
/// tried again on the next use.
pub(super) fn with_held<T>(host: &Host, f: impl FnOnce(&mut HeldResults) -> (bool, T)) -> T {
    let path = host.options().data_dir.join(HELD_RESULTS_FILE);
    let mut g = guards(host);
    let stored = g.held.get(path.clone());
    let (changed, out) = f(&mut stored.book);
    if changed {
        stored.write(&path);
    }
    out
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn limits(host: &Host) -> HoldLimits {
    let opts = &host.options().bot_guards;
    let ms = |d: std::time::Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    HoldLimits {
        answer_ms: ms(opts.child_result_fallback_after),
        streaming_ms: ms(opts.child_result_streaming_grace),
        hold_ms: ms(opts.child_result_hold_max),
        urgent_ms: ms(opts.child_failure_hold_max),
    }
}

/// The worker's title as the line shows it: redacted, at most 80 characters.
pub(super) fn line_title(title: &str) -> String {
    let title = goat2_secret_redaction::redact_text(title);
    let mut title_chars = title.chars();
    let mut title: String = title_chars.by_ref().take(80).collect();
    if title_chars.next().is_some() {
        title.pop();
        title.push('…');
    }
    title
}

/// The line as text, for channels and clients that do not read [UserNotified::work]: the title
/// and how the work ended. It never quotes the worker's report.
pub fn format_child_fallback(title: &str, status: &ChildResultStatus, lang: ReceiptLang) -> String {
    format!("{} {}.", line_title(title), lang.work_state(status))
}

/// Hook (a worker's report was accepted as `input` of its bot): hold the result until the person
/// hears about it.
pub fn watch_child_report(
    host: &Host,
    thread: &ThreadId,
    outcome: &crate::core::ChildOutcome,
    title: &str,
    input: &InputId,
    run: Option<RunId>,
) {
    // A reply the person is owed may have waited for this worker ([super::reply_sink]).
    super::reply_sink::work_finished(host, &outcome.child_thread_id);
    // A worker of internal board work reports to its bot only: the person hears nothing of it.
    if crate::bot::board_collab::is_internal_worker(host, &outcome.child_thread_id) {
        return;
    }
    let after_seq = host.store().last_seq(thread).unwrap_or(0);
    let result = HeldResult {
        input_id: input.clone(),
        thread_id: thread.clone(),
        worker_id: outcome.child_thread_id.clone(),
        worker_run: outcome.child_run_id.clone(),
        title: line_title(title),
        status: outcome.status.clone(),
        silent: super::visible_bot_reply(&outcome.summary)
            .is_none_or(|said| said.trim().is_empty()),
        reported_at_ms: now_ms(),
        reader: run.map(|run_id| Reader { run_id, after_seq }),
        wake: None,
        line_due: false,
    };
    with_held(host, |b| (b.hold(result), ()));
    watch(host, thread);
}

/// The run that took these inputs carries the results in them.
pub(super) fn bind(host: &Host, run: &RunId, inputs: &[InputId]) {
    let Some(thread) = with_held(host, |b| {
        (false, b.carrying(inputs).map(|h| h.thread_id.clone()))
    }) else {
        return;
    };
    // Read outside the guards' lock.
    let seq = host.store().last_seq(&thread).unwrap_or(0);
    with_held(host, |b| (b.bound(run, inputs, seq), ()));
}

/// The run did not take these inputs after all.
pub(super) fn unbind(host: &Host, run: &RunId, inputs: &[InputId]) {
    with_held(host, |b| (b.unbound(run, inputs), ()));
}

/// `run` gave the person a real answer (written to the log). It settles what the run carries, and
/// every other completed result the bot had read when the run read a worker's report too. Any
/// other answer (to the person, another bot, a routine) may be about something else and settles
/// nothing more, and none settles another worker's failure.
pub(super) fn answered(host: &Host, thread: &ThreadId, run: &RunId) {
    let (others, carried) = with_held(host, |b| {
        (
            false,
            (b.on(thread).any(|h| h.reader.is_some()), b.read_by(run)),
        )
    });
    if !others && !carried {
        return;
    }
    let own_work = carried || read_a_report(host, thread, run);
    with_held(host, |b| (b.answered(thread, run, own_work), ()));
}

/// Whether `run` took a worker's report, also one no result is held for (a launched thread, a
/// worker on another machine).
fn read_a_report(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return false;
    };
    let mut taken: Vec<&InputId> = Vec::new();
    for line in &lines {
        match &line.event {
            LogEvent::RunStarted(started) if &started.run_id == run => {
                taken.extend(&started.input_ids);
            }
            LogEvent::InputDelivered(d)
                if &d.run_id == run && d.outcome == goat2_contracts::DeliveryOutcome::Accepted =>
            {
                taken.push(&d.input_id);
            }
            _ => {}
        }
    }
    lines.iter().any(|line| {
        matches!(&line.event, LogEvent::InputAccepted(i)
            if matches!(i.from, InputSource::Child { .. }) && taken.contains(&&i.input_id))
    })
}

/// The bot asked the person something in `run`: that is its word on the results the run carries,
/// and on no other.
pub fn asked(host: &Host, thread: &ThreadId, run: &RunId) {
    with_held(host, |b| (b.answered(thread, run, false), ()));
}

/// The engine failed in `run`. Returns whether the run carried held results: their lines tell the
/// person, so the run needs no failure line of its own.
pub(super) fn run_failed(host: &Host, run: &RunId) -> bool {
    with_held(host, |b| {
        let carried = b.read_by(run);
        let changed = b.give_up(|h| {
            [
                h.reader.as_ref(),
                h.wake.as_ref().and_then(|w| w.reader.as_ref()),
            ]
            .into_iter()
            .flatten()
            .any(|r| &r.run_id == run)
        });
        (changed, carried)
    })
}

/// The person stopped the bot: it is not woken for what it holds, and nothing it holds is lost.
pub fn person_stopped(host: &Host, thread: &ThreadId) {
    with_held(host, |b| (b.give_up(|h| &h.thread_id == thread), ()));
}

/// Hook (lines appended to a thread): the wake [send_wake] sent became an input.
pub(super) fn observe_inputs(host: &Host, lines: &[LogLine]) {
    for line in lines {
        if let LogEvent::InputAccepted(input) = &line.event
            && input.client_request_id.starts_with(HELD_WAKE_KEY)
        {
            with_held(host, |b| {
                (b.woken(&input.client_request_id, &input.input_id), ())
            });
        }
    }
}

/// Hook (before the thread takes its queued inputs): the wakes among them that ask for nothing any
/// more, because the bot or the host told their results or the person stopped the bot.
pub(crate) fn withdrawn_wakes(
    host: &Host,
    thread: &ThreadId,
    queued: &[goat2_contracts::QueuedInput],
) -> Vec<InputId> {
    let wakes: Vec<&InputId> = queued
        .iter()
        .filter(|q| q.source == InputSource::System && q.text.starts_with(HELD_WAKE_HEAD))
        .map(|q| &q.input_id)
        .collect();
    if wakes.is_empty() {
        return Vec::new();
    }
    with_held(host, |b| {
        let stale = (wakes.into_iter())
            .filter(|id| !b.owns_wake(thread, id))
            .cloned()
            .collect();
        (false, stale)
    })
}

/// Hook (an input is about to be accepted): whether it is a wake whose results were settled while
/// it was on its way.
pub(crate) fn wake_is_stale(host: &Host, client_request_id: &str) -> bool {
    client_request_id.starts_with(HELD_WAKE_KEY)
        && with_held(host, |b| (false, !b.owns_wake_key(client_request_id)))
}

/// Results held on `thread` (tests).
#[doc(hidden)]
pub fn held(host: &Host, thread: &ThreadId) -> Vec<HeldResult> {
    with_held(host, |b| (false, b.on(thread).cloned().collect()))
}

/// Host start: settle what the log says was told before the host stopped, then go on watching.
pub(super) fn start(host: &Host) {
    for thread in with_held(host, |b| (false, b.threads())) {
        match host.store().read_after(&thread, 0) {
            Ok(lines) => {
                let queued: Vec<InputId> = (host.store().fold(&thread))
                    .map(|f| f.queued_inputs.into_iter().map(|q| q.input_id).collect())
                    .unwrap_or_default();
                with_held(host, |b| {
                    let told = reconcile(b, &thread, &lines);
                    (b.wakes_wait_from(&queued, now_ms()) || told, ())
                });
            }
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "held results not checked against the log")
            }
        }
        watch(host, &thread);
    }
}

/// Bring the held results of `thread` up to date with its log. Returns whether anything changed.
fn reconcile(book: &mut HeldResults, thread: &ThreadId, lines: &[LogLine]) -> bool {
    let before = book.clone();
    for line in lines {
        match &line.event {
            LogEvent::UserNotified(n) if n.kind == NotifyKind::Result => {
                if let Some(work) = &n.work {
                    // The line itself was written, only the file was not.
                    let at = chrono::DateTime::parse_from_rfc3339(&line.at)
                        .map_or(i64::MAX, |at| at.timestamp_millis());
                    book.held.retain(|h| {
                        &h.thread_id != thread
                            || work.thread_id.as_ref() != Some(&h.worker_id)
                            || work.run_id != h.worker_run
                            || at < h.reported_at_ms
                    });
                } else if n.source == Some(NotificationSource::Session)
                    && super::visible_bot_reply(&n.text).is_some()
                    && let Some(run) = &n.run_id
                {
                    let answers = |r: &Reader| &r.run_id == run && line.seq > r.after_seq;
                    let told = book.on(thread).any(|h| {
                        h.reader.as_ref().is_some_and(answers)
                            || (h.wake.as_ref())
                                .and_then(|w| w.reader.as_ref())
                                .is_some_and(answers)
                    });
                    if told {
                        book.answered(thread, run, true);
                    }
                }
            }
            LogEvent::InputAccepted(input) => {
                book.woken(&input.client_request_id, &input.input_id);
            }
            _ => {}
        }
    }
    // A wake that never reached the thread was not sent.
    for h in book.held.iter_mut().filter(|h| &h.thread_id == thread) {
        if h.wake.as_ref().is_some_and(|w| w.input_id.is_none()) {
            h.wake = None;
        }
    }
    *book != before
}

/// Start the one task that looks after `thread`'s held results, unless it runs already.
fn watch(host: &Host, thread: &ThreadId) {
    if !guards(host).held_watched.insert(thread.clone()) {
        return;
    }
    let (h, thread) = (host.clone(), thread.clone());
    let task = tokio::spawn(async move {
        let every = h.options().bot_guards.check_every;
        let mut last = LastLook::default();
        loop {
            tokio::time::sleep(every).await;
            match look(&h, &thread, &mut last).await {
                Look::Again => {}
                Look::Fenced => tokio::time::sleep(every * FENCED_CHECKS).await,
                Look::Done => {
                    let mut g = guards(&h);
                    // A result held since the look keeps the task.
                    if g.held.book.on(&thread).next().is_none() {
                        g.held_watched.remove(&thread);
                        return;
                    }
                }
            }
        }
    });
    host.track(&task);
}

enum Look {
    Done,
    Again,
    /// Another machine speaks for the bot now.
    Fenced,
}

/// What the last look at a thread saw.
#[derive(Default)]
struct LastLook {
    /// Inputs waited without a run.
    waiting: bool,
    /// Nothing ran, waited or was left.
    quiet: bool,
}

/// One look at `thread`'s held results.
async fn look(host: &Host, thread: &ThreadId, last: &mut LastLook) -> Look {
    // Under the thread's fence, as every other line of the bot: an answer being written settles
    // its results first.
    let fence = host.fence_lock(thread);
    let fenced = fence.lock_owned().await;
    if host.store().card(thread).is_none() {
        // The conversation was deleted.
        with_held(host, |b| {
            let gone: Vec<InputId> = b.on(thread).map(|h| h.input_id.clone()).collect();
            (b.settle(&gone), ())
        });
        return Look::Done;
    }
    let Some(fold) = host.store().fold(thread) else {
        return Look::Again;
    };
    let queued = !fold.queued_inputs.is_empty();
    let waiting = queued && fold.active_run_id.is_none();
    let work_left = super::work_handed_on(host, thread);
    let quiet = !queued && fold.active_run_id.is_none();
    let state = ThreadNow {
        active_run: fold.active_run_id.clone(),
        streaming: host.is_streaming(thread),
        stuck: waiting && last.waiting,
        queued,
        settling: !work_left && !last.quiet,
        work_left,
    };
    *last = LastLook {
        waiting,
        quiet: quiet && !work_left,
    };
    let (now, limits) = (now_ms(), limits(host));
    let next = with_held(host, |b| (false, b.next(thread, now, limits, &state)));
    if matches!(next, Next::Wake(_) | Next::Lines(_))
        && (crate::bot::output_allowed(host, thread).await.is_err()
            || crate::bot::output_still_valid(host, thread).is_err())
    {
        let kept = with_held(host, |b| {
            let before = b.held.len();
            b.held
                .retain(|h| &h.thread_id != thread || now - h.reported_at_ms < FENCED_MAX_MS);
            (b.held.len() != before, b.on(thread).count())
        });
        tracing::debug!(target: "goat2_host_core::bot::guards", %thread, kept, "held results fenced");
        return Look::Fenced;
    }
    match next {
        Next::Done => Look::Done,
        Next::Wait => Look::Again,
        Next::Lines(inputs) => {
            write_lines(host, thread, &inputs);
            // The thread takes a wake for them back now, not only before its next run.
            host.send(thread, Msg::Tick);
            Look::Again
        }
        Next::Wake(inputs) => {
            drop(fenced);
            send_wake(host, thread, &inputs, state.work_left).await;
            Look::Again
        }
    }
}

/// The person's language on `thread`: that of their last message; None when they wrote none.
pub(super) fn person_lang(host: &Host, thread: &ThreadId) -> Option<ReceiptLang> {
    let lines = host.store().read_after(thread, 0).ok()?;
    lines.iter().rev().find_map(|line| match &line.event {
        LogEvent::InputAccepted(input)
            if input.from.is_human() && !input.text.trim().is_empty() =>
        {
            Some(ReceiptLang::of_message(&input.text))
        }
        _ => None,
    })
}

/// One short line for each of these results. A line that cannot be written stays due.
fn write_lines(host: &Host, thread: &ThreadId, inputs: &[InputId]) {
    with_held(host, |b| (b.give_up(|h| inputs.contains(&h.input_id)), ()));
    let lang = person_lang(host, thread);
    let due: Vec<HeldResult> = held(host, thread)
        .into_iter()
        .filter(|h| inputs.contains(&h.input_id))
        .collect();
    for h in due {
        let lang = lang.unwrap_or_else(|| ReceiptLang::of_message(&h.title));
        let event = LogEvent::UserNotified(UserNotified {
            work: Some(NotifiedWork {
                kind: NotifiedWorkKind::Child,
                title: h.title.clone(),
                state: h.status.clone(),
                thread_id: Some(h.worker_id.clone()),
                run_id: h.worker_run.clone(),
                task_id: None,
            }),
            stall: None,
            webhook: None,
            // The host's own word, outside any run.
            run_id: None,
            kind: NotifyKind::Result,
            text: format_child_fallback(&h.title, &h.status, lang),
            source: Some(NotificationSource::Fallback),
        });
        if let Err(err) = host.append(thread, vec![event]) {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "result line not written; tried again");
            return;
        }
        with_held(host, |b| (b.settle(std::slice::from_ref(&h.input_id)), ()));
    }
}

/// Wake the bot once to report these results in its own words.
async fn send_wake(host: &Host, thread: &ThreadId, inputs: &[InputId], work_left: bool) {
    if crate::bot::registry::bot_of_thread(host, thread).is_none_or(|b| b.archived_at.is_some()) {
        with_held(host, |b| (b.give_up(|h| inputs.contains(&h.input_id)), ()));
        return;
    }
    let key = format!("{HELD_WAKE_KEY}{}", crate::util::new_id("w"));
    let mut results = with_held(host, |b| {
        b.wake(inputs, &key, now_ms());
        let woken: Vec<HeldResult> = (b.on(thread))
            .filter(|h| inputs.contains(&h.input_id))
            .cloned()
            .collect();
        (true, woken)
    });
    // An answer may have settled them since the look.
    if results.is_empty() {
        return;
    }
    // The titles stand in the host's own words, outside any boundary.
    for h in &mut results {
        h.title = super::super::report_boundary::defang(&h.title);
    }
    let recaps: Vec<String> = results
        .iter()
        .filter(|h| h.silent)
        .filter_map(|h| super::super::silent_recap::build_silent_recap(host, &h.worker_id))
        .map(|recap| recap.format_for_bot())
        .collect();
    let wake = NewInput::system(wake_text(&results, work_left, &recaps), key.clone());
    if let Err(err) = crate::core::commands::ask(host, thread, |tx| Msg::Input(wake, tx)).await {
        tracing::warn!(target: "goat2_host_core::bot::guards", %thread, err = %err.message, "wake for held results not sent; the host writes their lines");
        // Only what this wake still stands for: a result settled meanwhile took it back.
        with_held(host, |b| {
            let own = |h: &HeldResult| h.wake.as_ref().is_some_and(|w| w.key == key);
            (b.give_up(own), ())
        });
    }
}

#[cfg(test)]
#[path = "held_results_tests.rs"]
mod tests;
