//! Host methods for waits: run ends, log baselines and reply waits.

use super::*;

impl Host {
    /// Waits for a run of `target` (`run`, else the active or next one) to end. Owned targets use
    /// [Self::wait_child]; any other is only watched, so its parent keeps the wake (MCP-T3 S1).
    pub(super) async fn wait_run_end(
        &self,
        caller: &Caller,
        target: &ThreadId,
        run: Option<&goat2_contracts::RunId>,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let owner = |c: ThreadCard| self.is_owned_child_or_launch(&caller.thread_id, &c);
        if outside_client_for_caller(caller).is_some()
            || self.inner.store.card(target).is_some_and(owner)
        {
            return self.wait_child(caller, target, timeout_ms).await;
        }
        let max = self.inner.opts.max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
        let wait = self.run_end_watch(target, run, timeout);
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            crate::core::wait_promotion::InflightWaitKind::RunEnd,
            None,
        );
        let covered = self.completion_wake_covered(&caller.thread_id, target, None);
        // Give up the run slot before any wait: the watched thread may need it to start.
        let parked = self.park_caller(caller);
        let deadline = tokio::time::Instant::now() + timeout;
        let mut wait = Box::pin(wait);
        let mut promoted = None;
        let ended = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => {
                    promoted = Some(signal);
                    None
                },
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let host = self.clone();
            let caller_id = caller.thread_id.clone();
            let target_id = target.clone();
            self.spawn_background_wait(async move {
                if let Ok(Some(finished)) = wait.await
                    && matches!(
                        finished.outcome,
                        goat2_contracts::RunOutcome::Completed
                            | goat2_contracts::RunOutcome::Failed
                    )
                {
                    let result =
                        crate::api::run_watch_reply(&target_id, Some(Some(finished)), None);
                    host.wake_wait_completion(&caller_id, &target_id, result)
                        .await;
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "threadId": target,
                "childStillRunning": self.runtime_of(target).is_some_and(|rt| rt.busy),
                "wakesOnCompletion": true,
                "backgroundDeadlineMs": deadline.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64,
                "next": "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window.",
            });
            if covered {
                value
                    .as_object_mut()
                    .expect("promotion object")
                    .remove("backgroundDeadlineMs");
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        let card = (self.inner.store.card(target)).map(|c| card_json(&self.with_fence(c)));
        SurfaceResult::ok(crate::api::run_watch_reply(
            target,
            ended.expect("promotion returned above").ok(),
            card,
        ))
    }

    /// Watches `target`'s log for the end of `run` (else the run active now, else the next one to
    /// start) for at most `timeout`: `Ok(Some)` it finished, `Ok(None)` the thread is idle, `Err`
    /// the time ran out. Subscribes before it reads the log, so a finish written at any time is
    /// seen. Owns everything it uses, so a promoted wait can finish it in the background.
    pub(super) fn run_end_watch(
        &self,
        target: &ThreadId,
        run: Option<&goat2_contracts::RunId>,
        timeout: Duration,
    ) -> impl std::future::Future<
        Output = Result<Option<goat2_contracts::RunFinished>, tokio::time::error::Elapsed>,
    > + Send
    + 'static {
        // Subscribe first: a finish written later is in `live`, an earlier or dropped one in the log.
        let (mut live, _) = self.watch(target);
        let active = || self.inner.store.fold(target)?.active_run_id;
        let mut watch = crate::api::RunWatch::new(run.cloned().or_else(active));
        let mut check_log = watch.run.is_some();
        let watch_host = self.clone();
        let watch_target = target.clone();
        tokio::time::timeout(timeout, async move {
            let busy = || {
                watch_host
                    .runtime_of(&watch_target)
                    .is_some_and(|rt| rt.busy)
            };
            loop {
                let idle = !busy() && live.is_empty();
                if std::mem::take(&mut check_log) || idle {
                    let lines = watch_host.whole_log(&watch_target).await.ok();
                    let logged = lines.and_then(|l| watch.in_log(l));
                    if logged.is_some() || idle {
                        return logged;
                    }
                }
                match live.recv().await {
                    Ok(crate::api::ThreadLive::Line(line)) => match watch.line(&line.event) {
                        Some(finished) => return Some(finished),
                        None => continue,
                    },
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => check_log = true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        })
    }

    /// A run-end wait for a caller on another machine (`remote_dispatch.wait_run/1`): only watches
    /// `target`. The caller's machine holds its run slot and its promotion, so nothing is parked or
    /// registered here; dropping the future (the caller's stream closed) ends the watch.
    pub(super) async fn peer_wait_run_end(
        &self,
        target: &ThreadId,
        run: Option<&goat2_contracts::RunId>,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let max = self.inner.opts.max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
        let ended = self.run_end_watch(target, run, timeout).await;
        let card = (self.inner.store.card(target)).map(|c| card_json(&self.with_fence(c)));
        SurfaceResult::ok(crate::api::run_watch_reply(target, ended.ok(), card))
    }

    /// Lines of `thread` after `after` (a reply wait's reads; runs in spawn_blocking).
    pub(super) async fn log_after(
        &self,
        thread: &ThreadId,
        after: u64,
    ) -> Result<Vec<goat2_contracts::LogLine>, Box<SurfaceResult>> {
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
    pub(crate) async fn add_baseline(
        &self,
        value: &mut serde_json::Value,
        thread: &ThreadId,
        input: &goat2_contracts::InputId,
        from: u64,
    ) {
        let find = |lines: &[goat2_contracts::LogLine]| {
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

    /// Reply mode of `thread.wait` (docs/lanes/goat2_mcp_reply_delivery.md S1): follows `target`'s
    /// log until the run that answers `after_seq` / `input` ends, a request it waits on is open,
    /// the thread is idle or `timeout` passes. It only watches: a parent keeps its child's wake.
    pub(crate) async fn wait_reply(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<goat2_contracts::InputId>,
        return_reply: bool,
        timeout: Duration,
    ) -> Result<goat2_contracts::ThreadReplyWait, Box<SurfaceResult>> {
        self.wait_reply_until(target, after_seq, input, return_reply, timeout, false)
            .await
    }

    /// [Self::wait_reply]; with `settle_only` it ends only on the run end or dropped input (or the
    /// thread's deletion) and the timeout, never on an open request or an idle thread: the reply
    /// inbox's watch (S3) waits through a question someone answers later.
    pub(crate) async fn wait_reply_until(
        &self,
        target: &ThreadId,
        after_seq: u64,
        input: Option<goat2_contracts::InputId>,
        return_reply: bool,
        timeout: Duration,
        settle_only: bool,
    ) -> Result<goat2_contracts::ThreadReplyWait, Box<SurfaceResult>> {
        use crate::api::{ReplyWaitState, ThreadLive};
        use tokio::sync::broadcast::error::RecvError;
        // Subscribe first: a line written after the log read is in `live`, an earlier one in the log.
        let (mut live, _) = self.watch(target);
        let mut watch = crate::api::ReplyWatch::new(after_seq, input);
        let busy = || self.runtime_of(target).is_some_and(|rt| rt.busy);
        let waited = tokio::time::timeout(timeout, async {
            let mut check_log = true;
            let mut closed = false;
            loop {
                let quiet = closed || (!busy() && live.is_empty());
                if std::mem::take(&mut check_log) || quiet {
                    for line in self.log_after(target, watch.last_seq()).await? {
                        if let Some(end) = watch.feed(&line) {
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
                        match self.inner.store.card_and_fold(target) {
                            Some((card, _)) if card.applied_seq > watch.last_seq() => {
                                check_log = true;
                                continue;
                            }
                            Some((_, fold)) if !fold_is_idle(&fold) || busy() => {}
                            _ => return Ok(ReplyWaitState::Idle),
                        }
                    }
                }
                match live.recv().await {
                    // A gap (a line published before this one was missed): read the log instead.
                    Ok(ThreadLive::Line(line)) if line.seq > watch.last_seq() + 1 => {
                        check_log = true
                    }
                    Ok(ThreadLive::Line(line)) => {
                        if let Some(end) = watch.feed(&line) {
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

    /// A reply wait on a thread of this machine, for a local caller or a peer: checks the reply
    /// arguments, defaults `afterSeq` (with an input, the whole log, so the input's run is found even
    /// if it already ended; without one, the thread's current end) and bounds the wait.
    pub(crate) async fn reply_wait_on(
        &self,
        card: &ThreadCard,
        args: &ThreadWaitArgs,
    ) -> SurfaceResult {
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
        let max = self.inner.opts.max_wait;
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms).min(max));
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

    /// `thread.wait` in reply mode: local, or on the peer that holds the thread.
    pub(super) async fn thread_wait_reply(
        &self,
        caller: &Caller,
        args: ThreadWaitArgs,
    ) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_wait_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let is_child = card
            .parent
            .as_ref()
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let covered = self.completion_wake_covered(&caller.thread_id, &card.id, None);
        let wait_mode_child =
            is_child || self.wait_mode_children(&caller.run_id).contains(&card.id);
        // Give up the run slot before the wait: the watched thread may need it to start.
        let (_guard, promotion) = self.register_inflight_wait(
            &caller.thread_id,
            &caller.run_id,
            crate::core::wait_promotion::InflightWaitKind::Reply,
            wait_mode_child.then_some(&card.id),
        );
        let parked = self.park_caller(caller);
        let timeout = args.timeout_ms.map_or(self.inner.opts.max_wait, |ms| {
            Duration::from_millis(ms).min(self.inner.opts.max_wait)
        });
        let deadline = tokio::time::Instant::now() + timeout;
        let watch_host = self.clone();
        let watch_card = card.clone();
        let watch_args = args.clone();
        let mut wait =
            Box::pin(async move { watch_host.reply_wait_on(&watch_card, &watch_args).await });
        let mut promoted = None;
        let result = tokio::select! {
            biased;
            result = &mut wait => Some(result),
            signal = promotion => match signal {
                Ok(signal) => { promoted = Some(signal); None },
                Err(_) => Some((&mut wait).await),
            },
        };
        if promoted.is_some() && !covered {
            let host = self.clone();
            let caller_id = caller.thread_id.clone();
            let target_id = card.id.clone();
            self.spawn_background_wait(async move {
                if let SurfaceResult::Ok { value, .. } = wait.await {
                    let outcome = value.get("outcome").and_then(|v| v.as_str());
                    if matches!(outcome, Some("replied" | "needs_human"))
                        || (outcome == Some("failed")
                            && value.get("runOutcome").and_then(|v| v.as_str()) == Some("failed"))
                    {
                        host.wake_wait_completion(&caller_id, &target_id, value)
                            .await;
                    }
                }
            });
        }
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "threadId": card.id,
                "childStillRunning": self.runtime_of(&card.id).is_some_and(|rt| rt.busy),
                "next": "A new message from the person arrived, so this wait moved to the background while the child keeps running. Answer the person's new message now; the child's result will wake this thread when it finishes.",
            });
            value["wakesOnCompletion"] = json!(true);
            if !covered {
                value["wakesOnCompletion"] = json!(true);
                value["backgroundDeadlineMs"] = json!(
                    deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .as_millis() as u64
                );
                value["next"] = json!(
                    "Answer the person's new message now; this thread will be woken with the result if it arrives within the original wait window."
                );
            } else {
                value["next"] = json!(
                    "Answer the person's new message now; its result will wake this thread when it finishes."
                );
            }
            return SurfaceResult::ok(value);
        }
        result.expect("promotion returned above")
    }

    /// The reply inbox's clock: milliseconds since this host started.
    pub(super) fn inbox_now(&self) -> u64 {
        self.inner.mcp.reply_inbox_clock().elapsed().as_millis() as u64
    }
}
