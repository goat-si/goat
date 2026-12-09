//! Receipt guards for a person's message to a bot (PRD bot-reply.md, part2 done criterion 3).
//!
//! Every message a person sends a bot gets one receipt: the bot's own `goat_send_to_user` ack or
//! result (`session`), else at 20 s a host progress line (`fallback`) unless the session is
//! already composing its answer, else at 55 s the fixed line (`fixed`). A run that ends with a
//! final answer but no `result` sends that answer as the result.
//! Child-result fallback deadlines are not carried across a host restart.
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

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ChildResultStatus, InputId, LogEvent, NotificationSource, NotifyKind, RunId, RunOutcome,
    ThreadId, TurnItemBody, UserNotified,
};

use crate::core::Host;

use super::receipt_lang::ReceiptLang;

/// v1 CHANNEL_COPY.sessionWorking.
pub const SESSION_WORKING: &str = "Working on it — I'll reply here.";
const STEPS_TOLD: usize = 3;
/// The most result messages (bubbles) one message of the person gets in a run: one short reply,
/// or a short lead-in plus a separate draft, report or code to copy (GOAT 2, owner 2026-12-05).
/// A run with no person's message (a worker's wake) sends at most as many.
pub const MAX_RESULT_BUBBLES: usize = 3;

/// Guard timers; [Default] is v1's values, tests shrink them.
#[derive(Debug, Clone)]
pub struct GuardOptions {
    pub ack_after: Duration,
    pub fixed_after: Duration,
    pub check_every: Duration,
    /// How often expired agent asks are closed ([super::expiry]).
    pub expiry_tick: Duration,
    pub child_result_fallback_after: Duration,
    pub child_result_streaming_grace: Duration,
}

impl Default for GuardOptions {
    fn default() -> Self {
        Self {
            ack_after: Duration::from_millis(20_000),
            fixed_after: Duration::from_millis(55_000),
            check_every: Duration::from_millis(5_000),
            expiry_tick: Duration::from_millis(5_000),
            child_result_fallback_after: Duration::from_secs(120),
            child_result_streaming_grace: Duration::from_secs(30),
        }
    }
}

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
    run: Option<RunId>,
    receipt: Option<Source>,
    /// The language the person wrote in: the host's wait lines use it (#4245).
    lang: ReceiptLang,
}

/// What a bot run owes: the person's messages it carries and which got their result.
#[derive(Debug, Clone, Default)]
struct RunState {
    inputs: Vec<InputId>,
    answered: Vec<InputId>,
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
    child_reports: HashMap<InputId, ChildReport>,
    promise_nudged_chains: HashMap<ThreadId, ChainState>,
    scheduled_runs: HashSet<RunId>,
    fast_tier_runs: HashSet<RunId>,
}

#[derive(Debug)]
struct ChainState {
    anchor: InputId,
    nudged: bool,
    noticed: bool,
}
const MAX_PROMISE_CHAINS: usize = 1024;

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

pub(crate) fn schedule_created(host: &Host, run: &RunId) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .scheduled_runs
        .insert(run.clone());
}

pub(crate) fn schedule_finished(host: &Host, run: &RunId) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .scheduled_runs
        .remove(run);
}

pub(crate) fn mark_fast_tier(host: &Host, run: &RunId) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .fast_tier_runs
        .insert(run.clone());
}

