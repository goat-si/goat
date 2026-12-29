//! Child, reply, and run-end wait executors and log-baseline helpers for [Host].

use std::time::Duration;

use goat2_contracts::{
    ChildResultStatus, InputId, LogEvent, LogLine, RunId, RunOutcome, ThreadCard, ThreadId,
    ThreadReplyWait,
};
use goat2_host_ports::core::mcp_ops::{card_json, outside_client_for_caller};
use goat2_host_ports::core::run_follow::RunFollow;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

#[cfg(any(test, feature = "test-support"))]
use super::run_promotion_race_hook;
use super::{err, fold_is_idle, internal, outcome_json};
use crate::api::{
    Caller, ErrorCode, ReplyWaitState, ReplyWatch, RunWatch, SurfaceResult, ThreadLive,
    ThreadWaitArgs, run_watch_reply,
};
use crate::core::Host;
use crate::core::wait_promotion::{InflightWaitKind, PromotionReason, PromotionSignal};

impl Host {
    fn clamp_wait_timeout(&self, timeout_ms: Option<u64>) -> Duration {
        let max = self.inner.opts.max_wait;
        timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max))
    }

    fn is_thread_busy(&self, id: &ThreadId) -> bool {
        self.runtime_of(id).is_some_and(|rt| rt.busy)
    }

    fn promotion_reply(
        &self,
        target: &ThreadId,
        is_child: bool,
        covered: bool,
        deadline: tokio::time::Instant,
        signal: PromotionSignal,
    ) -> SurfaceResult {
        let PromotionReason::QueuedFollowUp = signal.reason;
        let next = if covered {
            "Answer the person's new message now; its result will wake this thread when it finishes."
        } else {
            "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window."
        };
        let mut value = json!({
            "released": "promoted_to_background",
            "backgroundReason": "queued_follow_up",
            "triggerInputId": signal.trigger_input_id,
            "childStillRunning": self.is_thread_busy(target),
            "wakesOnCompletion": true,
            "next": next,
        });
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                if is_child {
                    "childThreadId"
                } else {
                    "threadId"
                }
                .to_owned(),
                json!(target),
            );
            if !covered {
                obj.insert(
                    "backgroundDeadlineMs".to_owned(),
                    json!(
                        deadline
                            .saturating_duration_since(tokio::time::Instant::now())
                            .as_millis() as u64
                    ),
                );
            }
        }
        SurfaceResult::ok(value)
    }

    pub async fn wait_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let timeout = self.clamp_wait_timeout(timeout_ms);
        let deadline = tokio::time::Instant::now() + timeout;
        let is_child = self
            .inner
            .store
            .card(child)
            .and_then(|card| card.parent)
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let covered = self.completion_wake_covered(&caller.thread_id, child, None);
        // Register first, then check: a child finishing in between cannot be missed.
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            InflightWaitKind::Child,
            Some(child),
        );
        let mut rx = self.add_waiter_with_detached(
            child,
            &caller.thread_id,
            caller.run_id.clone(),
            _guard.detached_flag(),
            !covered,
        );
        if !self.is_thread_busy(child) {
            drop(rx);
            self.prune_waiters(child);
            let card = self.store().card(child);
            return SurfaceResult::ok(
                json!({ "released": "idle", "card": card.as_ref().map(card_json) }),
            );
        }
        let parked = self.park_caller(caller);
        let mut promotion_signal = None;
        let waited = tokio::select! {
            biased;
            signal = promotion => {
                match signal {
                    Ok(signal) => {
                        if covered {
                            // Reject a sender already removed from the waiter map before checking
                            // for a result it may have sent. A failed send preserves the wake.
                            rx.close();
                            match rx.try_recv() {
                                Ok(outcome) => Some(Ok(Ok(outcome))),
                                Err(_) => {
                                    #[cfg(any(test, feature = "test-support"))]
                                    run_promotion_race_hook(child);
                                    drop(rx);
                                    self.prune_waiters(child);
                                    self.detach_wait_mode_child(&caller.thread_id, &caller.run_id, child);
                                    promotion_signal = Some(signal);
                                    None
                                }
                            }
                        } else {
                            match rx.try_recv() {
                                Ok(outcome) => Some(Ok(Ok(outcome))),
                                Err(_) => {
                                    let host = self.clone();
                                    let caller_id = caller.thread_id.clone();
                                    let target_id = child.clone();
                                    self.spawn_background_wait(async move {
                                        if let Ok(Ok(outcome)) = tokio::time::timeout_at(deadline, rx).await
                                            && matches!(outcome.status, ChildResultStatus::Completed | ChildResultStatus::Failed)
                                        {
                                            let result = json!({"released":"completed", "result":outcome_json(&outcome)});
                                            host.wake_wait_completion(&caller_id, &target_id, result).await;
                                        }
                                        host.prune_waiters(&target_id);
                                    });
                                    promotion_signal = Some(signal);
                                    None
                                }
                            }
                        }
                    }
                    Err(_) => Some(tokio::time::timeout(timeout, rx).await),
                }
            },
            outcome = tokio::time::timeout(timeout, &mut rx) => {
                drop(rx);
                if outcome.is_err() { self.prune_waiters(child); }
                Some(outcome)
            },
        };
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promotion_signal {
            return self.promotion_reply(child, is_child, covered, deadline, signal);
        }
        let waited = waited.expect("promotion returned above");
        if waited.is_err() {
            self.prune_waiters(child);
        }
        match waited {
            Ok(Ok(outcome)) => SurfaceResult::ok(
                json!({ "released": "completed", "result": outcome_json(&outcome) }),
            ),
            Ok(Err(_)) => {
                SurfaceResult::ok(json!({ "released": "cancelled", "childThreadId": child }))
            }
            Err(_) => SurfaceResult::ok(json!({
                "released": "timeout",
                "waitTimedOut": true,
                "childThreadId": child,
                "next": "Do not poll: the child's result wakes this thread when it finishes.",
            })),
        }
    }

    /// Reply mode of `thread.wait` (docs/lanes/goat2_mcp_reply_delivery.md S1): follows `target`'s
    /// log until the run that answers `after_seq` / `input` ends, a request it waits on is open,
    /// the thread is idle or `timeout` passes. It only watches: a parent keeps its child's wake.
    pub async fn wait_reply(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<InputId>,
        return_reply: bool,
        timeout: Duration,
    ) -> Result<ThreadReplyWait, Box<SurfaceResult>> {
        self.wait_reply_until(target, after_seq, input, return_reply, timeout, false)
            .await
    }

    /// Follows the work of target across a move to another account.
    pub(crate) fn follow<'a>(&'a self, thread: &'a ThreadId) -> RunFollow<'a> {
        let (providers, store) = (&self.inner.providers, &self.inner.store);
        RunFollow {
            providers,
            store,
            thread,
        }
    }

    /// [Self::wait_reply]; with `settle_only` it ends only on the run end or dropped input (or the
    /// thread's deletion) and the timeout, never on an open request or an idle thread: the reply
    /// inbox's watch (S3) waits through a question someone answers later.
    pub async fn wait_reply_until(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<InputId>,
        return_reply: bool,
        timeout: Duration,
        settle_only: bool,
    ) -> Result<ThreadReplyWait, Box<SurfaceResult>> {
        // Subscribe first: a line written after the log read is in `live`, an earlier one in the log.
        let (mut live, _) = self.watch(target);
        let mut watch = ReplyWatch::new(after_seq, input);
        let waited = tokio::time::timeout(timeout, async {
            let mut check_log = true;
            let mut closed = false;
            loop {
                let went_idle = self.idle_signal(target);
                let quiet = closed || (!self.is_thread_busy(target) && live.is_empty());
                if std::mem::take(&mut check_log) || quiet {
                    for line in self.log_after(target, watch.last_seq()).await? {
                        if let Some(end) = self.follow(target).reply(&mut watch, &line).await {
                            return Ok(ReplyWaitState::End(end));
                        }
                    }
                    if !settle_only && watch.needs_human().is_some() {
                        return Ok(ReplyWaitState::NeedsHuman);
                    }
                    if closed {
                        return Ok(ReplyWaitState::Idle);
                    }
                    // Idle only from one snapshot of the thread taken after the read: no line
                    // landed since (else read it first), no run, and nothing queued, held (a
                    // queue held by Stop or a resend is not busy), steering or starting.
                    if quiet && !settle_only {
                        match self.store().card_and_fold(target) {
                            Some((card, _)) if card.applied_seq > watch.last_seq() => {
                                check_log = true;
                                continue;
                            }
                            Some((_, fold))
                                if !fold_is_idle(&fold) || self.is_thread_busy(target) => {}
                            _ => return Ok(ReplyWaitState::Idle),
                        }
                    }
                }
                let update = tokio::select! {
                    biased;
                    update = live.recv() => update,
                    () = went_idle => continue,
                };
                match update {
                    // A gap (a line published before this one was missed): read the log instead.
                    Ok(ThreadLive::Line(line)) if line.seq > watch.last_seq() + 1 => {
                        check_log = true
                    }
                    Ok(ThreadLive::Line(line)) => {
                        if let Some(end) = self.follow(target).reply(&mut watch, &line).await {
                            return Ok(ReplyWaitState::End(end));
                        }
                        if !settle_only && watch.needs_human().is_some() {
                            return Ok(ReplyWaitState::NeedsHuman);
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => check_log = true,
                    Err(RecvError::Closed) => closed = true,
                }
            }
        })
        .await;
        let state = match waited {
            Ok(Ok(state)) => state,
            Ok(Err(e)) => return Err(e),
            Err(_) => ReplyWaitState::TimedOut,
        };
        Ok(watch.result(target, state, return_reply))
    }

    /// Waits for a run of `target` (`run`, else the active or next one) to end. Owned targets use
    /// [Self::wait_child]; any other is only watched, so its parent keeps the wake (MCP-T3 S1).
    pub async fn wait_run_end(
        &self,
        caller: &Caller,
        target: &ThreadId,
        run: Option<&RunId>,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let owner = |c: ThreadCard| self.is_owned_child_or_launch(&caller.thread_id, &c);
        if outside_client_for_caller(caller).is_some()
            || self.inner.store.card(target).is_some_and(owner)
        {
            return self.wait_child(caller, target, timeout_ms).await;
        }
        let timeout = self.clamp_wait_timeout(timeout_ms);
        // Subscribe first: a finish written later is in `live`, an earlier or dropped one in the log.
        let (mut live, _) = self.watch(target);
        let active = || self.inner.store.fold(target)?.active_run_id;
        let mut watch = RunWatch::new(run.cloned().or_else(active));
        let mut check_log = watch.run.is_some();
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            InflightWaitKind::RunEnd,
            None,
        );
        let covered = self.completion_wake_covered(&caller.thread_id, target, None);
        // Give up the run slot before any wait: the watched thread may need it to start.
        let parked = self.park_caller(caller);
        let deadline = tokio::time::Instant::now() + timeout;
        let watch_host = self.clone();
        let watch_target = target.clone();
        let mut wait = Box::pin(tokio::time::timeout(timeout, async move {
            let follow = watch_host.follow(&watch_target);
            loop {
                follow.providers.failover_decided(&watch_target).await;
                let went_idle = watch_host.idle_signal(&watch_target);
                let idle = !watch_host.is_thread_busy(&watch_target) && live.is_empty();
                if std::mem::take(&mut check_log) || idle {
                    let lines = watch_host.whole_log(&watch_target).await.ok();
                    let logged = lines.and_then(|l| watch.in_log(l));
                    if logged.is_some() || idle {
                        return logged;
                    }
                }
                let update = tokio::select! {
                    biased;
                    update = live.recv() => update,
                    () = went_idle => continue,
                };
                match update {
                    Ok(ThreadLive::Line(line)) => {
                        if let Some(finished) = follow.run(&mut watch, &line.event).await {
                            return Some(finished);
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => check_log = true,
                    Err(RecvError::Closed) => return None,
                }
            }
        }));
        let mut promoted = None;
        let ended = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => {
                    promoted = Some(signal);
                    None
                }
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let host = self.clone();
            let caller_id = caller.thread_id.clone();
            let target_id = target.clone();
            self.spawn_background_wait(async move {
                if let Ok(Some(finished)) = wait.await
                    && matches!(finished.outcome, RunOutcome::Completed | RunOutcome::Failed)
                {
                    let result = run_watch_reply(&target_id, Some(Some(finished)), None);
                    host.wake_wait_completion(&caller_id, &target_id, result)
                        .await;
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            return self.promotion_reply(target, false, covered, deadline, signal);
        }
        let card = (self.inner.store.card(target)).map(|c| card_json(&self.with_fence(c)));
        SurfaceResult::ok(run_watch_reply(
            target,
            ended.expect("promotion returned above").ok(),
            card,
        ))
    }

    /// Lines of `thread` after `after` (a reply wait's reads; runs in spawn_blocking).
    pub async fn log_after(
        &self,
        thread: &ThreadId,
        after: u64,
    ) -> Result<Vec<LogLine>, Box<SurfaceResult>> {
        let store = self.inner.store.clone();
        let id = thread.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&id, after)).await;
        let failure = match read {
            Ok(Ok(lines)) => return Ok(lines),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "log_unreadable",
            format!("cannot read the thread log: {failure}"),
            true,
        )))
    }

    /// Adds `thread.send`'s `baselineSeq` to a send's result: the log sequence just before
    /// `input`'s `input.accepted` line, looked for after `from` first (a send reads only what it just
    /// wrote), then in the whole log. A log that cannot be read leaves `baselineUnavailable` with
    /// the reason instead; the send itself stands.
    pub async fn add_baseline(
        &self,
        value: &mut serde_json::Value,
        thread: &ThreadId,
        input: &InputId,
        from: u64,
    ) {
        let find = |lines: &[LogLine]| {
            lines.iter().find_map(|l| match &l.event {
                LogEvent::InputAccepted(a) if &a.input_id == input => Some(l.seq.saturating_sub(1)),
                _ => None,
            })
        };
        if from > 0
            && let Ok(lines) = self.log_after(thread, from).await
            && let Some(seq) = find(&lines)
        {
            value["baselineSeq"] = json!(seq);
            return;
        }
        let reason = match self.log_after(thread, 0).await {
            Ok(lines) => match find(&lines) {
                Some(seq) => {
                    value["baselineSeq"] = json!(seq);
                    return;
                }
                None => "the message's line was not found in the thread log".to_owned(),
            },
            Err(e) => match *e {
                SurfaceResult::Error { error } => error.message,
                _ => "the thread log could not be read".to_owned(),
            },
        };
        value["baselineUnavailable"] = json!(reason);
    }

    /// A reply wait on a thread of this machine, for a local caller or a peer: checks the reply
    /// arguments, defaults `afterSeq` (with an input, the whole log, so the input's run is found even
    /// if it already ended; without one, the thread's current end) and bounds the wait.
    pub async fn reply_wait_on(&self, card: &ThreadCard, args: &ThreadWaitArgs) -> SurfaceResult {
        if args.run_id.is_some() || args.until_delegated_work_settled.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "afterSeq, inputId and returnReply cannot be combined with runId or untilDelegatedWorkSettled",
            );
        }
        if args
            .input_id
            .as_ref()
            .is_some_and(|id| id.as_str().trim().is_empty())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "inputId must not be empty",
            );
        }
        let after_seq = args.after_seq.unwrap_or(if args.input_id.is_some() {
            0
        } else {
            card.applied_seq
        });
        let timeout = self.clamp_wait_timeout(args.timeout_ms);
        match self
            .wait_reply(
                &card.id,
                after_seq,
                args.input_id.clone(),
                args.return_reply == Some(true),
                timeout,
            )
            .await
        {
            Ok(reply) => match serde_json::to_value(reply) {
                Ok(value) => SurfaceResult::ok(value),
                Err(e) => internal(e),
            },
            Err(e) => *e,
        }
    }

    /// A run-end `thread.wait` on `card` here, following only delegated threads `may_follow` admits.
    pub async fn run_wait_on(
        &self,
        caller: &Caller,
        card: ThreadCard,
        args: &ThreadWaitArgs,
        may_follow: &(dyn Fn(&ThreadCard) -> bool + Sync),
    ) -> SurfaceResult {
        let total_budget = self.clamp_wait_timeout(args.timeout_ms);
        let deadline = tokio::time::Instant::now() + total_budget;

        let mut base_result = if let Some(ref wanted_run) = args.run_id {
            let active_matches = self
                .runtime_of(&card.id)
                .and_then(|rt| rt.active_run)
                .as_ref()
                == Some(wanted_run);
            if active_matches {
                let budget = Some(total_budget.as_millis() as u64);
                self.wait_run_end(caller, &card.id, Some(wanted_run), budget)
                    .await
            } else {
                let lines = match self.whole_log(&card.id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                if let Some(finished) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RunFinished(f) if f.run_id == *wanted_run => Some(f),
                    _ => None,
                }) {
                    SurfaceResult::ok(json!({
                        "released": "completed",
                        "runId": wanted_run,
                        "outcome": finished.outcome,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else if lines
                    .iter()
                    .any(|l| matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == *wanted_run))
                {
                    SurfaceResult::ok(json!({
                        "released": "unknown",
                        "runId": wanted_run,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else {
                    return err(
                        ErrorCode::NotFound,
                        "run_not_found",
                        format!("no run {} on thread {}", wanted_run, card.id),
                    );
                }
            }
        } else {
            self.wait_run_end(caller, &card.id, None, args.timeout_ms)
                .await
        };

        if args.until_delegated_work_settled == Some(true) {
            loop {
                let SurfaceResult::Ok { ref mut value, .. } = base_result else {
                    return base_result;
                };
                if value.get("waitTimedOut") == Some(&json!(true))
                    || value.get("released") == Some(&json!("promoted_to_background"))
                {
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                // The caller never waits on its own run (it may be a busy child of the target).
                let busy_child = self.inner.store.cards().into_iter().find(|c| {
                    c.id != caller.thread_id
                        && self.is_owned_child_or_launch(&card.id, c)
                        && self.is_thread_busy(&c.id)
                });
                if busy_child.as_ref().is_some_and(|child| !may_follow(child)) {
                    // Never waits on, or names, a thread this caller may not read.
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                let wait_target = if let Some(child) = busy_child {
                    Some(child.id)
                } else if self.is_thread_busy(&card.id) {
                    Some(card.id.clone())
                } else {
                    None
                };
                let Some(next_target) = wait_target else {
                    value["delegatedWorkSettled"] = json!(true);
                    return base_result;
                };
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return SurfaceResult::ok(json!({
                        "released": "timeout",
                        "waitTimedOut": true,
                        "delegatedWorkSettled": false,
                        "childThreadId": card.id,
                        "next": "Do not poll: delegated work wakes this thread when it settles.",
                    }));
                }
                base_result = self
                    .wait_run_end(
                        caller,
                        &next_target,
                        None,
                        Some(remaining.as_millis() as u64),
                    )
                    .await;
            }
        }

        base_result
    }
}
