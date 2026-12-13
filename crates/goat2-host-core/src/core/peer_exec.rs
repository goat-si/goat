//! Host methods filed with the MCP effects that code staying in host-core calls as well: the peer-side
//! executors of remote dispatch (schedules, thread list, diagnostics, organize and resend), the reply and
//! run waits, the screen surface policy and the thread.send refusal mapping. They live here so the MCP
//! effects (core::mcp_ops) can move up into goat2-host-mcp-dispatch.

use std::time::Duration;

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{LogEvent, ThreadCard, ThreadId};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceResult, ThreadWaitArgs};
use crate::core::ChildOutcome;
use crate::core::Host;
use crate::core::actor::Msg;
use crate::core::commands::ask;
use goat2_host_ports::core::mcp_ops::{card_json, outside_client_for_caller};

impl Host {
    pub async fn wait_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let max = self.options().max_wait;
        let timeout = timeout_ms.map_or(max, |ms| Duration::from_millis(ms).min(max));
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
            crate::core::wait_promotion::InflightWaitKind::Child,
            Some(child),
        );
        let mut rx = self.add_waiter_with_detached(
            child,
            &caller.thread_id,
            caller.run_id.clone(),
            _guard.detached_flag(),
            !covered,
        );
        if !self.runtime_of(child).is_some_and(|rt| rt.busy) {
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
                                            && matches!(outcome.status, goat2_contracts::ChildResultStatus::Completed | goat2_contracts::ChildResultStatus::Failed)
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
            let crate::core::wait_promotion::PromotionReason::QueuedFollowUp = signal.reason;
            let mut value = json!({
                "released": "promoted_to_background",
                "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id,
                "childThreadId": child,
                "childStillRunning": self.runtime_of(child).is_some_and(|rt| rt.busy),
                "next": "A new message from the person arrived, so this wait moved to the background while the child keeps running. Answer the person's new message now; the child's result will wake this thread when it finishes.",
            });
            value["wakesOnCompletion"] = json!(true);
            if !is_child {
                value
                    .as_object_mut()
                    .expect("promotion object")
                    .remove("childThreadId");
                value["threadId"] = json!(child);
            }
            if !covered {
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
    pub async fn wait_reply_until(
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
                        match self.store().card_and_fold(target) {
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

    /// Shared local & remote-peer execution for `thread.set_model`, delegating to `ChangeThread`.
    pub async fn apply_thread_set_model(
        &self,
        id: &ThreadId,
        patch: crate::api::ThreadModelSelectionPatch,
        client_request_id: String,
        ceiling: goat2_contracts::RuntimeMode,
        own_running_guard: bool,
    ) -> SurfaceResult {
        if client_request_id.trim().is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId is required",
            );
        }
        let Some(card) = self.store().card(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        if card.archived_at.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_archived",
                "Cannot change model on an archived thread.",
            );
        }
        if crate::bot::registry::primary_bot_of_thread(self, id).is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Use bot.update to change a bot's primary default model.",
            );
        }
        if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                "Target thread runtime mode exceeds caller ceiling.",
            );
        }
        let selection =
            match goat2_host_ports::core::mcp_ops::resolve_thread_set_model_selection(&card, patch)
            {
                Ok(sel) => sel,
                Err(msg) => return err(ErrorCode::InvalidRequest, "invalid_params", msg),
            };
        if let Err(v) = self
            .inner
            .providers
            .check_model_provider_allowed(selection.instance_id.as_str())
        {
            return err(
                ErrorCode::PermissionDenied,
                crate::providers::ERR_MODEL_PROVIDER_NOT_ALLOWED,
                v.message,
            );
        }
        if (own_running_guard || card.active_run_id.is_some())
            && selection.instance_id != card.engine.provider_instance_id
        {
            return err(
                ErrorCode::FailedPrecondition,
                "provider_switch_busy",
                "Cannot switch providers while the thread has an active run; wait for idle or call thread.interrupt first.",
            );
        }
        let frame = crate::api::Command::ChangeThread {
            req_id: client_request_id.clone(),
            client_request_id,
            thread_id: id.clone(),
            model_selection: Some(selection),
            runtime_mode: None,
            interaction_mode: None,
            follow_up_mode: None,
            machine: None,
        };
        match crate::core::commands::handle(self, frame).await {
            Ok(_) => match self.store().card(id) {
                Some(updated) => SurfaceResult::ok(json!({
                    "threadId": updated.id,
                    "modelSelection": updated.engine.model_selection,
                    "sequence": updated.applied_seq,
                })),
                None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
            },
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }

    /// Waits for a run of `target` (`run`, else the active or next one) to end. Owned targets use
    /// [Self::wait_child]; any other is only watched, so its parent keeps the wake (MCP-T3 S1).
    pub async fn wait_run_end(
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
        // Subscribe first: a finish written later is in `live`, an earlier or dropped one in the log.
        let (mut live, _) = self.watch(target);
        let active = || self.inner.store.fold(target)?.active_run_id;
        let mut watch = crate::api::RunWatch::new(run.cloned().or_else(active));
        let mut check_log = watch.run.is_some();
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
        let watch_host = self.clone();
        let watch_target = target.clone();
        let mut wait = Box::pin(tokio::time::timeout(timeout, async move {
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
        }));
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

    /// Lines of `thread` after `after` (a reply wait's reads; runs in spawn_blocking).
    pub async fn log_after(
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

    /// Mirrors a remote `thread.send { host, replyTo }` final answer into the origin host's
    /// durable SQLite `external_mailboxes` store (closes G4 even during mixed-version rollouts).
    pub fn watch_remote_for_external_mailbox(
        &self,
        caller: Caller,
        peer_host: String,
        peer_id: String,
        remote_thread: ThreadId,
        remote_input: goat2_contracts::InputId,
        after_seq: u64,
    ) {
        if self.is_shutting_down() {
            return;
        }
        let watcher_guard = match self.inner.mcp.external_mailboxes().acquire_watcher(
            peer_id.clone(),
            peer_host.clone(),
            remote_thread.as_str(),
            remote_input.as_str(),
        ) {
            Ok(guard) => guard,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::Duplicate) => return,
            Err(crate::core::external_mailbox::WatcherAcquireRejection::CapacityReached) => {
                tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                    peer_id = %peer_id,
                    peer_host = %peer_host,
                    thread_id = remote_thread.as_str(),
                    input_id = remote_input.as_str(),
                    max = crate::core::external_mailbox::MAX_ACTIVE_MAILBOX_WATCHERS,
                    "external mailbox watcher cap reached; skipping remote auto-mirror watch"
                );
                return;
            }
        };
        let host = self.clone();
        let outside_grant = crate::auth::active_outside_client();
        let task = tokio::spawn(crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(
            outside_grant,
            async move {
                let _watcher_guard = watcher_guard;
                let cfg = RemoteMailboxWatchConfig {
                    max_total: Duration::from_secs(30 * 60),
                    needs_human_initial_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL,
                    needs_human_max_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
                };
                run_remote_external_mailbox_watch_loop(
                    &host,
                    RemoteMailboxWatchTarget {
                        peer_host: &peer_host,
                        peer_id: &peer_id,
                        remote_thread: &remote_thread,
                        remote_input: &remote_input,
                        after_seq,
                        cfg,
                    },
                    |cursor_seq| {
                        let host = host.clone();
                        let caller = caller.clone();
                        let peer_host = peer_host.clone();
                        let remote_thread = remote_thread.clone();
                        let remote_input = remote_input.clone();
                        async move {
                            let args = crate::api::ThreadWaitArgs {
                                thread_id: remote_thread,
                                host: Some(peer_host.clone()),
                                run_id: None,
                                timeout_ms: Some(25_000),
                                after_seq: Some(cursor_seq),
                                input_id: Some(remote_input),
                                return_reply: Some(true),
                                until_delegated_work_settled: None,
                            };
                            crate::mcp::remote_dispatch::thread_wait_remote(
                                &host, &caller, &peer_host, args,
                            )
                            .await
                        }
                    },
                )
                .await;
            },
        ));
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
        }
    }
    /// Adds `thread.send`'s `baselineSeq` to a send's result: the log sequence just before
    /// `input`'s `input.accepted` line, looked for after `from` first (a send reads only what it just
    /// wrote), then in the whole log. A log that cannot be read leaves `baselineUnavailable` with
    /// the reason instead; the send itself stands.
    pub async fn add_baseline(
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
    /// A run-end `thread.wait` on `card` here, following only delegated threads `may_follow` admits.
    pub async fn run_wait_on(
        &self,
        caller: &Caller,
        card: ThreadCard,
        args: &ThreadWaitArgs,
        may_follow: &(dyn Fn(&ThreadCard) -> bool + Sync),
    ) -> SurfaceResult {
        let max_wait = self.inner.opts.max_wait;
        let total_budget = args
            .timeout_ms
            .map_or(max_wait, |ms| Duration::from_millis(ms).min(max_wait));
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
                        && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
                });
                if busy_child.as_ref().is_some_and(|child| !may_follow(child)) {
                    // Never waits on, or names, a thread this caller may not read.
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                let wait_target = if let Some(child) = busy_child {
                    Some(child.id)
                } else if self.runtime_of(&card.id).is_some_and(|rt| rt.busy) {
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
    /// Checks `host.diagnostics` options (here and for a peer's read of this machine).
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type
    pub fn host_diagnostics_options(
        include_logs: Option<bool>,
        log_limit: Option<usize>,
        min_log_level: Option<crate::diagnostics::HostLogLevel>,
        log_category: Option<String>,
        rescan_strays: bool,
        rescan_storage: bool,
    ) -> Result<crate::diagnostics::HostDiagnosticsOptions, SurfaceResult> {
        let log_limit = match log_limit {
            Some(limit) if !(1..=crate::diagnostics::DEFAULT_RING_CAPACITY).contains(&limit) => {
                return Err(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "logLimit must be between 1 and {} (got {limit})",
                        crate::diagnostics::DEFAULT_RING_CAPACITY
                    ),
                    false,
                ));
            }
            Some(limit) => limit,
            None => 100,
        };
        if log_category
            .as_deref()
            .is_some_and(|category| category.trim().is_empty())
        {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "logCategory must be a non-empty string when provided",
                false,
            ));
        }
        Ok(crate::diagnostics::HostDiagnosticsOptions {
            include_logs: include_logs.unwrap_or(true),
            log_limit,
            min_log_level,
            log_category,
            rescan_strays,
            rescan_storage,
        })
    }

    /// This machine's diagnostics snapshot as the `host.diagnostics` answer.
    pub async fn host_diagnostics_value(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> SurfaceResult {
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
                false,
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
                false,
            ),
        }
    }
    /// Installs the per-call screen surface check that reads the live built-in skill toggles, so
    /// a turned-off surface refuses calls in `screen.run` and `code.run` cells alike. Fails
    /// closed (every surface off) once the host is gone.
    pub fn install_screen_surface_policy(&self) {
        let inner = std::sync::Arc::downgrade(&self.inner);
        self.inner
            .screen
            .supervisor()
            .set_surface_policy(std::sync::Arc::new(move |_thread| {
                inner.upgrade().map_or(
                    crate::screen::supervisor::DisabledScreenSurfaces {
                        tab: true,
                        phone: true,
                        app: true,
                    },
                    |inner| disabled_screen_surfaces(&inner.settings.get()),
                )
            }));
    }
    /// Answers thread `id`'s pending "The engine could not start. Retry or drop?" with `choice`
    /// as `answered_by`, never when the thread runs above `ceiling` (checked in its actor). Only
    /// that hold: nothing reached the engine, so a resend is safe. A "Not sure a message reached
    /// the agent" hold stays with the person (a resend could do the work twice). Local and peer
    /// `thread.resend` both end here.
    pub async fn apply_thread_resend(
        &self,
        id: &ThreadId,
        choice: crate::api::ResendChoice,
        ceiling: goat2_contracts::RuntimeMode,
        answered_by: String,
    ) -> SurfaceResult {
        use goat2_contracts::{RequestKind, RequestOutcome};
        let Some(fold) = self.inner.store.fold(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        let resends: Vec<_> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .collect();
        let Some(hold) = resends
            .iter()
            .find(|r| r.summary == crate::core::actor::START_FAILED_SUMMARY)
        else {
            if !resends.is_empty() {
                return err(
                    ErrorCode::PermissionDenied,
                    "human_required",
                    format!(
                        "Thread {id} asks whether to resend a message that may already have reached its agent; only the person resends or drops that."
                    ),
                );
            }
            return err(
                ErrorCode::FailedPrecondition,
                "no_pending_resend",
                format!(
                    "Thread {id} has no pending \"The engine could not start. Retry or drop?\"; nothing was changed."
                ),
            );
        };
        let request_id = hold.request_id.clone();
        let run_id = hold.run_id.clone();
        let resolution = crate::core::actor::Resolution {
            request_id: request_id.clone(),
            outcome: match choice {
                crate::api::ResendChoice::Resend => RequestOutcome::Resend,
                crate::api::ResendChoice::Drop => RequestOutcome::Dropped,
            },
            option_id: None,
            text: Some(clamp_chars(
                &format!("{} by {answered_by}", choice.as_str()),
                goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
            )),
            answers: None,
            answered_by: Some(answered_by),
        };
        match ask(self, id, |tx| {
            Msg::ResolveWithCeiling(resolution, ceiling, tx)
        })
        .await
        {
            Ok(()) => SurfaceResult::ok(json!({
                "threadId": id,
                "choice": choice.as_str(),
                "requestId": request_id,
                "runId": run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// An archived thread asks nobody to resend any more: every open Retry or drop of thread `id`
    /// is dropped (its held messages are discarded), recorded as dropped by `by`, each only
    /// while the thread's runtime mode is within `ceiling` (checked in its actor, as the archive
    /// was): a raise between the archive and the drop leaves the hold for the person.
    pub async fn drop_resends_on_archive(
        &self,
        id: &ThreadId,
        by: &str,
        ceiling: goat2_contracts::RuntimeMode,
    ) {
        use goat2_contracts::{RequestKind, RequestOutcome};
        // The side chats the archive took along are archived too.
        let mut threads = vec![id.clone()];
        threads.extend(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id) && side.archived_at.is_some())
                .map(|side| side.id),
        );
        for thread in threads {
            let Some(fold) = self.inner.store.fold(&thread) else {
                continue;
            };
            for hold in fold
                .open_requests
                .into_iter()
                .filter(|r| r.kind == RequestKind::Resend)
            {
                let resolution = crate::core::actor::Resolution {
                    request_id: hold.request_id,
                    outcome: RequestOutcome::Dropped,
                    option_id: None,
                    text: Some(clamp_chars(
                        &format!("dropped: the thread was archived by {by}"),
                        goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
                    )),
                    answers: None,
                    answered_by: Some(by.to_owned()),
                };
                if let Err(refusal) = ask(self, &thread, |tx| {
                    Msg::ResolveWithCeiling(resolution, ceiling.clone(), tx)
                })
                .await
                {
                    tracing::warn!(target: "goat2_host_core::core::mcp_ops", thread = %thread, reason = %refusal.message, "an archived thread's Retry or drop stayed open");
                }
            }
        }
    }

    /// Atomically applies an outside client's `pin` / `unpin` / `archive` / `unarchive` action
    /// under the target thread's card write lock (`append_decided`) so a concurrent runtime-mode
    /// raise can never race past the client's ceiling. A peer's `thread.organize` with `host`
    /// runs here too, under the caller's ceiling (remote_dispatch `handle_remote_organize`).
    pub fn apply_outside_client_organize(
        &self,
        id: &ThreadId,
        action: goat2_contracts::ThreadOrganizeInput,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> SurfaceResult {
        use goat2_contracts::ThreadOrganizeInput as In;
        let is_unarchive = matches!(action, In::Unarchive { .. });
        if is_unarchive
            && crate::bot::registry::bot_of_thread(self, id)
                .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "restore the bot before unarchiving its session thread",
            );
        }
        // An archive or unarchive of a main thread also changes its side chats, which are threads
        // with their own runtime mode: each one the cascade would change must be within the ceiling
        // too, or nothing is changed. The cascade checks each again under its own card lock.
        if matches!(action, In::Archive { .. } | In::Unarchive { .. })
            && let Some(main) = self.inner.store.card(id)
            && main.side_chat_of.is_none()
        {
            let archiving = matches!(action, In::Archive { .. });
            if let Some(side) = self.inner.store.cards().into_iter().find(|side| {
                side.side_chat_of.as_ref() == Some(id)
                    && if archiving {
                        side.archived_at.is_none()
                    } else {
                        main.archived_at.is_some() && side.archived_at == main.archived_at
                    }
                    && crate::bot::routing::exceeds(ceiling, &side.engine.runtime_mode)
            }) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Side chat {} of thread {} runs in {} mode, above caller ceiling {}; nothing was changed.",
                        side.id,
                        id,
                        side.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                );
            }
        }
        let mut refused: Option<SurfaceResult> = None;
        let mut noop = false;
        let mut archive_side_chats: Option<(bool, Option<String>)> = None;
        let written = self.append_decided(id, |card| {
            if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) {
                refused = Some(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                ));
                return Vec::new();
            }
            match &action {
                In::Pin { .. } => {
                    if card.archived_at.is_some() {
                        refused = Some(err(
                            ErrorCode::InvalidRequest,
                            "invalid_request",
                            format!("Thread {} is archived.", card.id),
                        ));
                        return Vec::new();
                    }
                    match crate::thread_actions::pin_change(
                        card,
                        None,
                        crate::thread_actions::now_ms(),
                    ) {
                        Some(change) => vec![LogEvent::ThreadChanged(Box::new(change))],
                        None => {
                            noop = true;
                            Vec::new()
                        }
                    }
                }
                In::Unpin { .. } => {
                    if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                        noop = true;
                        return Vec::new();
                    }
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            pinned_at: Some(None),
                            pin_order_key: Some(None),
                            ..Default::default()
                        },
                    ))]
                }
                In::Archive { .. } | In::Unarchive { .. } => {
                    let archived = matches!(action, In::Archive { .. });
                    if card.archived_at.is_some() == archived {
                        noop = true;
                        return Vec::new();
                    }
                    let stamp = if archived {
                        if card.side_chat_of.is_some() {
                            Some(crate::util::now_rfc3339())
                        } else {
                            let at = chrono::Utc::now()
                                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
                            archive_side_chats = Some((true, Some(at.clone())));
                            Some(at)
                        }
                    } else {
                        if card.side_chat_of.is_none() {
                            archive_side_chats = Some((false, card.archived_at.clone()));
                        }
                        None
                    };
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            archived_at: Some(stamp),
                            ..Default::default()
                        },
                    ))]
                }
                _ => unreachable!(
                    "only Pin/Unpin/Archive/Unarchive reach apply_outside_client_organize"
                ),
            }
        });
        if let Some(error) = refused {
            return error;
        }
        if let Err(error) = written {
            return internal(error);
        }
        // An archive closes the thread's terminals and releases its devices, as a person's archive
        // does (commands `archive_thread`); a cascade closes its side chats' too.
        let mut closed: Vec<ThreadId> = Vec::new();
        if !noop && matches!(action, In::Archive { .. }) {
            closed.push(id.clone());
        }
        if !noop && let Some((archived, stamp)) = archive_side_chats {
            let sides: Vec<ThreadCard> = self
                .inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id))
                .collect();
            if archived {
                if let Some(at) = stamp {
                    for side in sides {
                        // A side chat raised above the ceiling since the check is left alone.
                        let appended = self.append_decided(&side.id, |card| {
                            if card.archived_at.is_some()
                                || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                            {
                                return Vec::new();
                            }
                            vec![LogEvent::ThreadChanged(Box::new(
                                goat2_contracts::ThreadChanged {
                                    archived_at: Some(Some(at.clone())),
                                    ..Default::default()
                                },
                            ))]
                        });
                        if matches!(appended, Ok(Some(_))) {
                            closed.push(side.id);
                        }
                    }
                }
            } else if let Some(at) = stamp {
                for side in sides {
                    let _ = self.append_decided(&side.id, |card| {
                        if card.archived_at.as_ref() != Some(&at)
                            || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                        {
                            return Vec::new();
                        }
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                archived_at: Some(None),
                                ..Default::default()
                            },
                        ))]
                    });
                }
            }
        }
        crate::core::commands::spawn_release_thread_devices(self, closed.clone());
        crate::core::commands::spawn_close_thread_terminals(self, closed);
        match self.inner.store.card(id) {
            Some(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
            None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
        }
    }
}