pub(crate) async fn check_promise(host: &Host, thread: &ThreadId, run: &RunId, answer: &str) {
    use super::async_promise::{
        OpenObligations, PromiseCheck, check_unbacked_async_promise,
        check_unexecuted_immediate_intent, reply_may_be_unexecuted_immediate_intent,
    };
    let fence = host.fence_lock(thread);
    let _held = fence.lock_owned().await;
    let (scheduled, is_fast_tier) = {
        let mut guards = host.inner.bot.state().guards.lock().expect("guards");
        (
            usize::from(guards.scheduled_runs.remove(run)),
            guards.fast_tier_runs.remove(run),
        )
    };
    let Some(fold) = host.store().fold(thread) else {
        return;
    };
    if fold.queued_inputs.iter().any(|q| q.source.is_human()) {
        return;
    }
    let children = fold
        .running_child_ids
        .iter()
        .filter(|id| {
            host.runtime_of(id)
                .is_some_and(|rt| rt.active_run.is_some())
        })
        .count();
    let ledger = super::registry::bot_of_thread(host, thread).map_or(0, |bot| {
        super::work_ledger::with(host, |ledger| {
            ledger
                .entries
                .iter()
                .filter(|e| {
                    e.bot_id == bot.bot_id
                        && matches!(
                            e.state,
                            super::work_ledger::WorkState::Running
                                | super::work_ledger::WorkState::Queued
                        )
                })
                .count()
        })
    });
    let watches = host
        .inner
        .forge
        .lock_pr_watch_cache()
        .expect("pr watch cache")
        .get(thread)
        .map_or(0, Vec::len);
    let open = OpenObligations {
        running_children: children,
        open_ledger_entries: ledger,
        active_waits: 0,
        active_pr_watches: watches,
        scheduled_tasks_created_in_run: scheduled,
        open_human_asks: fold
            .open_requests
            .iter()
            .filter(|r| super::asks::is_agent_ask(r))
            .count(),
    };
    if open.any() {
        return;
    }
    let async_check = check_unbacked_async_promise(answer, open);
    let needs_immediate_check = matches!(async_check, PromiseCheck::Clean)
        && reply_may_be_unexecuted_immediate_intent(answer, open, is_fast_tier);
    if matches!(async_check, PromiseCheck::Clean) && !needs_immediate_check {
        return;
    }
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return;
    };
    let mut in_run = false;
    let mut did_real_work = false;
    if needs_immediate_check {
        for line in &lines {
            match &line.event {
                LogEvent::RunStarted(started) if &started.run_id == run => in_run = true,
                LogEvent::RunFinished(finished) if &finished.run_id == run => in_run = false,
                LogEvent::ChildStarted(_) if in_run => did_real_work = true,
                LogEvent::ItemCompleted(done)
                    if &done.run_id == run && work_step(&done.item.body).is_some() =>
                {
                    did_real_work = true;
                }
                _ => {}
            }
        }
    }
    let inputs = lines.iter().find_map(|line| match &line.event {
        LogEvent::RunStarted(started) if &started.run_id == run => Some(&started.input_ids),
        _ => None,
    });
    let mut carried = inputs.cloned().unwrap_or_default();
    for line in &lines {
        if let LogEvent::InputDelivered(delivered) = &line.event
            && &delivered.run_id == run
            && delivered.outcome == goat2_contracts::DeliveryOutcome::Accepted
            && !carried.contains(&delivered.input_id)
        {
            carried.push(delivered.input_id.clone());
        }
    }
    let accepted: Vec<_> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(input) if carried.contains(&input.input_id) => Some(input),
            _ => None,
        })
        .collect();
    let user_text = accepted
        .iter()
        .rev()
        .find(|input| input.from.is_human())
        .map_or("", |input| input.text.as_str());
    let check = match async_check {
        PromiseCheck::Clean => {
            check_unexecuted_immediate_intent(user_text, answer, open, did_real_work, is_fast_tier)
        }
        other => other,
    };
    let is_immediate = match check {
        PromiseCheck::Clean => return,
        PromiseCheck::UnbackedPromise { .. } => false,
        PromiseCheck::UnexecutedIntent { .. } => true,
    };
    let guard_input = accepted.iter().any(|input| {
        input
            .client_request_id
            .starts_with("guard:fake-async-promise:")
    });
    let anchor = accepted
        .iter()
        .rev()
        .find(|input| input.from.is_human())
        .or_else(|| {
            carried.iter().find_map(|id| {
                accepted.iter().find(|input| {
                    &input.input_id == id
                        && !input
                            .client_request_id
                            .starts_with("guard:fake-async-promise:")
                })
            })
        })
        .map(|input| input.input_id.clone());
    if crate::bot::output_allowed(host, thread).await.is_err()
        || crate::bot::output_still_valid(host, thread).is_err()
    {
        tracing::debug!(%thread, "promise guard fenced");
        return;
    }
    let action = {
        let mut guards = host.inner.bot.state().guards.lock().expect("guards");
        if let Some(anchor) = anchor
            && guards
                .promise_nudged_chains
                .get(thread)
                .is_none_or(|chain| chain.anchor != anchor)
        {
            reset_promise_chain(&mut guards, thread, anchor);
        }
        let Some(chain) = guards.promise_nudged_chains.get_mut(thread) else {
            return;
        };
        if guard_input && !chain.nudged {
            return;
        }
        chain.violation()
    };
    let (nudge_text, notice_text) = if is_immediate {
        (
            "Your last reply said you would perform an edit or lookup, but no tool ran. Execute the owed edit or lookup now, or clarify directly if this reply is already the complete answer or a question for the person.",
            "Note: no tool ran for this request yet.",
        )
    } else {
        (
            "Your last reply promised background work or a later report, but nothing is running. Start the real work now (task.create, thread.wait, pull_request.watch, schedule.create, or a human ask), or reply honestly that nothing is running in the background.",
            "Note: no background task or watcher is currently running for this request.",
        )
    };
    match action {
        PromiseAction::Nudge => {
            let input = crate::core::actor::NewInput {
                caller_run: None,
                from: goat2_contracts::InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: nudge_text.into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(goat2_contracts::InputMode::Followup),
                client_request_id: format!("guard:fake-async-promise:{run}"),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
            };
            let (tx, _rx) = tokio::sync::oneshot::channel();
            if !host.send(thread, crate::core::actor::Msg::Input(input, tx)) {
                tracing::warn!(%thread, "promise guard input not enqueued");
            }
        }
        PromiseAction::Notice => {
            let event = LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: Some(run.clone()),
                kind: NotifyKind::Notice,
                text: notice_text.into(),
                source: Some(NotificationSource::Fixed),
            });
            if let Err(err) = host.append(thread, vec![event]) {
                tracing::warn!(%thread, %err, "promise guard notice failed");
            }
        }
        PromiseAction::None => {}
    }
}

#[derive(Debug, Clone)]
struct ChildReport {
    thread: ThreadId,
    run: Option<RunId>,
    title: String,
    status: ChildResultStatus,
    summary: String,
}

pub fn format_child_fallback(title: &str, status: &ChildResultStatus, summary: &str) -> String {
    let state = match status {
        ChildResultStatus::Completed => "finished",
        ChildResultStatus::Failed => "failed",
        ChildResultStatus::Interrupted | ChildResultStatus::InterruptedByRestart => "stopped",
        _ => "ended",
    };
    let title = goat2_secret_redaction::redact_text(title);
    let mut title_chars = title.chars();
    let mut title: String = title_chars.by_ref().take(80).collect();
    if title_chars.next().is_some() {
        title.pop();
        title.push('…');
    }
    let redacted = goat2_secret_redaction::redact_text(summary);
    let mut chars = redacted.chars();
    let mut short: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        short.pop();
        short.push('…');
    }
    let text = if short.is_empty() {
        format!("{title} {state}.")
    } else {
        format!("{title} {state}: {short}")
    };
    goat2_secret_redaction::redact_text(&text)
}

pub(crate) fn child_reports_answered_by_thread(host: &Host, thread: &ThreadId) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .child_reports
        .retain(|_, r| &r.thread != thread);
}

pub(crate) fn child_reports_stopped(host: &Host, run: &RunId) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .child_reports
        .retain(|_, r| r.run.as_ref() != Some(run));
}

