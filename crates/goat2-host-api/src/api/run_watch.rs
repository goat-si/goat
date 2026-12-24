//! Waiting on a thread's run by watching its log lines: `thread.wait` on a thread the caller does
//! not own only watches it (docs/lanes/MCP-T3.md section 1), so the host needs which run is awaited
//! and the reply, apart from the waiter path a parent uses for its own children.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    AssistantDelivery, AssistantMessagePhase, DeliveryOutcome, InputId, LogEvent, LogLine,
    RequestId, RequestKind, RequestOutcome, RunFinished, RunId, RunOutcome,
    THREAD_REPLY_TEXT_MAX_CHARS, ThreadId, ThreadRepliesNeedsHuman, ThreadRepliesSnapshot,
    ThreadReplyOutcome, ThreadReplyWait, TurnItemBody, account_move,
};
use serde_json::{Value, json};

/// The awaited run: the one the caller pinned, else the active one, else the next one to start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunWatch {
    pub run: Option<RunId>,
}

impl RunWatch {
    pub fn new(run: Option<RunId>) -> Self {
        Self { run }
    }

    /// Feeds one live line and returns the awaited run's finish. With no run pinned yet, the first
    /// run that starts becomes the awaited one; a finish with no run pinned is the awaited one.
    pub fn line(&mut self, event: &LogEvent) -> Option<RunFinished> {
        match event {
            LogEvent::RunStarted(started) if self.run.is_none() => {
                self.run = Some(started.run_id.clone());
                None
            }
            LogEvent::RunFinished(f) if self.run.as_ref().is_none_or(|r| r == &f.run_id) => {
                // Moved to another account: its work goes on in the next run.
                if account_move::ended(f) {
                    self.run = None;
                    return None;
                }
                Some(f.clone())
            }
            _ => None,
        }
    }

    /// The awaited run's finish in a thread's log, when a run is pinned and it has finished: for a
    /// finish written before the watch began or dropped by a lagging broadcast.
    pub fn in_log(&self, lines: Vec<LogLine>) -> Option<RunFinished> {
        let mut watch = self.clone();
        watch.run.as_ref()?;
        let mut started = false;
        lines.into_iter().find_map(|line| {
            // Runs before the awaited one never stand in for it, also once a move cleared the pin.
            started |= matches!(&line.event, LogEvent::RunStarted(s) if Some(&s.run_id) == self.run.as_ref())
                || matches!(&line.event, LogEvent::RunFinished(f) if Some(&f.run_id) == self.run.as_ref());
            started.then(|| watch.line(&line.event)).flatten()
        })
    }
}

/// The `thread.wait` reply for a watched thread: `Some(Some(_))` its run finished, `Some(None)` it is
/// idle, `None` the wait timed out while it still runs.
pub fn run_watch_reply(
    target: &ThreadId,
    ended: Option<Option<RunFinished>>,
    card: Option<Value>,
) -> Value {
    match ended {
        Some(Some(f)) => json!({
            "released": "completed",
            "runId": f.run_id,
            "outcome": f.outcome,
            "card": card,
        }),
        Some(None) => json!({ "released": "idle", "card": card }),
        None => json!({
            "released": "timeout",
            "waitTimedOut": true,
            "threadId": target,
            "next": "Still running: read it later with thread.read; waiting again in a loop is polling.",
        }),
    }
}

/// What a reply wait resolved on ([ReplyWatch::feed]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyEnd {
    /// The awaited run finished on line `seq`.
    Finished {
        run_id: RunId,
        outcome: RunOutcome,
        reason: Option<String>,
        seq: u64,
    },
    /// The followed input never runs: cancelled from the queue or refused by the engine.
    InputDropped { reason: &'static str, seq: u64 },
}

/// The final assistant message of one run seen so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyItem {
    pub seq: u64,
    pub text: String,
    /// The line keeps only the start of the body (the rest moved to a blob).
    pub cut: bool,
}

