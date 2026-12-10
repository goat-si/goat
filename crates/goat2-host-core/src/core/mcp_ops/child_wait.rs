//! Host methods for child waits and continued child rounds.

use super::*;

impl Host {
    pub(crate) async fn wait_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout_ms: Option<u64>,
    ) -> SurfaceResult {
        let max = self.inner.opts.max_wait;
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
            let card = self.inner.store.card(child);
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
                                    #[cfg(test)]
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

    pub(super) async fn wait_started_child(
        &self,
        caller: &Caller,
        child: &ThreadId,
        timeout: Duration,
        mut rx: tokio::sync::oneshot::Receiver<ChildOutcome>,
        promotion: tokio::sync::oneshot::Receiver<crate::core::wait_promotion::PromotionSignal>,
    ) -> SurfaceResult {
        let parked = self.park_caller(caller);
        let mut promoted = None;
        let waited = tokio::select! {
            biased;
            signal = promotion => match signal {
                Ok(signal) => {
                    rx.close();
                    match rx.try_recv() {
                        Ok(outcome) => Some(Ok(Ok(outcome))),
                        Err(_) => {
                            #[cfg(test)]
                            run_promotion_race_hook(child);
                            drop(rx);
                            self.prune_waiters(child);
                            self.detach_wait_mode_child(&caller.thread_id, &caller.run_id, child);
                            promoted = Some(signal);
                            None
                        }
                    }
                }
                Err(_) => Some(tokio::time::timeout(timeout, rx).await),
            },
            result = tokio::time::timeout(timeout, &mut rx) => {
                drop(rx);
                if result.is_err() { self.prune_waiters(child); }
                Some(result)
            },
        };
        if let Some(parked) = parked {
            parked.resume().await;
        }
        if let Some(signal) = promoted {
            return SurfaceResult::ok(json!({
                "released": "promoted_to_background", "backgroundReason": "queued_follow_up",
                "triggerInputId": signal.trigger_input_id, "childThreadId": child,
                "childStillRunning": self.runtime_of(child).is_some_and(|rt| rt.busy),
                "wakesOnCompletion": true,
                "next": "Answer the person's new message now; its result will wake this thread when it finishes.",
            }));
        }
        match waited.expect("promotion returned above") {
            Ok(Ok(outcome)) => {
                SurfaceResult::ok(json!({"released":"completed", "result":outcome_json(&outcome)}))
            }
            Ok(Err(_)) => SurfaceResult::ok(json!({"released":"cancelled"})),
            Err(_) => {
                self.prune_waiters(child);
                SurfaceResult::ok(json!({"released":"timeout", "waitTimedOut":true}))
            }
        }
    }

    pub(super) async fn continue_child_round(
        &self,
        caller: &Caller,
        args: ThreadStartMcpInput,
        continue_from: goat2_contracts::ProjectText,
    ) -> SurfaceResult {
        use goat2_contracts::{ThreadEnvMode, ThreadStartMcpIsolation, ThreadStartMcpRole};
        if args.capabilities.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change capabilities",
            );
        }
        if args.interaction_mode.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change interactionMode",
            );
        }
        if args.role != Some(ThreadStartMcpRole::Review) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom requires role='review'",
            );
        }
        if args.task.trim_start().starts_with('/') {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom does not accept slash-command prompts",
            );
        }
        let target_id = ThreadId::new(continue_from.as_str());
        let child = match self.own_child(caller, &target_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if self.is_thread_in_plan_mode(&caller.thread_id) && !self.is_thread_in_plan_mode(&child.id)
        {
            return crate::core::interaction_mode_escalation_denied_error("continueFrom");
        }
        if child.archived_at.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_archived",
                "cannot continue an archived child thread",
            );
        }
        if self.with_fence(child.clone()).fenced.is_some() {
            return err(
                ErrorCode::FailedPrecondition,
                "thread_fenced",
                "cannot continue a fenced child thread",
            );
        }
        if args
            .machine
            .as_ref()
            .and_then(|m| crate::mcp::remote_dispatch::resolve_target_machine(self, m))
            .is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot target a remote machine",
            );
        }
        if args.model.is_some() || args.target.is_some() {
            let resolved = match child_selection(self, &child, &args) {
                Ok(sel) => sel,
                Err(e) => return *e,
            };
            if resolved.instance_id != child.engine.model_selection.instance_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's provider",
                );
            }
            if resolved.model != child.engine.model_selection.model {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "continueFrom cannot change the child's model",
                );
            }
        }
        let child_isolation = if child
            .workspace
            .as_ref()
            .is_some_and(|w| w.mode == ThreadEnvMode::Worktree)
        {
            ThreadStartMcpIsolation::Worktree
        } else {
            ThreadStartMcpIsolation::Shared
        };
        if let Some(isolation) = args.isolation
            && isolation != child_isolation
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's isolation",
            );
        }
        if let Some(mode) = &args.runtime_mode
            && mode != &child.engine.runtime_mode
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "continueFrom cannot change the child's runtimeMode",
            );
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let review_round = json!({
            "continuedFrom": continue_from.as_str(),
            "conversation": "continued",
        });
        let continue_key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:continue:{}:{k}", caller.thread_id, child.id));
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.continue:{}:{}",
            caller.run_id,
            child.id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        if let Some(key) = &continue_key {
            let found = match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            };
            if found.is_some() {
                let started = started_json(&child, None);
                if args.mode != Some(StartMode::Wait) {
                    return SurfaceResult::ok(json!({
                        "started": started,
                        "reviewRound": review_round,
                        "deduplicated": true,
                        "completedSteps": [],
                    }));
                }
                self.record_wait_mode(&caller.run_id, &child.id);
                drop(fenced);
                let waited = self
                    .wait_child(caller, &child.id, args.timeout_ms.map(|ms| ms.min(60_000)))
                    .await;
                return match waited {
                    SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                        value: json!({
                            "started": started,
                            "reviewRound": review_round,
                            "deduplicated": true,
                            "completedSteps": [],
                            "wait": value,
                        }),
                        meta,
                        images: Vec::new(),
                    },
                    other => other,
                };
            }
        }
        if self.runtime_of(&child.id).is_some_and(|rt| rt.busy) {
            return err(
                ErrorCode::Conflict,
                "thread_busy",
                "cannot continue a child thread that is still running",
            );
        }
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                self.child_budget_message(),
                true,
            );
        };
        // Record the new review round on the parent log before starting the child input so the
        // parent timeline reflects every round (v1 delegated_task.review-continue).
        let already_recorded = if args.client_request_id.is_some() {
            match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::ChildStarted(c) if c.by_item_id == by_item_id),
                ),
                Err(e) => return *e,
            }
        } else {
            false
        };
        let _registration = self
            .inner
            .child_registrations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let child_fold = self.inner.store.fold(&child.id);
        let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
        if child_fold.is_some_and(|fold| fold.report.is_some())
            && let Err(e) = self.append(
                &child.id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        report: Some(None),
                        ..Default::default()
                    },
                ))],
            )
        {
            return internal(e);
        }
        let registration_known = self
            .inner
            .store
            .fold(&caller.thread_id)
            .is_some_and(|fold| {
                fold.running_child_registrations.iter().any(|registration| {
                    registration.child_thread_id == child.id
                        && registration.accepted_inputs_before == accepted_inputs_before
                })
            });
        let mut events = Vec::new();
        if !registration_known {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    child_registration: Some(goat2_contracts::ChildRegistration {
                        child_thread_id: child.id.clone(),
                        accepted_inputs_before,
                    }),
                    ..Default::default()
                },
            )));
        }
        if !already_recorded {
            events.push(LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            }));
        }
        if !events.is_empty()
            && let Err(e) = self.append(&caller.thread_id, events)
        {
            return internal(e);
        }
        drop(_registration);
        if self
            .inner
            .bot
            .scheduled_tasks()
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .bot
                .scheduled_tasks()
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            let (guard, promotion) = self.register_inflight_wait(
                &caller.thread_id,
                &caller.run_id,
                crate::core::wait_promotion::InflightWaitKind::StartWait,
                Some(&child.id),
            );
            (
                self.add_waiter_with_detached(
                    &child.id,
                    &caller.thread_id,
                    caller.run_id.clone(),
                    guard.detached_flag(),
                    false,
                ),
                guard,
                promotion,
            )
        });
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: args.task,
            attachments: Vec::new(),
            mode: None,
            client_request_id: continue_key.unwrap_or_else(|| {
                format!(
                    "mcp:{}:continue:{}:{}",
                    caller.thread_id,
                    child.id,
                    new_id("call")
                )
            }),
            model_override: None,
        };
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        self.inner.screen.record_pending_dispatched_input(
            &child.id,
            &input.client_request_id,
            &caller.thread_id,
            &caller.run_id,
        );
        if let Err(r) = ask(self, &child.id, |tx| Msg::Input(input, tx)).await {
            return internal(r.message);
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some((rx, _guard, promotion)) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "reviewRound": review_round,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let mut result = self
            .wait_started_child(caller, &child.id, timeout, rx, promotion)
            .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            value["started"] = started;
            value["reviewRound"] = review_round;
        }
        result
    }
}