pub(crate) fn watch_child_report(
    host: &Host,
    thread: &ThreadId,
    outcome: &crate::core::ChildOutcome,
    title: &str,
    input: &InputId,
    run: Option<RunId>,
) {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .child_reports
        .insert(
            input.clone(),
            ChildReport {
                thread: thread.clone(),
                run,
                title: title.to_owned(),
                status: outcome.status.clone(),
                summary: outcome.summary.clone(),
            },
        );
    let host = host.clone();
    let input = input.clone();
    let tracker = host.clone();
    let task = tokio::spawn(async move {
        let opts = host.options().bot_guards.clone();
        tokio::time::sleep(opts.child_result_fallback_after).await;
        let Some(entry) = host
            .inner
            .bot
            .state()
            .guards
            .lock()
            .expect("guards")
            .child_reports
            .get(&input)
            .cloned()
        else {
            return;
        };
        let until = Instant::now() + opts.child_result_streaming_grace;
        while host.is_streaming(&entry.thread) && Instant::now() < until {
            tokio::time::sleep(
                opts.check_every
                    .min(until.saturating_duration_since(Instant::now())),
            )
            .await;
            if !host
                .inner
                .bot
                .state()
                .guards
                .lock()
                .expect("guards")
                .child_reports
                .contains_key(&input)
            {
                return;
            }
        }
        for attempt in 0..RESULT_RETRIES {
            let fence = host.fence_lock(&entry.thread);
            let guard = fence.lock_owned().await;
            if crate::bot::output_allowed(&host, &entry.thread)
                .await
                .is_err()
                || crate::bot::output_still_valid(&host, &entry.thread).is_err()
            {
                host.inner
                    .bot
                    .state()
                    .guards
                    .lock()
                    .expect("guards")
                    .child_reports
                    .remove(&input);
                return;
            }
            let Some(current) = host
                .inner
                .bot
                .state()
                .guards
                .lock()
                .expect("guards")
                .child_reports
                .get(&input)
                .cloned()
            else {
                return;
            };
            let event = LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: current.run,
                kind: NotifyKind::Result,
                text: format_child_fallback(&current.title, &current.status, &current.summary),
                source: Some(NotificationSource::Fallback),
            });
            match host.append(&current.thread, vec![event]) {
                Ok(_) => {
                    host.inner
                        .bot
                        .state()
                        .guards
                        .lock()
                        .expect("guards")
                        .child_reports
                        .remove(&input);
                    return;
                }
                Err(err) => tracing::warn!(%err, attempt, "child fallback could not be written"),
            }
            drop(guard);
            tokio::time::sleep(opts.check_every).await;
        }
        host.inner
            .bot
            .state()
            .guards
            .lock()
            .expect("guards")
            .child_reports
            .remove(&input);
        tracing::error!("child fallback retry limit reached");
    });
    tracker.track(&task);
}

/// Items of a bot run seen in the log, in order, for [observe].
#[derive(Debug)]
pub(crate) enum Seen {
    Message { run: RunId, text: String },
    Work { thread: ThreadId, run: RunId },
}