/// Follows a thread's log for the reply to a send (docs/lanes/goat2_mcp_reply_delivery.md S1): the first
/// run end after `after_seq`, or, with an input, the end of the run that consumed it. Fed every line in
/// order from the start of the log (the run that carries the input, its requests and its messages may
/// come before `after_seq`); only a run end or a dropped input after `after_seq` resolves it. GOAT 1's
/// CLI waits the same way for the run of its own message (apps/server/src/cli/thread.ts:578-652
/// @916b5ccc1b2), so another caller's message cannot stand in for the reply.
///
/// With an input it follows the thread fold's rules for that input (goat2-thread-store fold.rs
/// `input.delivered`, `run.finished`, `request.resolved`): a run consumes it only once the run reached
/// the engine (or the engine accepted the steer); an unknown delivery, a run that never reached the
/// engine, or a steer still in its send window when its run ends holds it for a person to resend or
/// drop, and only a resend lets a later run carry it.
#[derive(Debug, Clone, Default)]
pub struct ReplyWatch {
    after_seq: u64,
    input: Option<InputId>,
    /// The run the input went into as a turn, or whose steer the engine accepted.
    run: Option<RunId>,
    /// A steer of the input sent into this run and not answered yet.
    steering: Option<RunId>,
    /// The run whose resend request holds the input.
    held: Option<RunId>,
    /// The thread's active run.
    active: Option<RunId>,
    /// Runs that reached the engine (accepted, an item, or an engine request).
    reached: HashSet<RunId>,
    /// Open requests (open until `request.resolved`, as in the fold).
    open: Vec<OpenRequest>,
    /// Per run not yet finished: the best answer and the last message of any kind.
    replies: HashMap<RunId, (Option<ReplyItem>, Option<ReplyItem>)>,
    finished: HashSet<RunId>,
    last_seq: u64,
}

#[derive(Debug, Clone)]
struct OpenRequest {
    id: RequestId,
    run: Option<RunId>,
    resend: bool,
    seq: u64,
}

impl ReplyWatch {
    pub fn new(after_seq: u64, input: Option<InputId>) -> Self {
        Self {
            after_seq,
            input,
            ..Self::default()
        }
    }

    /// The highest line seen.
    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    /// Feeds the next line; lines at or below [Self::last_seq] are ignored (a live line the log
    /// read already held).
    pub fn feed(&mut self, line: &LogLine) -> Option<ReplyEnd> {
        if line.seq <= self.last_seq {
            return None;
        }
        self.last_seq = line.seq;
        let after = line.seq > self.after_seq;
        let input = self.input.clone();
        let mine = |id: &InputId| input.as_ref() == Some(id);
        match &line.event {
            LogEvent::RunStarted(s) => {
                self.active = Some(s.run_id.clone());
                if s.input_ids.iter().any(mine) {
                    self.run = Some(s.run_id.clone());
                    self.held = None;
                    self.steering = None;
                }
            }
            LogEvent::RunAccepted(a) => {
                self.reached.insert(a.run_id.clone());
            }
            LogEvent::InputSteering(s) if mine(&s.input_id) => {
                self.steering = Some(s.run_id.clone());
            }
            LogEvent::InputDelivered(d) if mine(&d.input_id) => match &d.outcome {
                DeliveryOutcome::Accepted => {
                    self.reached.insert(d.run_id.clone());
                    self.run = Some(d.run_id.clone());
                    self.steering = None;
                }
                // Declined (a steer in its send window, a cancelled accepted steer, or a turn): the
                // input goes back to the queue and the run it was in is not its reply
                // (fold.rs input.delivered declined).
                DeliveryOutcome::Declined => {
                    self.steering = None;
                    if self.run.as_ref() == Some(&d.run_id) {
                        self.run = None;
                    }
                }
                DeliveryOutcome::Refused => {
                    self.steering = None;
                    if after {
                        return Some(ReplyEnd::InputDropped {
                            reason: "the engine refused the message, so it never ran",
                            seq: line.seq,
                        });
                    }
                }
                // Maybe delivered: held for a person to resend or drop, never attributed to the
                // run (fold.rs: KnownUnknown moves it to the run's held inputs).
                DeliveryOutcome::KnownUnknown | DeliveryOutcome::Unknown(_) => {
                    self.held = Some(d.run_id.clone());
                    self.steering = None;
                    if self.run.as_ref() == Some(&d.run_id) {
                        self.run = None;
                    }
                }
            },
            LogEvent::InputChanged(c)
                if mine(&c.input_id) && c.cancelled == Some(true) && after =>
            {
                return Some(ReplyEnd::InputDropped {
                    reason: "the message was cancelled before it ran",
                    seq: line.seq,
                });
            }
            LogEvent::ItemCompleted(i) if !self.finished.contains(&i.run_id) => {
                self.reached.insert(i.run_id.clone());
                if let TurnItemBody::AssistantMessage {
                    text,
                    phase,
                    delivery,
                    ..
                } = &i.item.body
                {
                    let item = ReplyItem {
                        seq: line.seq,
                        text: text.clone(),
                        cut: i.blob.is_some(),
                    };
                    let slot = self.replies.entry(i.run_id.clone()).or_default();
                    // The run's answer: not commentary and not an async mid-turn message, else the
                    // last message of any kind.
                    if phase.as_ref() != Some(&AssistantMessagePhase::Commentary)
                        && delivery.as_ref() != Some(&AssistantDelivery::Async)
                    {
                        slot.0 = Some(item.clone());
                    }
                    slot.1 = Some(item);
                }
            }
            LogEvent::RequestOpened(r) => {
                let resend = r.kind == RequestKind::Resend;
                if let Some(run) = r.run_id.as_ref().filter(|_| !resend) {
                    self.reached.insert(run.clone());
                }
                // Restart settlement can reopen a request with the same id: one entry, as in the
                // fold (fold.rs request.opened).
                if !self.open.iter().any(|o| o.id == r.request_id) {
                    self.open.push(OpenRequest {
                        id: r.request_id.clone(),
                        run: r.run_id.clone(),
                        resend,
                        seq: line.seq,
                    });
                }
            }
            LogEvent::RequestResolved(r) => {
                let closed = self
                    .open
                    .iter()
                    .position(|o| o.id == r.request_id)
                    .map(|i| self.open.remove(i));
                self.open.retain(|o| o.id != r.request_id);
                if let Some(closed) = closed
                    && closed.resend
                    && self.held.is_some()
                    && closed.run == self.held
                {
                    self.held = None;
                    if r.outcome != RequestOutcome::Resend && after {
                        return Some(ReplyEnd::InputDropped {
                            reason: "the message was held and then dropped instead of resent",
                            seq: line.seq,
                        });
                    }
                }
            }
            LogEvent::RunFinished(f) => {
                if self.active.as_ref() == Some(&f.run_id) {
                    self.active = None;
                }
                let awaited = match &self.input {
                    None => true,
                    // A steer still in its send window when its run ends is held.
                    Some(_) if self.steering.as_ref() == Some(&f.run_id) => {
                        self.steering = None;
                        self.held = Some(f.run_id.clone());
                        false
                    }
                    Some(_) if self.run.as_ref() == Some(&f.run_id) => {
                        if self.reached.contains(&f.run_id) {
                            true
                        } else {
                            // Nothing reached the engine: held when the run ended unknown or
                            // with a resend request, else queued for a later run.
                            self.run = None;
                            let resend_open = self
                                .open
                                .iter()
                                .any(|o| o.resend && o.run.as_ref() == Some(&f.run_id));
                            if resend_open
                                || matches!(
                                    f.outcome,
                                    RunOutcome::KnownUnknown | RunOutcome::Unknown(_)
                                )
                            {
                                self.held = Some(f.run_id.clone());
                            }
                            false
                        }
                    }
                    Some(_) => false,
                };
                if awaited && account_move::ended(f) {
                    // Moved to another account: the reply is the one of the message that carries the work on.
                    if self.input.is_some() {
                        self.input = Some(account_move::continue_input_id(&f.run_id));
                        self.run = None;
                    }
                } else if after && awaited {
                    return Some(ReplyEnd::Finished {
                        run_id: f.run_id.clone(),
                        outcome: f.outcome.clone(),
                        reason: f.reason.clone(),
                        seq: line.seq,
                    });
                }
                self.replies.remove(&f.run_id);
                self.finished.insert(f.run_id.clone());
            }
            _ => {}
        }
        None
    }