/// A target actor's refusal of a `thread.send` (local or from a peer): an argument it could not
/// take is `invalid_params` / `invalid_request` / `payload_too_large` (nothing was written and the
/// thread still takes sends); anything else is `thread_not_sendable`.
pub fn thread_send_refusal(r: crate::core::actor::Refusal) -> SurfaceResult {
    use crate::api::Reason;
    match r.code {
        Reason::InvalidParams => err(ErrorCode::InvalidRequest, "invalid_params", r.message),
        Reason::InvalidRequest => err(ErrorCode::InvalidRequest, "invalid_request", r.message),
        Reason::PayloadTooLarge => err(ErrorCode::InvalidRequest, "payload_too_large", r.message),
        Reason::BrainFenced => err(ErrorCode::FailedPrecondition, "brain_fenced", r.message),
        _ => err(ErrorCode::Conflict, "thread_not_sendable", r.message),
    }
}

pub fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

pub fn internal(e: impl std::fmt::Display) -> SurfaceResult {
    err(ErrorCode::Internal, "internal", e.to_string())
}

/// Initial and capped exponential backoff between remote Pen 2 `thread.wait` retries while a
/// remote thread is waiting in `needs_human`, preventing zero-backoff WS handshake hot-loops.
pub const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL: Duration = Duration::from_secs(2);