/// Hook (every appended batch, inside Host::publish): pass the run items on to the observer
/// task. Takes no lock here, since a receipt is written while the guards lock is held and that
/// append publishes again. Only a bot's own session thread is looked at (a cheap memory check
/// first), so other threads' items are never copied; the channel is unbounded and carries only
/// those threads' items.
pub(crate) fn observed(host: &Host, thread: &ThreadId, lines: &[goat2_contracts::LogLine]) {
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
    if let Some(tx) = host.inner.bot.state().seen.lock().expect("seen").as_ref()
        && tx.send(seen).is_ok()
    {
        host.inner
            .bot
            .state()
            .seen_batches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Batches [observed] passed on (tests: other threads' appends pass nothing).
pub fn seen_batches(host: &Host) -> u64 {
    host.inner
        .bot
        .state()
        .seen_batches
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// Host start: the one task that turns a session's first message into its receipt, in log order.
pub(crate) fn start(host: &Host) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<Seen>>();
    *host.inner.bot.state().seen.lock().expect("seen") = Some(tx);
    let h = host.clone();
    let task = tokio::spawn(async move {
        while let Some(batch) = rx.recv().await {
            for seen in batch {
                observe(&h, seen).await;
            }
        }
    });
    host.track(&task);
}

async fn observe(host: &Host, seen: Seen) {
    let (thread, run) = match seen {
        Seen::Message { run, text, .. } => {
            let mut guards = host.inner.bot.state().guards.lock().expect("guards");
            if let Some(state) = guards.runs.get_mut(&run)
                && !state.first_settled
                && state.first_message.is_none()
            {
                let text = text.trim();
                if !text.is_empty() {
                    state.first_message = Some(text.to_owned());
                }
            }
            return;
        }
        Seen::Work { thread, run } => (thread, run),
    };
    let sealed = {
        let guards = host.inner.bot.state().guards.lock().expect("guards");
        guards
            .runs
            .get(&run)
            .filter(|s| !s.first_settled)
            .and_then(|s| s.first_message.clone())
    };
    let Some(text) = sealed else {
        return;
    };
    // Under the thread's fence, as goat_send_to_user and the 55 s line write theirs.
    let fence = host.fence_lock(&thread);
    let _fenced = fence.lock().await;
    session_first(host, &thread, &run, text);
}

/// v1 commit(source session): the oldest message of the run still owed a receipt gets the
/// session's first line. Written under the guards lock, like [commit].
fn session_first(host: &Host, thread: &ThreadId, run: &RunId, text: String) {
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    let Guards { pending, runs, .. } = &mut *guards;
    let Some(state) = runs.get_mut(run) else {
        return;
    };
    if state.first_settled {
        return;
    }
    state.first_settled = true;
    state.first_message = None;
    let Some(input) = state
        .inputs
        .iter()
        .find(|i| pending.get(*i).is_some_and(|p| p.receipt.is_none()))
        .cloned()
    else {
        return;
    };
    let event = LogEvent::UserNotified(UserNotified {
        stall: None,
        run_id: Some(run.clone()),
        kind: NotifyKind::Ack,
        text: text.clone(),
        source: Some(Source::Session.wire()),
    });
    if let Err(err) = host.append(thread, vec![event]) {
        tracing::warn!(%thread, %err, "session's first line not written");
        state.first_settled = false;
        state.first_message = Some(text);
        return;
    }
    state.acks += 1;
    state.ack = Some(text);
    if let Some(p) = pending.get_mut(&input) {
        p.receipt = Some(Source::Session);
    }
}

/// v1 sessionProgress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Answering,
    Composing,
    /// The kinds of work done so far, each once, newest last.
    Working(Vec<Step>),
    Queued,
}

/// A kind of work toward the answer (v1 workStep without its raw text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Checks,
    Lookups,
    WebSearch,
    FileSearch,
    FileChange,
    Helper,
    /// Work handed to a worker (task.create / thread.start).
    Delegated,
}

/// Whether a tool call hands work to a worker: `goat_call` naming `task.create` or
/// `thread.start` (the only part of its input the log keeps), or the listed tool itself under any
/// server prefix.
fn delegates(tool_name: Option<&str>, input: &serde_json::Value) -> bool {
    let path = input.get("path").and_then(serde_json::Value::as_str);
    matches!(path, Some("task.create" | "thread.start"))
        || tool_name.is_some_and(|n| n.ends_with("task_create") || n.ends_with("thread_start"))
}

/// v1 workStep: a finished item that is work toward the answer, as its kind.
pub fn work_step(body: &TurnItemBody) -> Option<Step> {
    Some(match body {
        TurnItemBody::CommandExecution { .. } => Step::Checks,
        TurnItemBody::DynamicTool {
            tool_name, input, ..
        } => {
            if tool_name
                .as_deref()
                .is_some_and(|n| n.ends_with("send_to_user"))
                || input.get("path").and_then(serde_json::Value::as_str) == Some("user.send")
            {
                return None;
            }
            if delegates(tool_name.as_deref(), input) {
                return Some(Step::Delegated);
            }
            Step::Lookups
        }
        TurnItemBody::WebSearch { .. } => Step::WebSearch,
        TurnItemBody::FileSearch { .. } => Step::FileSearch,
        TurnItemBody::FileChange { .. } => Step::FileChange,
        TurnItemBody::Subagent { .. } => Step::Helper,
        _ => return None,
    })
}

/// The 20 s line for a session that has not replied itself (v1 progressSummary, written for the
/// person instead of for a reception model), in English; a message's guard writes it in the
/// person's language ([ReceiptLang]).
pub fn progress_line(progress: &Progress) -> Option<String> {
    ReceiptLang::En.progress_line(progress)
}

/// v1 sessionFinalText: a final message that opens with the ack line sends only what follows.
pub fn final_text(ack: Option<&str>, text: &str) -> String {
    let final_ = text.trim();
    match ack.map(str::trim) {
        Some(line)
            if !line.is_empty()
                && final_.starts_with(line)
                && (final_ == line
                    || (line.ends_with(['.', '!', '?', '…', '。', '！', '？'])
                        && final_[line.len()..].starts_with(char::is_whitespace))) =>
        {
            final_[line.len()..].trim().to_owned()
        }
        _ => final_.to_owned(),
    }
}

fn progress(host: &Host, p: &Pending) -> Progress {
    let Some(run) = &p.run else {
        return Progress::Queued;
    };
    if host.is_streaming(&p.thread) {
        return Progress::Composing;
    }
    let store = host.store();
    let last = store.last_seq(&p.thread).unwrap_or(0);
    let lines = store
        .read_page(&p.thread, last + 1, 400)
        .map(|(l, _)| l)
        .unwrap_or_default();
    let mut steps: Vec<Step> = Vec::new();
    for line in lines {
        let LogEvent::ItemCompleted(done) = line.event else {
            continue;
        };
        if &done.run_id != run || done.item.parent_item_id.is_some() {
            continue;
        }
        match &done.item.body {
            // v1 sessionProgress: any assistant message (commentary too) means it is answering.
            TurnItemBody::AssistantMessage { .. } => return Progress::Answering,
            body => {
                if let Some(step) = work_step(body) {
                    steps.retain(|s| *s != step);
                    steps.push(step);
                }
            }
        }
    }
    if steps.is_empty() {
        return Progress::Composing;
    }
    let skip = steps.len().saturating_sub(STEPS_TOLD);
    Progress::Working(steps.split_off(skip))
}

/// A person's message to a bot was accepted: start its guard.
pub(crate) fn watch(host: &Host, thread: &ThreadId, input: &InputId, lang: ReceiptLang) {
    reset_promise_chain(
        &mut host.inner.bot.state().guards.lock().expect("guards"),
        thread,
        input.clone(),
    );
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .pending
        .insert(
            input.clone(),
            Pending {
                thread: thread.clone(),
                accepted: Instant::now(),
                run: None,
                receipt: None,
                lang,
            },
        );
    let host = host.clone();
    let input = input.clone();
    let tracker = host.clone();
    let task = tokio::spawn(async move { run_guard(host, input).await });
    tracker.track(&task);
}

async fn run_guard(host: Host, input: InputId) {
    let opts = host.options().bot_guards.clone();
    let Some(accepted) = pending_of(&host, &input).map(|p| p.accepted) else {
        return;
    };
    tokio::time::sleep_until((accepted + opts.ack_after).into()).await;
    loop {
        let now = Instant::now();
        if now >= accepted + opts.fixed_after {
            break;
        }
        match check(&host, &input).await {
            Checked::Done => return,
            Checked::Later => {}
        }
        let next = (Instant::now() + opts.check_every).min(accepted + opts.fixed_after);
        tokio::time::sleep_until(next.into()).await;
    }
    fixed(&host, &input).await;
}

fn pending_of(host: &Host, input: &InputId) -> Option<Pending> {
    host.inner
        .bot
        .state()
        .guards
        .lock()
        .expect("guards")
        .pending
        .get(input)
        .cloned()
}

enum Checked {
    Done,
    Later,
}

/// What [commit] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Committed {
    Written,
    /// The append failed: the guard stays and tries again.
    Failed,
    /// The message moved since the snapshot (its run changed, or it got a receipt, or it is
    /// gone): nothing written, the guard looks again.
    Stale,
}

/// Write a host receipt for this message only (every message keeps its own timer and receipt).
/// The binding is checked and the line written under the guards lock, the same lock a requeue
/// (unbind) and a run's end take, so a line never goes out for a run the message already left:
/// it is written either before the unbind (true then) or not at all.
fn commit(host: &Host, p: &Pending, input: &InputId, source: Source, text: String) -> Committed {
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    match guards.pending.get(input) {
        Some(now) if now.receipt.is_none() && now.run == p.run => {}
        _ => return Committed::Stale,
    }
    let event = LogEvent::UserNotified(UserNotified {
        stall: None,
        run_id: p.run.clone(),
        kind: NotifyKind::Ack,
        text,
        source: Some(source.wire()),
    });
    if let Err(err) = host.append(&p.thread, vec![event]) {
        tracing::warn!(thread = %p.thread, %err, "bot receipt not written");
        return Committed::Failed;
    }
    if let Some(p) = guards.pending.get_mut(input) {
        p.receipt = Some(source);
    }
    Committed::Written
}