    /// The open request the reply waits on, if any. With an input: one on the run that carries
    /// it; while it is held, its resend request; while it waits in the queue (or in a steer's
    /// send window), one on the active run it waits behind or any resend request, which holds the
    /// whole queue (GOAT 1 thread.ts:589-604). Without an input: one on the active run, or a
    /// resend request.
    pub fn needs_human(&self) -> Option<(&RequestId, Option<&RunId>, u64)> {
        let on = |run: &Option<RunId>, o: &OpenRequest| run.is_some() && &o.run == run;
        self.open
            .iter()
            .find(|o| match (&self.input, &self.run, &self.held) {
                (Some(_), Some(_), _) => on(&self.run, o),
                (Some(_), None, Some(_)) => o.resend && o.run == self.held,
                _ => o.resend || on(&self.active, o) || on(&self.steering, o),
            })
            .map(|o| (&o.id, o.run.as_ref(), o.seq))
    }

    /// The final assistant message of `run` so far.
    pub fn reply_of(&self, run: &RunId) -> Option<&ReplyItem> {
        let (best, any) = self.replies.get(run)?;
        best.as_ref().or(any.as_ref())
    }

    /// The wire answer for how the wait stopped.
    pub fn result(
        &self,
        thread_id: &ThreadId,
        state: ReplyWaitState,
        return_reply: bool,
    ) -> ThreadReplyWait {
        let mut out = ThreadReplyWait {
            thread_id: thread_id.clone(),
            outcome: ThreadReplyOutcome::StillRunning,
            run_id: self.run.clone(),
            run_outcome: None,
            input_id: self.input.clone(),
            request_id: None,
            reply_seq: None,
            reply_text: None,
            reply_truncated: None,
            next_after_seq: self.after_seq,
            reason: None,
            host: None,
        };
        match state {
            ReplyWaitState::End(ReplyEnd::Finished {
                run_id,
                outcome,
                reason,
                seq,
            }) => {
                out.outcome = if outcome == RunOutcome::Completed {
                    ThreadReplyOutcome::Replied
                } else {
                    ThreadReplyOutcome::Failed
                };
                if let Some(item) = self.reply_of(&run_id) {
                    out.reply_seq = Some(item.seq);
                    if return_reply {
                        let (text, cut) = clamp_reply(&item.text);
                        out.reply_text = Some(text);
                        out.reply_truncated = (cut || item.cut).then_some(true);
                    }
                }
                out.run_id = Some(run_id);
                out.run_outcome = Some(outcome);
                out.reason = reason;
                out.next_after_seq = seq;
            }
            ReplyWaitState::End(ReplyEnd::InputDropped { reason, seq }) => {
                out.outcome = ThreadReplyOutcome::Failed;
                out.reason = Some(reason.to_owned());
                out.next_after_seq = seq;
            }
            ReplyWaitState::NeedsHuman => {
                if let Some((request, run, seq)) = self.needs_human() {
                    out.outcome = ThreadReplyOutcome::NeedsHuman;
                    out.request_id = Some(request.clone());
                    out.run_id = run.cloned().or(out.run_id);
                    out.next_after_seq = self.after_seq.max(seq);
                }
            }
            ReplyWaitState::Idle => {
                out.outcome = ThreadReplyOutcome::Idle;
                out.next_after_seq = self.after_seq.max(self.last_seq);
            }
            ReplyWaitState::TimedOut => {}
        }
        out
    }
}