pub const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub struct RemoteMailboxWatchConfig {
    pub max_total: Duration,
    pub needs_human_initial_backoff: Duration,
    pub needs_human_max_backoff: Duration,
}

pub struct RemoteMailboxWatchTarget<'a> {
    pub peer_host: &'a str,
    pub peer_id: &'a str,
    pub remote_thread: &'a ThreadId,
    pub remote_input: &'a goat2_contracts::InputId,
    pub after_seq: u64,
    pub cfg: RemoteMailboxWatchConfig,
}

pub async fn run_remote_external_mailbox_watch_loop<F, Fut>(
    host: &Host,
    target: RemoteMailboxWatchTarget<'_>,
    mut poll_once: F,
) where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let started = tokio::time::Instant::now();
    let mut cursor_seq = target.after_seq;
    let initial_backoff = target
        .cfg
        .needs_human_initial_backoff
        .min(target.cfg.needs_human_max_backoff);
    let max_backoff = target.cfg.needs_human_max_backoff.max(initial_backoff);
    let mut needs_human_backoff = initial_backoff;

    while started.elapsed() < target.cfg.max_total {
        if host.is_shutting_down() {
            break;
        }
        if !host
            .inner
            .mcp
            .external_mailboxes()
            .has_live_peer_async(
                target.peer_id.to_owned(),
                crate::core::external_mailbox::now_unix_ms(),
            )
            .await
            .unwrap_or(false)
        {
            break;
        }
        let result = poll_once(cursor_seq).await;
        match result {
            SurfaceResult::Ok { value, .. } => {
                let outcome = value["outcome"].as_str().unwrap_or("");
                if let Some(next) = value["nextAfterSeq"].as_u64() {
                    cursor_seq = cursor_seq.max(next);
                }
                match outcome {
                    "replied" | "failed" => {
                        let kind = if outcome == "failed" {
                            crate::api::MailboxMessageKind::Error
                        } else {
                            crate::api::MailboxMessageKind::Reply
                        };
                        let raw_text = value["replyText"]
                            .as_str()
                            .or_else(|| value["reason"].as_str())
                            .unwrap_or("");
                        let text = crate::core::external_mailbox::truncate_utf8(
                            if raw_text.is_empty() {
                                "(empty reply)"
                            } else {
                                raw_text
                            },
                            crate::core::external_mailbox::MAILBOX_MAX_MESSAGE_BYTES,
                        );
                        let dedup_key = crate::core::external_mailbox::auto_reply_dedup_key(
                            target.peer_host,
                            target.remote_thread.as_str(),
                            target.remote_input.as_str(),
                        );
                        match host
                            .inner
                            .mcp
                            .external_mailboxes()
                            .send_async(
                                target.peer_id.to_owned(),
                                target.remote_thread.as_str().to_owned(),
                                target.peer_host.to_owned(),
                                kind,
                                text,
                                Some(target.remote_input.as_str().to_owned()),
                                Some(dedup_key),
                                None,
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await
                        {
                            Ok(_)
                            | Err(crate::core::external_mailbox::MailboxError::NotFound(_)) => {}
                            Err(err) => {
                                tracing::warn!(target: "goat2_host_core::core::mcp_ops",
                                    peer_id = %target.peer_id,
                                    peer_host = %target.peer_host,
                                    thread_id = target.remote_thread.as_str(),
                                    input_id = target.remote_input.as_str(),
                                    error = ?err,
                                    "failed to auto-mirror remote reply into external mailbox"
                                );
                            }
                        }
                        break;
                    }
                    "still_running" => {
                        needs_human_backoff = initial_backoff;
                    }
                    "needs_human" => {
                        let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                        if remaining.is_zero() || host.is_shutting_down() {
                            break;
                        }
                        let sleep_for = needs_human_backoff.min(remaining);
                        if !sleep_for.is_zero() {
                            tokio::time::sleep(sleep_for).await;
                        }
                        needs_human_backoff =
                            needs_human_backoff.saturating_mul(2).min(max_backoff);
                    }
                    _ => break,
                }
            }
            SurfaceResult::NeedsHuman { .. } => {
                let remaining = target.cfg.max_total.saturating_sub(started.elapsed());
                if remaining.is_zero() || host.is_shutting_down() {
                    break;
                }
                let sleep_for = needs_human_backoff.min(remaining);
                if !sleep_for.is_zero() {
                    tokio::time::sleep(sleep_for).await;
                }
                needs_human_backoff = needs_human_backoff.saturating_mul(2).min(max_backoff);
            }
            SurfaceResult::Error { .. } => break,
        }
    }
}