/// Test hook: the race a requeue can open (a guard took its snapshot while the message was in
/// a run, then the message was unbound) replayed in that order. True when a line was written.
#[doc(hidden)]
pub fn replay_commit_after_unbind(host: &Host, input: &InputId) -> bool {
    let Some(snapshot) = pending_of(host, input) else {
        return false;
    };
    if let Some(run) = &snapshot.run {
        unbind(host, run, std::slice::from_ref(input));
    }
    commit(host, &snapshot, input, Source::Fallback, "stale".to_owned()) == Committed::Written
}

async fn check(host: &Host, input: &InputId) -> Checked {
    let Some(p) = pending_of(host, input) else {
        return Checked::Done;
    };
    if p.receipt.is_some() {
        return Checked::Done;
    }
    let fence = host.fence_lock(&p.thread);
    let _fenced = fence.lock().await;
    let Some(p) = pending_of(host, input) else {
        return Checked::Done;
    };
    if p.receipt.is_some() {
        return Checked::Done;
    }
    match p.lang.progress_line(&progress(host, &p)) {
        Some(text) => {
            if commit(host, &p, input, Source::Fallback, text) == Committed::Written {
                Checked::Done
            } else {
                Checked::Later
            }
        }
        None => Checked::Later,
    }
}

/// The 55 s line; a failed write is tried again every check interval while the message is still
/// owed a receipt (its run has not ended).
async fn fixed(host: &Host, input: &InputId) {
    let every = host.options().bot_guards.check_every;
    loop {
        let Some(p) = pending_of(host, input) else {
            return;
        };
        {
            let fence = host.fence_lock(&p.thread);
            let _fenced = fence.lock().await;
            match pending_of(host, input) {
                Some(p) if p.receipt.is_none() => {
                    match commit(
                        host,
                        &p,
                        input,
                        Source::Fixed,
                        p.lang.session_working().to_owned(),
                    ) {
                        Committed::Written => return,
                        // Bound differently now: look again at once.
                        Committed::Stale => continue,
                        Committed::Failed => {}
                    }
                }
                _ => return,
            }
        }
        tokio::time::sleep(every).await;
    }
}