/// How a reply wait stopped, for [ReplyWatch::result].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyWaitState {
    End(ReplyEnd),
    /// [ReplyWatch::needs_human] holds a request.
    NeedsHuman,
    /// Nothing runs or waits on the thread.
    Idle,
    TimedOut,
}

/// The reply cut to [THREAD_REPLY_TEXT_MAX_CHARS] characters, and whether it was cut.
fn clamp_reply(text: &str) -> (String, bool) {
    match text.char_indices().nth(THREAD_REPLY_TEXT_MAX_CHARS) {
        Some((at, _)) => (text[..at].to_owned(), true),
        None => (text.to_owned(), false),
    }
}

/// Where a thread's replies stand, for `resources/read goat://threads/<id>/replies`
/// (docs/lanes/goat2_mcp_reply_delivery.md S2), from its whole log: the latest run end with its final
/// answer, and the request a reply waits on, by [ReplyWatch]'s rules.
pub fn replies_snapshot(
    thread_id: &ThreadId,
    lines: &[LogLine],
    running: bool,
) -> ThreadRepliesSnapshot {
    let last_seq = lines.last().map_or(0, |l| l.seq);
    let last_reply = lines
        .iter()
        .rev()
        .find(|l| matches!(l.event, LogEvent::RunFinished(_)))
        .and_then(|finish| {
            let mut watch = ReplyWatch::new(finish.seq.saturating_sub(1), None);
            let end = lines.iter().find_map(|l| watch.feed(l))?;
            Some(watch.result(thread_id, ReplyWaitState::End(end), true))
        });
    let mut watch = ReplyWatch::new(last_seq, None);
    for line in lines {
        watch.feed(line);
    }
    let needs_human = watch
        .needs_human()
        .map(|(request_id, run_id, _)| ThreadRepliesNeedsHuman {
            request_id: request_id.clone(),
            run_id: run_id.cloned(),
        });
    ThreadRepliesSnapshot {
        thread_id: thread_id.clone(),
        last_seq,
        running,
        last_reply,
        needs_human,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(value: Value) -> LogEvent {
        serde_json::from_value(value).expect("log event")
    }
    fn started(run: &str) -> LogEvent {
        event(json!({"type": "run.started", "runId": run, "inputIds": [], "generation": 1}))
    }
    fn finished(run: &str) -> LogEvent {
        event(json!({"type": "run.finished", "runId": run, "outcome": "completed"}))
    }

    fn line(seq: u64, value: Value) -> LogLine {
        LogLine::new(seq, "2026-12-05T00:00:00Z", event(value))
    }
    fn run_started(seq: u64, run: &str, inputs: &[&str]) -> LogLine {
        line(
            seq,
            json!({"type": "run.started", "runId": run, "inputIds": inputs, "generation": 1}),
        )
    }
    fn run_finished(seq: u64, run: &str, outcome: &str) -> LogLine {
        line(
            seq,
            json!({"type": "run.finished", "runId": run, "outcome": outcome}),
        )
    }
    fn said(seq: u64, run: &str, text: &str, phase: Option<&str>) -> LogLine {
        let mut item = json!({"id": format!("i{seq}"), "messageId": format!("m{seq}"), "threadId": "t",
            "ordinal": seq, "status": "completed", "streaming": false, "text": text,
            "type": "assistant_message", "updatedAt": "2026-12-05T00:00:00Z", "runId": run,
            "completedAt": null, "nativeItemRef": null, "parentItemId": null, "providerThreadId": null,
            "providerTurnId": null, "startedAt": null, "title": null});
        if let Some(phase) = phase {
            item["phase"] = json!(phase);
        }
        line(
            seq,
            json!({"type": "item.completed", "runId": run, "item": item, "engineLocator": null}),
        )
    }
    fn opened(seq: u64, request: &str, run: &str) -> LogLine {
        line(
            seq,
            json!({"type": "request.opened", "requestId": request, "runId": run, "itemId": null,
            "kind": "decision", "summary": "Which one?"}),
        )
    }
    fn resolved(seq: u64, request: &str) -> LogLine {
        line(
            seq,
            json!({"type": "request.resolved", "requestId": request, "outcome": "decided", "optionId": "yes"}),
        )
    }
    fn feed_all(watch: &mut ReplyWatch, lines: &[LogLine]) -> Option<ReplyEnd> {
        lines.iter().find_map(|l| watch.feed(l))
    }

    /// Another caller's run is in front of mine: with my inputId only my run's end and its final
    /// answer count; without it the first run end after afterSeq does (GOAT 1 thread.ts:578-652).
    #[test]
    fn a_reply_wait_with_an_input_returns_the_reply_to_that_input_only() {
        let log = vec![
            run_started(1, "r1", &["other"]),
            said(2, "r1", "other, early", None),
            line(
                3,
                json!({"type": "input.accepted", "inputId": "mine", "from": {"kind": "system"}, "mode": "followup",
                "text": "hi", "clientRequestId": "k"}),
            ),
            said(4, "r1", "other, final", None),
            run_finished(5, "r1", "completed"),
            run_started(6, "r2", &["mine"]),
            said(7, "r2", "my answer", None),
            said(8, "r2", "thinking aloud", Some("commentary")),
            run_finished(9, "r2", "completed"),
        ];
        let thread = ThreadId::new("t");
        let mut mine = ReplyWatch::new(2, Some(InputId::new("mine")));
        let end = feed_all(&mut mine, &log).expect("my run ends");
        assert_eq!(
            end,
            ReplyEnd::Finished {
                run_id: RunId::new("r2"),
                outcome: RunOutcome::Completed,
                reason: None,
                seq: 9
            }
        );
        let out = mine.result(&thread, ReplyWaitState::End(end), true);
        assert_eq!(out.outcome, ThreadReplyOutcome::Replied);
        assert_eq!(out.run_id, Some(RunId::new("r2")));
        assert_eq!(out.reply_seq, Some(7));
        assert_eq!(out.reply_text.as_deref(), Some("my answer"));
        assert_eq!(out.reply_truncated, None);
        assert_eq!(out.next_after_seq, 9);
        assert_eq!(out.input_id, Some(InputId::new("mine")));

        let mut any = ReplyWatch::new(2, None);
        let end = feed_all(&mut any, &log).expect("first run end");
        let out = any.result(&thread, ReplyWaitState::End(end), false);
        assert_eq!(out.run_id, Some(RunId::new("r1")));
        assert_eq!(out.reply_seq, Some(4));
        assert_eq!(
            out.reply_text, None,
            "returnReply false leaves the text out"
        );
        assert_eq!(out.next_after_seq, 5);

        // Waiting again after that run end finds the next one.
        let mut next = ReplyWatch::new(out.next_after_seq, None);
        let end = feed_all(&mut next, &log).expect("next run end");
        assert!(matches!(end, ReplyEnd::Finished { seq: 9, .. }));
    }

    #[test]
    fn a_steered_input_follows_the_run_it_went_into_and_a_declined_steer_waits_for_its_turn() {
        let thread = ThreadId::new("t");
        let mut steered = ReplyWatch::new(1, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["other"]),
            line(
                2,
                json!({"type": "input.steering", "inputId": "mine", "runId": "r1"}),
            ),
            line(
                3,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "steer", "outcome": "accepted"}),
            ),
            said(4, "r1", "both answered", None),
            run_finished(5, "r1", "interrupted"),
        ];
        let end = feed_all(&mut steered, &log).expect("steered run ends");
        let out = steered.result(&thread, ReplyWaitState::End(end), true);
        assert_eq!(out.outcome, ThreadReplyOutcome::Failed);
        assert_eq!(out.run_outcome, Some(RunOutcome::Interrupted));
        assert_eq!(out.reply_text.as_deref(), Some("both answered"));

        let mut declined = ReplyWatch::new(1, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["other"]),
            line(
                2,
                json!({"type": "input.steering", "inputId": "mine", "runId": "r1"}),
            ),
            line(
                3,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "steer", "outcome": "declined"}),
            ),
            run_finished(4, "r1", "completed"),
            run_started(5, "r2", &["mine"]),
            said(6, "r2", "later answer", None),
            run_finished(7, "r2", "completed"),
        ];
        let end = feed_all(&mut declined, &log).expect("its own turn ends");
        assert!(matches!(&end, ReplyEnd::Finished { run_id, .. } if run_id == &RunId::new("r2")));
    }

    fn resend_opened(seq: u64, run: &str) -> LogLine {
        line(
            seq,
            json!({"type": "request.opened", "requestId": format!("resend:{run}"), "runId": run,
            "itemId": null, "kind": "resend", "summary": "Resend or drop it?"}),
        )
    }
    fn resend_resolved(seq: u64, run: &str, outcome: &str) -> LogLine {
        line(
            seq,
            json!({"type": "request.resolved", "requestId": format!("resend:{run}"), "outcome": outcome}),
        )
    }

    /// Review round 1 P1: a steer the engine may or may not have taken (input.delivered unknown)
    /// is held for a person, so the run it was sent into is another sender's, never this input's
    /// reply; a resend lets a later run carry it, a drop ends the wait.
    #[test]
    fn an_unknown_steer_is_held_until_a_person_resends_or_drops_it() {
        let thread = ThreadId::new("t");
        let held = vec![
            run_started(1, "r1", &["other"]),
            line(
                2,
                json!({"type": "input.steering", "inputId": "mine", "runId": "r1"}),
            ),
            line(
                3,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "steer", "outcome": "unknown"}),
            ),
            resend_opened(4, "r1"),
            said(5, "r1", "the other sender's answer", None),
            run_finished(6, "r1", "completed"),
        ];
        let mut watch = ReplyWatch::new(1, Some(InputId::new("mine")));
        assert_eq!(
            feed_all(&mut watch, &held),
            None,
            "the other run is not this input's reply"
        );
        let (request, _, _) = watch.needs_human().expect("its resend request");
        assert_eq!(request.as_str(), "resend:r1");
        let out = watch.result(&thread, ReplyWaitState::NeedsHuman, true);
        assert_eq!(out.outcome, ThreadReplyOutcome::NeedsHuman);
        assert_eq!(out.reply_text, None);

        let mut resent = watch.clone();
        let end = feed_all(
            &mut resent,
            &[
                resend_resolved(7, "r1", "resend"),
                run_started(8, "r2", &["mine"]),
                said(9, "r2", "my answer", None),
                run_finished(10, "r2", "completed"),
            ],
        )
        .expect("the resent run ends");
        let out = resent.result(&thread, ReplyWaitState::End(end), true);
        assert_eq!(out.reply_text.as_deref(), Some("my answer"));

        let mut dropped = watch;
        let end = feed_all(&mut dropped, &[resend_resolved(7, "r1", "dropped")]).expect("dropped");
        assert!(
            matches!(end, ReplyEnd::InputDropped { seq: 7, .. }),
            "{end:?}"
        );
    }

    /// A run that never reached the engine does not consume its inputs: with a resend request (or
    /// an unknown end) they are held, else they wait in the queue for a later run (fold.rs).
    #[test]
    fn a_run_that_never_reached_the_engine_is_not_the_reply() {
        let mut held = ReplyWatch::new(0, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["mine"]),
            resend_opened(2, "r1"),
            run_finished(3, "r1", "failed"),
        ];
        assert_eq!(feed_all(&mut held, &log), None);
        assert!(
            held.needs_human()
                .is_some_and(|(id, _, _)| id.as_str() == "resend:r1")
        );

        let mut queued = ReplyWatch::new(0, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["mine"]),
            run_finished(2, "r1", "failed"),
            run_started(3, "r2", &["mine"]),
            line(
                4,
                json!({"type": "run.accepted", "runId": "r2", "engineTurnRef": {"driver": "codex", "id": "t2"}}),
            ),
            run_finished(5, "r2", "completed"),
        ];
        let end = feed_all(&mut queued, &log).expect("the later run consumes it");
        assert!(
            matches!(&end, ReplyEnd::Finished { run_id, seq: 5, .. } if run_id == &RunId::new("r2"))
        );

        // A steer still in its send window when its run ends is held, not delivered.
        let mut pending = ReplyWatch::new(0, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["other"]),
            line(
                2,
                json!({"type": "input.steering", "inputId": "mine", "runId": "r1"}),
            ),
            said(3, "r1", "other answer", None),
            run_finished(4, "r1", "completed"),
        ];
        assert_eq!(feed_all(&mut pending, &log), None);
    }

    /// Review round 2 P1: a delivery the engine declines (a cancelled accepted steer, or a declined
    /// turn) sends the input back to the queue (fold.rs input.delivered declined), so the run it
    /// was in is not its reply; the later run that takes it is.
    #[test]
    fn a_declined_delivery_waits_for_the_run_that_takes_the_input_later() {
        let steer = vec![
            run_started(1, "r1", &["other"]),
            line(
                2,
                json!({"type": "input.steering", "inputId": "mine", "runId": "r1"}),
            ),
            line(
                3,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "steer", "outcome": "accepted"}),
            ),
            line(
                4,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "steer", "outcome": "declined"}),
            ),
            said(5, "r1", "the other sender's answer", None),
            run_finished(6, "r1", "completed"),
        ];
        let turn = vec![
            run_started(1, "r1", &["mine"]),
            line(
                2,
                json!({"type": "input.delivered", "inputId": "mine", "runId": "r1", "as": "turn", "outcome": "declined"}),
            ),
            said(3, "r1", "not mine", None),
            run_finished(4, "r1", "completed"),
            line(
                5,
                json!({"type": "run.started", "runId": "r2", "inputIds": [], "generation": 1}),
            ),
            run_finished(6, "r2", "completed"),
        ];
        for log in [steer, turn] {
            let mut watch = ReplyWatch::new(0, Some(InputId::new("mine")));
            assert_eq!(feed_all(&mut watch, &log), None, "{log:?}");
            let end = feed_all(
                &mut watch,
                &[
                    run_started(7, "r3", &["mine"]),
                    said(8, "r3", "my answer", None),
                    run_finished(9, "r3", "completed"),
                ],
            )
            .expect("the later run takes it");
            let out = watch.result(&ThreadId::new("t"), ReplyWaitState::End(end), true);
            assert_eq!(out.reply_text.as_deref(), Some("my answer"));
        }
    }

    /// Review round 2 P2: restart settlement can reopen a request with the same id; it stays one
    /// open request (fold.rs request.opened), and its resolution closes it.
    #[test]
    fn a_reopened_request_is_one_request_and_its_resolution_closes_it() {
        let mut watch = ReplyWatch::new(0, None);
        feed_all(
            &mut watch,
            &[
                run_started(1, "r1", &[]),
                opened(2, "q1", "r1"),
                opened(3, "q1", "r1"),
                resolved(4, "q1"),
            ],
        );
        assert!(watch.needs_human().is_none());
        assert_eq!(watch.open.len(), 0);
    }

    #[test]
    fn a_replies_snapshot_has_the_latest_answer_and_the_open_request() {
        let thread = ThreadId::new("t");
        let log = vec![
            run_started(1, "r1", &[]),
            said(2, "r1", "first answer", None),
            run_finished(3, "r1", "completed"),
            run_started(4, "r2", &[]),
            said(5, "r2", "second answer", None),
            run_finished(6, "r2", "failed"),
            run_started(7, "r3", &[]),
            opened(8, "q1", "r3"),
        ];
        let snapshot = replies_snapshot(&thread, &log, true);
        assert_eq!(snapshot.last_seq, 8);
        assert!(snapshot.running);
        let reply = snapshot.last_reply.expect("latest run end");
        assert_eq!(reply.run_id, Some(RunId::new("r2")));
        assert_eq!(reply.outcome, ThreadReplyOutcome::Failed);
        assert_eq!(reply.reply_text.as_deref(), Some("second answer"));
        assert_eq!(reply.next_after_seq, 6);
        let asks = snapshot.needs_human.expect("open request");
        assert_eq!(
            (
                asks.request_id.as_str(),
                asks.run_id.as_ref().map(RunId::as_str)
            ),
            ("q1", Some("r3"))
        );
        let empty = replies_snapshot(&thread, &[], false);
        assert_eq!(
            (empty.last_seq, empty.last_reply, empty.needs_human),
            (0, None, None)
        );
    }

    #[test]
    fn an_open_request_on_the_awaited_run_needs_a_human_until_it_is_answered() {
        let thread = ThreadId::new("t");
        let mut watch = ReplyWatch::new(1, Some(InputId::new("mine")));
        assert_eq!(
            feed_all(
                &mut watch,
                &[run_started(2, "r1", &["mine"]), opened(3, "q1", "r1")]
            ),
            None
        );
        let (request, run, seq) = watch.needs_human().expect("open request");
        assert_eq!(
            (request.as_str(), run.map(RunId::as_str), seq),
            ("q1", Some("r1"), 3)
        );
        let out = watch.result(&thread, ReplyWaitState::NeedsHuman, true);
        assert_eq!(out.outcome, ThreadReplyOutcome::NeedsHuman);
        assert_eq!(out.request_id.as_ref().map(RequestId::as_str), Some("q1"));
        assert_eq!(out.next_after_seq, 3);
        assert_eq!(feed_all(&mut watch, &[resolved(4, "q1")]), None);
        assert!(watch.needs_human().is_none());

        // A request on another caller's run blocks a still-queued input, not a running one.
        let mut queued = ReplyWatch::new(1, Some(InputId::new("mine")));
        feed_all(
            &mut queued,
            &[run_started(2, "r0", &["other"]), opened(3, "q0", "r0")],
        );
        assert!(queued.needs_human().is_some());
        let mut running = ReplyWatch::new(1, Some(InputId::new("mine")));
        feed_all(
            &mut running,
            &[run_started(2, "r1", &["mine"]), opened(3, "q0", "r0")],
        );
        assert!(running.needs_human().is_none());
    }

    #[test]
    fn a_cancelled_input_ends_the_wait_and_old_lines_never_resolve_it() {
        let thread = ThreadId::new("t");
        let mut watch = ReplyWatch::new(3, Some(InputId::new("mine")));
        let log = vec![
            run_started(1, "r1", &["mine"]),
            run_finished(2, "r1", "failed"),
            line(
                4,
                json!({"type": "input.changed", "inputId": "mine", "cancelled": true}),
            ),
        ];
        let end = feed_all(&mut watch, &log).expect("dropped");
        let out = watch.result(&thread, ReplyWaitState::End(end), true);
        assert_eq!(out.outcome, ThreadReplyOutcome::Failed);
        assert_eq!(out.next_after_seq, 4);
        assert!(out.reason.unwrap().contains("cancelled"));
        // A replayed line is ignored.
        assert_eq!(watch.feed(&run_finished(2, "r1", "failed")), None);

        let mut idle = ReplyWatch::new(5, None);
        feed_all(&mut idle, &[run_finished(6, "r9", "completed")]);
        let out = ReplyWatch::new(9, None).result(&thread, ReplyWaitState::TimedOut, true);
        assert_eq!(
            (out.outcome, out.next_after_seq),
            (ThreadReplyOutcome::StillRunning, 9)
        );
        let mut quiet = ReplyWatch::new(2, None);
        quiet.feed(&said(7, "r1", "late", None));
        let out = quiet.result(&thread, ReplyWaitState::Idle, true);
        assert_eq!(
            (out.outcome, out.next_after_seq),
            (ThreadReplyOutcome::Idle, 7)
        );
    }

    #[test]
    fn a_long_reply_is_cut_on_a_character_boundary() {
        let thread = ThreadId::new("t");
        let long = "é".repeat(THREAD_REPLY_TEXT_MAX_CHARS + 5);
        let mut watch = ReplyWatch::new(0, None);
        let end = feed_all(
            &mut watch,
            &[
                run_started(1, "r1", &[]),
                said(2, "r1", &long, None),
                run_finished(3, "r1", "completed"),
            ],
        )
        .expect("ends");
        let out = watch.result(&thread, ReplyWaitState::End(end), true);
        let text = out.reply_text.expect("text");
        assert_eq!(text.chars().count(), THREAD_REPLY_TEXT_MAX_CHARS);
        assert_eq!(out.reply_truncated, Some(true));
    }

    #[test]
    fn a_pinned_watch_ignores_other_runs_and_finds_its_finish_in_the_log() {
        let mut watch = RunWatch {
            run: Some(RunId::new("r1")),
        };
        assert_eq!(watch.line(&started("r2")), None);
        assert_eq!(watch.line(&finished("r2")), None);
        assert_eq!(watch.run, Some(RunId::new("r1")));
        let done = watch.line(&finished("r1")).expect("its own finish");
        assert_eq!(done.run_id, RunId::new("r1"));
        let lines = [finished("r1"), started("r2"), finished("r2")]
            .into_iter()
            .enumerate()
            .map(|(i, e)| LogLine::new(i as u64 + 1, "2026-12-04T00:00:00Z", e))
            .collect();
        assert_eq!(
            watch.in_log(lines).map(|f| f.run_id),
            Some(RunId::new("r1"))
        );
    }

    #[test]
    fn an_unpinned_watch_takes_the_next_run_that_starts() {
        let mut watch = RunWatch::default();
        assert_eq!(watch.in_log(Vec::new()), None);
        assert_eq!(watch.line(&started("r3")), None);
        assert_eq!(watch.line(&finished("r4")), None);
        assert_eq!(
            watch.line(&finished("r3")).map(|f| f.run_id),
            Some(RunId::new("r3"))
        );
        let reply = run_watch_reply(&ThreadId::new("t"), None, None);
        assert_eq!(reply["released"], "timeout");
        assert_eq!(
            run_watch_reply(&ThreadId::new("t"), Some(None), None)["released"],
            "idle"
        );
    }
}
