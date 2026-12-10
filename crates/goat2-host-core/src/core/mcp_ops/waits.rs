//! Host methods for waits: run ends, log baselines and reply waits.

use super::*;

impl Host {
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