/// The inputs a run carries (start or accepted steer).
pub(crate) fn bind(host: &Host, run: &RunId, inputs: &[InputId]) {
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    for id in inputs {
        if let Some(report) = guards.child_reports.get_mut(id) {
            report.run = Some(run.clone());
        }
    }
    let mut bound = Vec::new();
    for id in inputs {
        if let Some(p) = guards.pending.get_mut(id) {
            p.run = Some(run.clone());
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
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    for id in inputs {
        if let Some(report) = guards.child_reports.get_mut(id)
            && report.run.as_ref() == Some(run)
        {
            report.run = None;
        }
        if let Some(p) = guards.pending.get_mut(id)
            && p.run.as_ref() == Some(run)
        {
            p.run = None;
        }
    }
    forget_inputs(&mut guards, run, inputs);
}

/// These inputs will never run (refused for good, or held behind a resend request the person
/// answers): their guards end without a line.
pub(crate) fn drop_inputs(host: &Host, run: &RunId, inputs: &[InputId]) {
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    for id in inputs {
        if let Some(report) = guards.child_reports.get_mut(id)
            && report.run.as_ref() == Some(run)
        {
            report.run = None;
        }
        guards.pending.remove(id);
    }
    forget_inputs(&mut guards, run, inputs);
}

fn forget_inputs(guards: &mut Guards, run: &RunId, inputs: &[InputId]) {
    if let Some(state) = guards.runs.get_mut(run) {
        state.inputs.retain(|i| !inputs.contains(i));
        state.answered.retain(|i| !inputs.contains(i));
        state.bubbles.retain(|i, _| !inputs.contains(i));
        if state.inputs.is_empty() && state.acks == 0 && state.results == 0 {
            guards.runs.remove(run);
        }
    }
}

/// Whether `goat_send_to_user` may send `kind` for a bot run now (under the fence). A bot run
/// can carry several messages (steered in), so the Part 1 "once per run per kind" becomes once
/// per message: an ack while a message of the run has no receipt. A result answers a message
/// that has none yet; once every message has one, a further result is another bubble of the
/// newest answered message, up to [MAX_RESULT_BUBBLES] each. A run with no person's message (a
/// worker's wake) sends one ack and up to [MAX_RESULT_BUBBLES] results.
pub(crate) fn may_send(host: &Host, run: &RunId, kind: NotifyKind) -> bool {
    let guards = host.inner.bot.state().guards.lock().expect("guards");
    let state = guards.runs.get(run).cloned().unwrap_or_default();
    if state.inputs.is_empty() {
        return match kind {
            NotifyKind::Ack => state.acks == 0,
            NotifyKind::Result => state.results < MAX_RESULT_BUBBLES,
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
pub(crate) fn sent(host: &Host, run: &RunId, kind: NotifyKind, text: &str) {
    let mut guards = host.inner.bot.state().guards.lock().expect("guards");
    if kind == NotifyKind::Result {
        guards
            .child_reports
            .retain(|_, r| r.run.as_ref() != Some(run));
    }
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
            next
        }
        NotifyKind::Notice | NotifyKind::Unknown(_) => return,
    };
    if let Some(id) = satisfied
        && let Some(p) = pending.get_mut(&id)
        && p.receipt.is_none()
    {
        p.receipt = Some(Source::Session);
    }
}

/// The line for a bot run that failed before it answered a message (GOAT 2: v1 has no session
/// failure line; this keeps "every message gets a receipt" without claiming work goes on).
pub const SESSION_FAILED: &str =
    "I couldn't finish that. Open my thread in GOAT to see what happened.";

/// A bot run ended (inside finish_run, under the fence, after `run.finished`): a final answer
/// still owed to a message of the run is sent as its result; a run that failed (or whose start
/// is unknown) without one says so; a run the person or the host stopped sends nothing. The
/// run's guards end either way, so no working line follows.
pub(crate) fn run_finished(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    last_answer: &str,
) {
    let state = {
        let mut guards = host.inner.bot.state().guards.lock().expect("guards");
        guards.pending.retain(|_, p| p.run.as_ref() != Some(run));
        if !last_answer.trim().is_empty() {
            guards
                .child_reports
                .retain(|_, report| report.run.as_ref() != Some(run));
        }
        guards.runs.remove(run).unwrap_or_default()
    };
    let owed = if state.inputs.is_empty() {
        state.results == 0
    } else {
        state.inputs.iter().any(|i| !state.answered.contains(i))
    };
    if !owed {
        return;
    }
    let text = final_text(state.ack.as_deref(), last_answer);
    let (text, source) = if !text.is_empty() {
        // The bot's own final answer (v1 commit source "session").
        (text, NotificationSource::Session)
    } else {
        match outcome {
            RunOutcome::Failed | RunOutcome::KnownUnknown => {
                (SESSION_FAILED.to_owned(), NotificationSource::Fixed)
            }
            // Completed with nothing to say, or stopped: no line.
            RunOutcome::Completed | RunOutcome::Interrupted | RunOutcome::Unknown(_) => return,
        }
    };
    let session_answer = source == NotificationSource::Session;
    let event = LogEvent::UserNotified(UserNotified {
        stall: None,
        run_id: Some(run.clone()),
        kind: NotifyKind::Result,
        text,
        source: Some(source),
    });
    if let Err(err) = host.append(thread, vec![event.clone()]) {
        // The run's only remaining obligation: tried again a few times, then given up loudly.
        tracing::warn!(%thread, %err, "bot result not written; retrying");
        let (host, thread, run) = (host.clone(), thread.clone(), run.clone());
        let tracker = host.clone();
        let task = tokio::spawn(async move {
            let every = host.options().bot_guards.check_every;
            for _ in 0..RESULT_RETRIES {
                tokio::time::sleep(every).await;
                match host.append(&thread, vec![event.clone()]) {
                    Ok(_) => {
                        if session_answer {
                            child_reports_stopped(&host, &run);
                        }
                        return;
                    }
                    Err(err) => tracing::warn!(%thread, %err, "bot result not written"),
                }
            }
            tracing::error!(%thread, "bot result never written");
        });
        tracker.track(&task);
    } else if session_answer {
        child_reports_stopped(host, run);
    }
}

/// How often a bot run's final line is tried again after a failed write.
const RESULT_RETRIES: usize = 12;

/// How many messages and runs the guards track now (tests).
#[doc(hidden)]
pub fn tracked(host: &Host) -> (usize, usize) {
    let guards = host.inner.bot.state().guards.lock().expect("guards");
    (guards.pending.len(), guards.runs.len())
}

/// Person messages still owed a receipt: no session line and no host line yet (tests).
pub fn owed(host: &Host) -> usize {
    let guards = host.inner.bot.state().guards.lock().expect("guards");
    guards
        .pending
        .values()
        .filter(|p| p.receipt.is_none())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host() -> (tempfile::TempDir, Host) {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let opts =
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
        let host = Host::open(
            opts,
            std::sync::Arc::new(store),
            std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        (dir, host)
    }

    fn insert_test_report(host: &Host, input: &InputId, run: &RunId) {
        host.inner
            .bot
            .state()
            .guards
            .lock()
            .unwrap()
            .child_reports
            .insert(
                input.clone(),
                ChildReport {
                    thread: ThreadId::new("thread"),
                    run: Some(run.clone()),
                    title: "worker".into(),
                    status: ChildResultStatus::Completed,
                    summary: "done".into(),
                },
            );
    }

    #[test]
    fn dropped_wake_remains_pending_and_unbound() {
        let (_dir, host) = test_host();
        let input = InputId::new("wake");
        let run = RunId::new("run");
        insert_test_report(&host, &input, &run);
        drop_inputs(&host, &run, std::slice::from_ref(&input));
        let guards = host.inner.bot.state().guards.lock().unwrap();
        assert!(guards.child_reports.contains_key(&input));
        assert!(guards.child_reports[&input].run.is_none());
    }

    #[test]
    fn final_answer_settles_new_child_after_an_earlier_result() {
        let (_dir, host) = test_host();
        let input = InputId::new("wake");
        let run = RunId::new("run");
        insert_test_report(&host, &input, &run);
        host.inner
            .bot
            .state()
            .guards
            .lock()
            .unwrap()
            .runs
            .entry(run.clone())
            .or_default()
            .results = 1;
        run_finished(
            &host,
            &ThreadId::new("thread"),
            &run,
            &RunOutcome::Completed,
            "final answer",
        );
        assert!(
            !host
                .inner
                .bot
                .state()
                .guards
                .lock()
                .unwrap()
                .child_reports
                .contains_key(&input)
        );
    }

    #[tokio::test]
    async fn worker_wake_without_human_anchor_nudges_then_notices_once() {
        let (_dir, host) = test_host();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let thread = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap()
            .session_thread_id;
        let input = InputId::new("worker-wake");
        let run = RunId::new("worker-run");
        host.append(
            &thread,
            vec![
                LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    input_id: input.clone(),
                    from: goat2_contracts::InputSource::Child {
                        thread_id: ThreadId::new("worker"),
                    },
                    mode: goat2_contracts::InputMode::Followup,
                    text: "done".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "child:worker".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![input],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: run.clone(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
        check_promise(&host, &thread, &run, "I'll check later.").await;
        let guard_run = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&thread, 0).unwrap();
                let guard_input = lines.iter().find_map(|line| match &line.event {
                    LogEvent::InputAccepted(input)
                        if input
                            .client_request_id
                            .starts_with("guard:fake-async-promise:") =>
                    {
                        Some(&input.input_id)
                    }
                    _ => None,
                });
                if let Some(id) = guard_input
                    && let Some(run) = lines.iter().find_map(|line| match &line.event {
                        LogEvent::RunStarted(started) if started.input_ids.contains(id) => {
                            Some(started.run_id.clone())
                        }
                        _ => None,
                    })
                {
                    break run;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            host.inner
                .bot
                .state()
                .guards
                .lock()
                .unwrap()
                .promise_nudged_chains
                .get(&thread)
                .is_some_and(|c| c.nudged)
        );
        check_promise(&host, &thread, &guard_run, "I'll check later.").await;
        check_promise(&host, &thread, &guard_run, "I'll check later.").await;
        let lines = host.store().read_after(&thread, 0).unwrap();
        assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("guard:fake-async-promise:"))).count(), 1);
        assert_eq!(lines.iter().filter(|l| matches!(&l.event, LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice)).count(), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn child_fallback_retries_after_a_transient_append_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(crate::test_store::Counting::open(dir.path()));
        let mut opts =
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
        opts.bot_guards.child_result_fallback_after = Duration::from_millis(100);
        opts.bot_guards.check_every = Duration::from_millis(50);
        let host = Host::open(
            opts,
            store.clone(),
            std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let thread = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap()
            .session_thread_id;
        store
            .fail_fallback_appends
            .store(1, std::sync::atomic::Ordering::SeqCst);
        let outcome = crate::core::ChildOutcome {
            child_thread_id: ThreadId::new("child"),
            child_run_id: None,
            status: ChildResultStatus::Completed,
            summary: "done".into(),
            cursor: goat2_contracts::ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 0,
            },
        };
        watch_child_report(
            &host,
            &thread,
            &outcome,
            "worker",
            &InputId::new("wake"),
            None,
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if host.store().read_after(&thread, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::UserNotified(n) if n.source == Some(NotificationSource::Fallback))) { break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("fallback retried after store recovers");
        host.shutdown().await;
    }

    #[test]
    fn child_fallback_redacts_and_clamps_title() {
        let secret = "ghp_abcdefghijklmnopqrstuvwxyz1234567890ABCD";
        let title = format!("{secret} {}", "가".repeat(150));
        let text = format_child_fallback(&title, &ChildResultStatus::Completed, "done");
        assert!(!text.contains(secret), "{text}");
        assert!(text.chars().count() <= 80 + " finished: done".chars().count());
    }

    #[test]
    fn nudge_is_stale_after_a_new_human_was_already_consumed() {
        let run = RunId::new("old");
        let finished = LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: run.clone(),
            outcome: RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        });
        let human = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: InputId::new("human-new"),
            from: goat2_contracts::InputSource::User,
            mode: goat2_contracts::InputMode::Followup,
            text: "new".into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: "new".into(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
        });
        let lines = vec![
            goat2_contracts::LogLine::new(1, "2026-01-01T00:00:00Z", finished),
            goat2_contracts::LogLine::new(2, "2026-01-01T00:00:00Z", human),
        ];
        assert!(stale_promise_nudge(&lines, &run, false));
    }

    #[test]
    fn promise_chain_nudges_once_then_notices_once() {
        let mut chain = ChainState::new(InputId::new("human"));
        assert_eq!(chain.violation(), PromiseAction::Nudge);
        assert_eq!(chain.violation(), PromiseAction::Notice);
        assert_eq!(chain.violation(), PromiseAction::None);
    }

    #[test]
    fn child_fallback_redacts_and_clamps_summary() {
        let secret = "ghp_abcdefghijklmnopqrstuvwxyz1234567890ABCD";
        let summary = format!("{secret} {}", "가".repeat(300));
        let text = format_child_fallback(
            "Worker",
            &goat2_contracts::ChildResultStatus::Completed,
            &summary,
        );
        assert!(text.starts_with("Worker finished: "));
        assert!(!text.contains(secret));
        assert!(text.ends_with('…'));
        assert!(text.chars().count() <= "Worker finished: ".chars().count() + 240);
    }

    #[test]
    fn final_text_drops_a_repeated_ack() {
        assert_eq!(
            final_text(Some("Checking the tests."), "Checking the tests. All pass."),
            "All pass."
        );
        assert_eq!(
            final_text(Some("Checking"), "Checking-in done"),
            "Checking-in done"
        );
        assert_eq!(final_text(None, "  done "), "done");
        assert_eq!(final_text(Some("Done."), "Done."), "");
    }

    #[test]
    fn progress_lines() {
        assert_eq!(progress_line(&Progress::Composing), None);
        assert_eq!(progress_line(&Progress::Answering), None);
        assert_eq!(
            progress_line(&Progress::Working(vec![Step::Checks])).unwrap(),
            "Still on it. So far I've run a few checks. I'll reply here when it's done."
        );
        assert_eq!(
            progress_line(&Progress::Working(vec![
                Step::WebSearch,
                Step::Lookups,
                Step::Helper
            ]))
            .unwrap(),
            "Still on it. So far I've searched the web, looked a few things up and asked a helper to pitch in. I'll reply here when it's done."
        );
        assert!(
            progress_line(&Progress::Queued)
                .unwrap()
                .contains("finish the one before")
        );
    }

    /// The 20 s line is written for the person: it says what kind of work is going on, never the
    /// raw command, tool name, path or search text the session used (argv can hold secrets).
    #[test]
    fn the_20s_line_is_plain_words_without_raw_commands_tools_or_paths() {
        let bodies = [
            TurnItemBody::CommandExecution {
                input: "curl -H 'Authorization: Bearer sk-SECRET123' https://internal.example/x"
                    .into(),
                command_actions: None,
                output: None,
                output_omitted: None,
                output_indicates_failure: None,
                exit_code: Some(0),
            },
            TurnItemBody::DynamicTool {
                tool_name: Some("mcp__goat__goat_call".into()),
                input: serde_json::json!({"path": "/Users/jun/.ssh/config"}),
                output: None,
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            },
            TurnItemBody::WebSearch {
                patterns: Some(vec!["jun private diagnosis".into()]),
                results: None,
            },
        ];
        let steps = bodies.iter().filter_map(work_step).collect::<Vec<_>>();
        let line = progress_line(&Progress::Working(steps)).expect("a working line");
        for raw in [
            "curl",
            "sk-SECRET123",
            "Bearer",
            "internal.example",
            "goat_call",
            "mcp__",
            ".ssh",
            "/Users",
            "diagnosis",
            "ran ",
            "called ",
        ] {
            assert!(!line.contains(raw), "{raw:?} leaked into {line:?}");
        }
        assert!(line.starts_with("Still on it"), "{line}");
        assert!(line.contains("searched the web"), "{line}");
        assert!(line.ends_with('.'), "{line}");
    }

    /// A session that handed the work to a worker (goat_call task.create, or the listed
    /// thread.start tool) is told as delegated, not as lookups, and the line says the worker
    /// reports back. The task text, the tool names and the path never reach the person.
    #[test]
    fn the_20s_line_says_a_worker_has_the_work_once_it_is_delegated() {
        let tool = |name: &str, input: serde_json::Value| TurnItemBody::DynamicTool {
            tool_name: Some(name.into()),
            input,
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        };
        let delegated = [
            tool(
                "mcp__goat__goat_call",
                serde_json::json!({"path": "task.create"}),
            ),
            tool(
                "goat.goat_call",
                serde_json::json!({"path": "thread.start"}),
            ),
            tool("mcp__goat__goat_task_create", serde_json::Value::Null),
            tool("goat.goat_thread_start", serde_json::Value::Null),
        ];
        for body in &delegated {
            assert_eq!(work_step(body), Some(Step::Delegated), "{body:?}");
        }
        // A plain lookup and the reply tool stay what they were.
        assert_eq!(
            work_step(&tool(
                "mcp__goat__goat_call",
                serde_json::json!({"path": "thread.list"})
            )),
            Some(Step::Lookups)
        );
        assert_eq!(
            work_step(&tool(
                "mcp__goat__goat_send_to_user",
                serde_json::Value::Null
            )),
            None
        );
        assert_eq!(
            work_step(&tool(
                "mcp__goat__goat_call",
                serde_json::json!({"path": "user.send"})
            )),
            None
        );
        let line = progress_line(&Progress::Working(vec![Step::WebSearch, Step::Delegated]))
            .expect("a working line");
        assert_eq!(
            line,
            "Still on it. So far I've searched the web and handed the longer part to a worker. I'll reply here when it reports back."
        );
        for raw in ["task.create", "thread.start", "goat_", "mcp__", "path"] {
            assert!(!line.contains(raw), "{raw:?} leaked into {line:?}");
        }
        assert!(!line.to_lowercase().contains("stuck"), "{line}");
    }

    #[tokio::test]
    async fn immediate_intent_nudges_once_ignoring_user_send_and_skips_fast_tier() {
        let (_dir, host) = test_host();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let thread = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap()
            .session_thread_id;

        // 1. Fast-tier run: never nudges even if reply contains an immediate-intent phrase.
        let fast_in = InputId::new("in-fast");
        let fast_run = RunId::new("run-fast");
        host.append(
            &thread,
            vec![
                LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    input_id: fast_in.clone(),
                    from: goat2_contracts::InputSource::User,
                    mode: goat2_contracts::InputMode::Followup,
                    text: "파일 수정해줘".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "ui-fast".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: fast_run.clone(),
                    input_ids: vec![fast_in.clone()],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                    input_id: fast_in,
                    run_id: fast_run.clone(),
                    delivered_as: goat2_contracts::DeliveredAs::Turn,
                    outcome: goat2_contracts::DeliveryOutcome::Accepted,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: fast_run.clone(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
        mark_fast_tier(&host, &fast_run);
        check_promise(&host, &thread, &fast_run, "파일에 추가할게.").await;
        let lines_after_fast = host.store().read_after(&thread, 0).unwrap();
        assert!(!lines_after_fast.iter().any(|l| matches!(
            &l.event,
            LogEvent::InputAccepted(i) if i.client_request_id.starts_with("guard:fake-async-promise:")
        )));

        // 2. Standard work turn with ONLY a goat_call {path: "user.send"} ack -> nudges with
        // immediate-intent wording (not background-work wording).
        let work_in = InputId::new("in-work");
        let work_run = RunId::new("run-work");
        host.append(
            &thread,
            vec![
                LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    input_id: work_in.clone(),
                    from: goat2_contracts::InputSource::User,
                    mode: goat2_contracts::InputMode::Followup,
                    text: "아니 출처 고트 대화를 써달라고".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "ui-work".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: work_run.clone(),
                    input_ids: vec![work_in.clone()],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                    input_id: work_in,
                    run_id: work_run.clone(),
                    delivered_as: goat2_contracts::DeliveredAs::Turn,
                    outcome: goat2_contracts::DeliveryOutcome::Accepted,
                }),
                LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                    run_id: work_run.clone(),
                    blob: None,
                    engine_locator: None,
                    item: goat2_contracts::TurnItem {
                        id: goat2_contracts::ItemId::new("it-ack"),
                        thread_id: thread.clone(),
                        run_id: Some(work_run.clone()),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 1,
                        status: goat2_contracts::TurnItemStatus::Completed,
                        title: None,
                        started_at: None,
                        updated_at: "2026-12-09T00:00:00Z".into(),
                        completed_at: None,
                        body: TurnItemBody::DynamicTool {
                            tool_name: Some("goat_call".into()),
                            input: serde_json::json!({"path": "user.send"}),
                            output: None,
                            output_omitted: None,
                            tool_summary: None,
                            output_meta: None,
                        },
                    },
                })),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: work_run.clone(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
        check_promise(
            &host,
            &thread,
            &work_run,
            "각 대화 사례에 원본 GOAT 스레드 링크를 직접 표기할게.",
        )
        .await;
        let nudge_text = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&thread, 0).unwrap();
                if let Some(found) = lines.iter().find_map(|line| match &line.event {
                    LogEvent::InputAccepted(input)
                        if input.client_request_id
                            == format!("guard:fake-async-promise:{work_run}") =>
                    {
                        Some(input.text.clone())
                    }
                    _ => None,
                }) {
                    break found;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("immediate-intent nudge enqueued");
        assert!(nudge_text.contains("owed edit or lookup now"));
        assert!(!nudge_text.contains("pull_request.watch"));
        host.shutdown().await;
    }
}
