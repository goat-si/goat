//! Host methods for child waits and continued child rounds.

use tokio::sync::broadcast::error::RecvError;

use super::*;
use crate::api::CardUpdate;

/// How long a continued round waits for the parent's log to record the end of the last one.
const LAST_ROUND_REPORT_WAIT: Duration = Duration::from_secs(2);

impl McpSurface {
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

    fn counts_as_running(&self, parent: &ThreadId, child: &ThreadId) -> bool {
        (self.store().fold(parent)).is_some_and(|fold| fold.running_child_ids.contains(child))
    }

    /// A child goes idle before its parent's actor writes `child.reported`, and the store takes no
    /// new `child.started` until then. Waits for that line, up to [LAST_ROUND_REPORT_WAIT]. The
    /// caller must not hold the parent's fence: the parent's actor may need it before the report.
    async fn wait_last_round_reported(&self, parent: &ThreadId, child: &ThreadId) {
        let mut cards = self.subscribe_card_updates();
        let reported = async {
            while self.counts_as_running(parent, child)
                && !self.runtime_of(child).is_some_and(|rt| rt.busy)
            {
                loop {
                    match cards.recv().await {
                        Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card))
                            if card.id != *parent => {}
                        Ok(_) | Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                    }
                }
            }
        };
        let _ = tokio::time::timeout(LAST_ROUND_REPORT_WAIT, reported).await;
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
        // Before the checks below, so they read the state after the wait.
        self.wait_last_round_reported(&caller.thread_id, &target_id)
            .await;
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
            let resolved = match child_selection(self, &child, &args, true) {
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
        // As thread.send: an archived child takes no agent message (#7240).
        if child.archived_at.is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "the child thread is archived; unarchive it before continuing it",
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
            .child_registrations()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Decided under the registration lock and before the first write. A round this call already
        // recorded is the one the fold counts: it only lacks its input.
        if !already_recorded && self.counts_as_running(&caller.thread_id, &child.id) {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "thread_busy",
                "the child's last round is not recorded as finished yet; try again shortly",
                true,
            );
        }
        let child_fold = self.store().fold(&child.id);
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
        let registration_known = self.store().fold(&caller.thread_id).is_some_and(|fold| {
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
            .bot_state()
            .scheduled_tasks()
            .is_scheduled_task_origin(&self.0, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.bot_state()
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
            quoted_message: None,
            trigger: None,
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
        self.screen_state().record_pending_dispatched_input(
            &child.id,
            &input.client_request_id,
            &caller.thread_id,
            &caller.run_id,
            self.store().last_seq(&caller.thread_id),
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
        let max = self.options().max_wait;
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