/// Screen surfaces turned off by a built-in skill toggle in Settings: `browser` turns off tabs,
/// `phone-use` the phone surface and `computer-use` desktop apps.
pub fn disabled_screen_surfaces(
    settings: &goat2_contracts::HostSettings,
) -> crate::screen::supervisor::DisabledScreenSurfaces {
    let off = |skill: &str| settings.disabled_built_in_skills.iter().any(|s| s == skill);
    crate::screen::supervisor::DisabledScreenSurfaces {
        tab: off("browser"),
        phone: off("phone-use"),
        app: off("computer-use"),
    }
}

pub fn task_with_role_prefix(
    task: &str,
    role: Option<goat2_contracts::ThreadStartMcpRole>,
) -> String {
    use goat2_contracts::ThreadStartMcpRole as Role;
    let role_str = match role {
        None | Some(Role::General) => return task.to_owned(),
        Some(Role::Implementation) => "implementation",
        Some(Role::Research) => "research",
        Some(Role::Review) => "review",
        Some(Role::Design) => "design",
        Some(Role::Test) => "test",
    };
    format!("Act as the {role_str} sub-agent for this task.\n\n{task}")
}

#[cfg(any(test, feature = "test-support"))]
pub type PromotionRaceHook = (ThreadId, Box<dyn FnOnce() + Send>);

#[cfg(any(test, feature = "test-support"))]
pub static PROMOTION_RACE_HOOK: std::sync::Mutex<Option<PromotionRaceHook>> =
    std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-support"))]
pub fn run_promotion_race_hook(child: &ThreadId) {
    let hook = {
        let mut slot = PROMOTION_RACE_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _)| id == child) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, hook)) = hook {
        hook();
    }
}

/// Whether a thread's fold has nothing in flight for a reply wait: no run, and no input queued,
/// held for a resend, steering, steered, or starting a run.
pub fn fold_is_idle(fold: &goat2_contracts::Fold) -> bool {
    fold.active_run_id.is_none()
        && fold.queued_inputs.is_empty()
        && fold.held_inputs.is_empty()
        && fold.pending_steers.is_empty()
        && fold.steered_inputs.is_empty()
        && fold.starting_input_ids.is_empty()
}

pub fn outcome_json(o: &ChildOutcome) -> serde_json::Value {
    json!({
        "childThreadId": o.child_thread_id,
        "childRunId": o.child_run_id,
        "status": o.status,
        "summary": o.summary,
        "cursor": o.cursor,
    })
}
