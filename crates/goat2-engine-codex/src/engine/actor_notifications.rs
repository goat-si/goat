//! App-server notifications: items, output, subagent threads and their activity.

use super::*;

impl Actor {
    pub(super) async fn on_notification(&mut self, notification: Notification) {
        match &notification {
            Notification::GoalUpdated {
                thread_id,
                status,
                goal,
            } if *thread_id == self.codex_thread => {
                self.goal_revision = self.goal_revision.wrapping_add(1);
                if self.goal_activating && self.goal_activation_stopped {
                    return;
                }
                self.goal_active = status == "active";
                if let Some(goal) = provider_goal(goal) {
                    self.observe_goal(goal);
                }
                // A goal that is no longer active ends a run held for its next turn (v1
                // releaseGoalHold, CodexAdapterV2.ts:4106-4118).
                if !self.goal_active && !self.goal_activating {
                    self.release_hold();
                }
                return;
            }
            Notification::GoalCleared { thread_id } if *thread_id == self.codex_thread => {
                self.goal_revision = self.goal_revision.wrapping_add(1);
                self.goal_active = false;
                self.observe_goal(None);
                if !self.goal_activating {
                    self.release_hold();
                }
                return;
            }
            // A native subagent's goal is its own.
            Notification::GoalUpdated { .. } | Notification::GoalCleared { .. } => return,
            _ => {}
        }
        // Turns, items and status of another Codex thread belong to a native subagent of this
        // one (v1 child turn contexts), never to this thread's own turns or its start guard.
        if notification_thread(&notification).is_some_and(|t| t != self.codex_thread) {
            self.on_child_notification(notification);
            return;
        }
        if matches!(
            notification,
            Notification::ThreadStatusChanged { .. }
                | Notification::TurnStarted(_)
                | Notification::TurnCompleted(_)
        ) {
            self.status_gen += 1;
        }
        match notification {
            Notification::ThreadStatusChanged { status, .. } => {
                self.thread_active = status.is_active();
                if matches!(status, ThreadStatusWire::Idle | ThreadStatusWire::NotLoaded) {
                    self.native_running = None;
                }
                self.after_quiet().await;
            }
            Notification::TurnStarted(n) => {
                let turn = n.turn.id;
                match self.owned.as_mut() {
                    Some(owned) if owned.turn_id == turn => {
                        owned.started = true;
                        self.announce();
                        let mut ready: Vec<u64> = self
                            .steers
                            .iter()
                            .filter(|(_, s)| s.start_deadline.is_some() && s.turn_id == turn)
                            .map(|(id, _)| *id)
                            .collect();
                        ready.sort_unstable();
                        for id in ready {
                            self.send_steer(id);
                        }
                    }
                    // The goal's next turn, while the run waits for it: it joins the run (v1
                    // goalHolds, CodexAdapterV2.ts:4044-4066).
                    Some(owned) if owned.hold.is_some() => {
                        owned.hold = None;
                        owned.turn_id = turn.clone();
                        owned.started = true;
                        owned.saw_user_message = false;
                        owned.hook_block_reason = None;
                        owned.answered_turn = None;
                        owned.reported_hooks.clear();
                        let host_turn = owned.host_turn.clone();
                        self.turn_aliases.push_back((turn, host_turn.clone()));
                        while self.turn_aliases.len() > TURN_ALIASES {
                            self.turn_aliases.pop_front();
                        }
                        self.announce();
                        let mut ready: Vec<u64> = self
                            .steers
                            .iter()
                            .filter(|(_, s)| s.start_deadline.is_some() && s.turn_id == host_turn)
                            .map(|(id, _)| *id)
                            .collect();
                        ready.sort_unstable();
                        for id in ready {
                            self.send_steer(id);
                        }
                    }
                    // A goal turn no run owns (Codex continues an active goal right after a
                    // resume, or after a run ended): the goal is paused and the turn stopped, so
                    // it never works unseen and the thread stays free (v1
                    // CodexAdapterV2.ts:4066-4095).
                    None if self.goal_active || self.goal_pausing > 0 => {
                        self.stopped_turns.insert(turn.clone());
                        self.native_running = Some(turn.clone());
                        let targets = vec![(self.codex_thread.clone(), turn)];
                        if self.goal_active {
                            self.spawn_goal_pause(targets);
                        } else {
                            self.spawn_interrupts(targets);
                        }
                    }
                    _ => self.native_running = Some(turn),
                }
            }
            Notification::TurnCompleted(n) => {
                let turn = n.turn.id.clone();
                if self.owned.as_ref().is_some_and(|o| o.turn_id == turn) {
                    // Output still held back for a command of this turn goes out before the end.
                    let mut held: Vec<String> = self
                        .owned
                        .as_ref()
                        .map(|o| o.outputs.keys().cloned().collect())
                        .unwrap_or_default();
                    held.sort();
                    for item in held {
                        self.finish_output(&turn, &item);
                    }
                    let owned = self.owned.take().expect("owned turn");
                    let host_turn = owned.host_turn.clone();
                    let outcome = match n.turn.status {
                        Some(TurnStatusWire::Completed) if owned.interrupting => {
                            TurnOutcome::Interrupted
                        }
                        Some(TurnStatusWire::Completed) => {
                            if let Some(reason) = owned.hook_block_reason.clone()
                                && (!owned.saw_user_message || owned.answered_turn.is_none())
                            {
                                TurnOutcome::Failed { reason }
                            } else {
                                // A turn that ran proves the instance's credentials work.
                                let _ = self.rejected.report(&self.instance, owned.ticket, false);
                                TurnOutcome::Done
                            }
                        }
                        Some(TurnStatusWire::Interrupted) => TurnOutcome::Interrupted,
                        Some(TurnStatusWire::Failed)
                            if n.turn.error.as_ref().is_some_and(|e| e.is_unauthorized()) =>
                        {
                            // Owner decision: refused credentials (a wrong API key) show on the
                            // provider, not only as a failed turn. A turn that started before a
                            // newer sign-in or turn is stale and asks for nothing.
                            if self.rejected.report(&self.instance, owned.ticket, true) {
                                self.emit(EngineEvent::AuthRequired {
                                    key: None,
                                    turn_id: Some(host_turn.clone()),
                                    url: None,
                                    message: CREDENTIALS_REJECTED.into(),
                                });
                            }
                            TurnOutcome::Failed {
                                reason: CREDENTIALS_REJECTED_REASON.into(),
                            }
                        }
                        Some(TurnStatusWire::Failed) => {
                            // Only `usageLimitExceeded` is a usage limit; a rate limit fails the
                            // turn like every other provider error (Retry sends it again).
                            if let Some(err) = n
                                .turn
                                .error
                                .as_ref()
                                .filter(|e| crate::retry::is_usage_limit(e))
                            {
                                let now = now_ms();
                                let reset_at = self.usage_limit_reset_at(err, now);
                                let message = crate::retry::error_text(err).to_owned();
                                self.emit(EngineEvent::UsageLimited {
                                    turn_id: Some(host_turn.clone()),
                                    message,
                                    reset_at,
                                });
                            }
                            TurnOutcome::Failed {
                                reason: n
                                    .turn
                                    .error
                                    .as_ref()
                                    .map(|e| e.message.clone())
                                    .unwrap_or_else(|| "the turn failed".into()),
                            }
                        }
                        _ => TurnOutcome::Failed {
                            reason: "Codex ended the turn without a final status".into(),
                        },
                    };
                    // With the goal active Codex starts the next turn by itself: the run stays
                    // open for it (v1 holdsForGoal, CodexAdapterV2.ts:5955-5965, 5531-5575).
                    let holds = matches!(outcome, TurnOutcome::Done)
                        && (self.goal_active
                            || (self.goal_activating && !self.goal_activation_stopped))
                        && !owned.interrupting;
                    self.stopped_turns.remove(&turn);
                    self.remember_settled(turn.clone());
                    self.stop_deadline = None;
                    // Subagents of a turn GOAT stopped that run no turn of their own end with it.
                    for emit in self.subagents.sweep(&turn) {
                        self.emit_subagent(emit);
                    }
                    if holds {
                        let mut owned = owned;
                        owned.started = false;
                        owned.hold = Some((
                            outcome,
                            if self.goal_activating {
                                far_future()
                            } else {
                                Instant::now() + self.options.goal_continuation_grace
                            },
                        ));
                        self.owned = Some(owned);
                    } else if self
                        .steers
                        .values()
                        .any(|s| s.start_deadline.is_none() && s.turn_id == host_turn)
                    {
                        self.decline_waiting_steers(&host_turn);
                        let mut owned = owned;
                        owned.pending_finish = Some(outcome);
                        self.owned = Some(owned);
                    } else {
                        self.cancel_unread_steers(&host_turn, owned.accepted_steers);
                        self.decline_waiting_steers(&host_turn);
                        self.last_finished_host_turn = Some(host_turn.clone());
                        self.emit(EngineEvent::TurnFinished {
                            turn_id: host_turn,
                            outcome,
                        });
                    }
                } else {
                    if self.native_running.as_deref() == Some(turn.as_str()) {
                        self.native_running = None;
                    }
                    self.stopped_turns.remove(&turn);
                    // A late turn/start answer for this turn may still come: it then finds the
                    // turn ended and stops nothing.
                    self.remember_settled(turn.clone());
                }
                self.late_stops.remove(&turn);
                self.late_deferred.remove(&turn);
                self.after_quiet().await;
            }
            Notification::ItemStarted(n) => {
                if let crate::protocol::server::ThreadItem::FileChange { id, changes, .. } = &n.item
                {
                    self.file_change_kinds.insert(
                        id.clone(),
                        changes
                            .iter()
                            .map(|c| (c.path.clone(), c.kind.clone()))
                            .collect(),
                    );
                }
                let activity = matches!(
                    &n.item,
                    crate::protocol::server::ThreadItem::SubAgentActivity { kind, .. }
                        if kind.as_deref() == Some("started")
                )
                .then(|| n.clone());
                self.on_item_started(n);
                if let Some(n) = activity {
                    self.register_activity(&n);
                }
            }
            Notification::ItemCompleted(n) => {
                if self.on_subagent_item(&n) {
                    return;
                }
                if self.owned.as_ref().is_none_or(|o| o.turn_id != n.turn_id) {
                    return;
                }
                if let Some(id) = n.item.id() {
                    self.file_change_kinds.remove(id);
                }
                if matches!(
                    n.item,
                    crate::protocol::server::ThreadItem::UserMessage { .. }
                ) && let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id)
                {
                    owned.saw_user_message = true;
                }
                if let crate::protocol::server::ThreadItem::UserMessage {
                    client_id: Some(cid),
                    ..
                } = &n.item
                {
                    let completed_steer = if let Some(owned) =
                        self.owned.as_mut().filter(|o| o.turn_id == n.turn_id)
                    {
                        if let Some(input_ids) = owned.accepted_steers.remove(cid) {
                            Some((owned.host_turn.clone(), input_ids))
                        } else {
                            let in_flight = self.steers.values().any(|s| {
                                s.inputs.first().is_some_and(|i| i.input_id.as_str() == cid)
                            });
                            if in_flight {
                                owned.consumed_client_ids.insert(cid.clone());
                            }
                            None
                        }
                    } else {
                        None
                    };
                    if let Some((turn_id, input_ids)) = completed_steer {
                        self.emit(EngineEvent::SteerUpdated {
                            turn_id,
                            input_ids,
                            status: SteerStatus::Completed,
                        });
                    }
                }
                if let crate::protocol::server::ThreadItem::Sleep { id, .. } = &n.item {
                    self.emit(EngineEvent::ToolWait {
                        turn_id: n.turn_id.clone(),
                        item_id: ItemId::new(id.as_str()),
                        waiting: false,
                    });
                }
                // What the command printed last streams before its completed item.
                let mut had_streamed_output = false;
                if let Some(id) = n.item.id().map(str::to_string) {
                    had_streamed_output = self
                        .owned
                        .as_ref()
                        .and_then(|o| o.outputs.get(&id))
                        .is_some_and(crate::output::CommandOutput::has_sent);
                    self.finish_output(&n.turn_id, &id);
                    if let Some(owned) = self.owned.as_mut() {
                        owned.completed.insert(id);
                    }
                }
                let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
                    return;
                };
                if let crate::protocol::server::ThreadItem::AgentMessage {
                    id,
                    text,
                    phase,
                    delivery,
                    ..
                } = &n.item
                    && delivery.as_deref() != Some("async")
                    && matches!(phase.as_deref(), None | Some("final_answer"))
                {
                    if text.trim().is_empty() {
                        if owned.answered_turn.as_deref() == Some(n.turn_id.as_str())
                            && !owned.streamed_text.contains(id)
                        {
                            return;
                        }
                    } else {
                        owned.answered_turn = Some(n.turn_id.clone());
                    }
                }
                let reserved = n.item.id().and_then(|id| owned.positions.remove(id));
                let ctx = ItemContext {
                    thread_id: &self.spec_thread,
                    codex_thread_id: &self.codex_thread,
                    turn_id: &n.turn_id,
                    ordinal: reserved.map_or(owned.ordinal, |(ordinal, _)| ordinal),
                    started_at_ms: n.started_at_ms.or(reserved.and_then(|(_, at)| at)),
                    completed_at_ms: n.completed_at_ms.unwrap_or_else(now_ms),
                    root: Some(self.cwd.as_str()),
                };
                if let Some(mut item) = items::completed_item(&n.item, &ctx) {
                    if had_streamed_output
                        && matches!(
                            &n.item,
                            crate::protocol::server::ThreadItem::CommandExecution {
                                aggregated_output,
                                ..
                            } if aggregated_output.as_deref().is_none_or(str::is_empty)
                        )
                        && let goat2_contracts::TurnItemBody::CommandExecution {
                            output,
                            output_omitted,
                            ..
                        } = &mut item.body
                    {
                        // Live deltas streamed for this command, yet the final aggregatedOutput was
                        // null or empty: mark omitted so detail reads never mislabel it as empty.
                        *output = None;
                        *output_omitted = Some(true);
                    }
                    if reserved.is_none() {
                        owned.ordinal += 1;
                    }
                    // Codex's native `imageView` (`tools.view_image`) and file-saved
                    // `imageGeneration` items report only the image file path (often in a scratch
                    // dir outside the workspace). Read the raster image off-thread here so the host
                    // persists it into the thread's `blobs/` before scratch files change or vanish.
                    let image_file_path = match &n.item {
                        crate::protocol::server::ThreadItem::ImageView {
                            path: Some(path), ..
                        } => Some(path.clone()),
                        crate::protocol::server::ThreadItem::ImageGeneration {
                            saved_path: Some(path),
                            ..
                        } if item.status == goat2_contracts::TurnItemStatus::Completed => {
                            Some(path.clone())
                        }
                        _ => None,
                    };
                    if let Some(path) = image_file_path {
                        let cwd = self.cwd.clone();
                        if let Ok(Some(block)) = tokio::task::spawn_blocking(move || {
                            crate::detail::load_raster_image_block(&path, Some(&cwd))
                        })
                        .await
                            && let goat2_contracts::TurnItemBody::DynamicTool {
                                output,
                                output_omitted,
                                ..
                            } = &mut item.body
                        {
                            *output = Some(serde_json::Value::Array(vec![block]));
                            *output_omitted = None;
                        }
                    }
                    let locator = n.item.id().map(|item_id| EngineItemLocator {
                        turn_id: n.turn_id.clone(),
                        item_id: item_id.to_string(),
                    });
                    self.emit(EngineEvent::ItemCompleted {
                        turn_id: n.turn_id,
                        item: Box::new(item),
                        locator,
                    });
                }
            }
            Notification::AgentMessageDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                if !d.delta.trim().is_empty()
                    && let Some(owned) = self.owned.as_mut()
                {
                    owned.streamed_text.insert(d.item_id.clone());
                }
                self.emit(EngineEvent::TextDelta {
                    turn_id: d.turn_id,
                    item_id: ItemId::new(d.item_id),
                    text: d.delta,
                });
            }
            Notification::PlanDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                self.emit(EngineEvent::ContentDelta {
                    turn_id: d.turn_id,
                    item_id: ItemId::new(d.item_id),
                    stream_kind: goat2_contracts::ContentStreamKind::PlanText,
                    text: d.delta,
                });
            }
            Notification::ReasoningSummaryDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                self.emit(EngineEvent::ContentDelta {
                    turn_id: d.turn_id,
                    item_id: ItemId::new(d.item_id),
                    stream_kind: goat2_contracts::ContentStreamKind::ReasoningSummaryText,
                    text: d.delta,
                });
            }
            Notification::ReasoningTextDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                self.emit(EngineEvent::ContentDelta {
                    turn_id: d.turn_id,
                    item_id: ItemId::new(d.item_id),
                    stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
                    text: d.delta,
                });
            }
            Notification::TurnPlanUpdated(n)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == n.turn_id) =>
            {
                let plan_item_key = format!("plan:{}", n.turn_id);
                let now = now_ms();
                let (ordinal, started_at_ms) = {
                    let Some(owned) = self.owned.as_mut() else {
                        return;
                    };
                    if let Some(&(ord, started)) = owned.positions.get(&plan_item_key) {
                        (ord, started)
                    } else {
                        let ord = owned.ordinal;
                        owned.ordinal += 1;
                        owned
                            .positions
                            .insert(plan_item_key.clone(), (ord, Some(now)));
                        (ord, Some(now))
                    }
                };
                let steps = n
                    .plan
                    .into_iter()
                    .enumerate()
                    .map(|(idx, step)| {
                        let status = match step.status.as_str() {
                            "completed" => goat2_contracts::PlanStepStatus::Completed,
                            "inProgress" | "in_progress" | "running" => {
                                goat2_contracts::PlanStepStatus::Running
                            }
                            _ => goat2_contracts::PlanStepStatus::Pending,
                        };
                        goat2_contracts::PlanStep {
                            id: format!("plan-{}-{}", n.turn_id, idx + 1),
                            text: step.step,
                            status,
                            duration_anchor_at: None,
                            duration_ms: None,
                        }
                    })
                    .collect();
                let explanation = n
                    .explanation
                    .map(|e| e.trim().to_owned())
                    .filter(|e| !e.is_empty());
                let ts = approvals::timestamp(now);
                let started_at = started_at_ms.map(approvals::timestamp);
                let item = goat2_contracts::TurnItem {
                    id: ItemId::new(plan_item_key.clone()),
                    thread_id: self.spec_thread.clone(),
                    run_id: None,
                    provider_thread_id: Some(self.codex_thread.clone()),
                    provider_turn_id: Some(n.turn_id.clone()),
                    native_item_ref: Some(goat2_contracts::NativeItemRef {
                        driver: "codex".into(),
                        native_id: Some(plan_item_key.clone()),
                        strength: goat2_contracts::NativeRefStrength::Strong,
                        fingerprint: None,
                        ordinal: None,
                    }),
                    parent_item_id: None,
                    ordinal,
                    status: goat2_contracts::TurnItemStatus::Completed,
                    title: None,
                    started_at,
                    completed_at: Some(ts.clone()),
                    updated_at: ts,
                    body: goat2_contracts::TurnItemBody::TodoList {
                        plan_id: goat2_contracts::PlanId::from(plan_item_key),
                        steps,
                        explanation,
                    },
                };
                self.emit(EngineEvent::ItemCompleted {
                    turn_id: n.turn_id,
                    item: Box::new(item),
                    locator: None,
                });
            }
            // v1 CodexAdapterV2.ts item/commandExecution/outputDelta (916b5ccc1b2): a running
            // command's output streams live under its item id (never stored; the completed item
            // keeps no output). v1 has no file-change output stream (Codex no longer sends one).
            Notification::CommandOutputDelta(d)
                if self.owned.as_ref().is_some_and(|o| o.turn_id == d.turn_id) =>
            {
                let owned = self.owned.as_mut().expect("owned turn");
                if owned.completed.contains(&d.item_id) {
                    return;
                }
                let ready = owned
                    .outputs
                    .entry(d.item_id.clone())
                    .or_default()
                    .push(&self.output_redaction, &d.delta);
                if let Some(text) = ready {
                    self.emit_output(d.turn_id, d.item_id, text);
                }
            }
            // v1 CodexAdapterV2.ts account/rateLimits/updated: the account's limits on native
            // OpenAI sessions, or live turn-driven response-header limits on routed endpoints once
            // a turn has run (never pre-turn sign-in readings).
            Notification::RateLimitsUpdated(update) => {
                if self.usage_route == UsageRouteState::Routed {
                    if self.owned.is_some()
                        || self.last_finished_host_turn.is_some()
                        || self.thread_active
                    {
                        self.usage.on_update_routed(update);
                        self.report_usage();
                    }
                } else {
                    self.usage.on_update(update);
                    self.report_usage();
                }
            }
            Notification::TokenUsageUpdated { turn_id, usage, .. } => {
                let target_turn = match (&turn_id, &self.owned) {
                    (Some(t), Some(o)) if o.turn_id == *t => Some(t.clone()),
                    (None, Some(o)) => Some(o.turn_id.clone()),
                    _ => None,
                };
                if let Some(turn_id) = target_turn
                    && let Some(snapshot) = crate::usage::parse_token_usage(&usage)
                {
                    self.emit(EngineEvent::TokenUsage {
                        turn_id: Some(turn_id),
                        usage: snapshot,
                    });
                }
            }
            // Codex retries its provider for the run's turn (v1 CodexAdapterV2.ts:4121): the host
            // shows the wait and gives up when its budget runs out. A final error (no willRetry)
            // comes back with the turn's completion.
            Notification::Error(n) if n.will_retry => {
                if let Some(owned) = self.owned.as_mut()
                    && owned.turn_id == n.turn_id
                {
                    let now = now_ms();
                    let (mut failure, retry) =
                        crate::retry::retry(&n.error, owned.retry_attempt, now, &self.codex_zone);
                    owned.retry_attempt = Some(retry.attempt);
                    let turn_id = owned.host_turn.clone();
                    let is_usage_limit =
                        failure.class == goat2_contracts::ProviderFailureClass::UsageLimit;
                    let reset_at = if is_usage_limit {
                        // The account's rate-limit snapshot first, then the reset the text names.
                        let resolved = self
                            .usage
                            .usage_limit_reset_at(now)
                            .or_else(|| failure.reset_at.clone().flatten());
                        failure.reset_at = resolved.clone().map(Some);
                        resolved
                    } else {
                        None
                    };
                    let usage_msg = is_usage_limit.then(|| failure.message.clone());
                    self.emit(EngineEvent::ProviderRetry {
                        turn_id: turn_id.clone(),
                        failure,
                        retry,
                    });
                    if let Some(message) = usage_msg {
                        self.emit(EngineEvent::UsageLimited {
                            turn_id: Some(turn_id),
                            message,
                            reset_at,
                        });
                    }
                }
            }
            Notification::HookStarted(_) => {}
            Notification::HookCompleted(n) => {
                self.on_hook_completed(n);
            }
            Notification::ServerRequestResolved { request_id, .. } => {
                let key = self
                    .pending
                    .iter()
                    .find(|(_, p)| p.rpc_id == request_id)
                    .map(|(k, _)| k.clone());
                if let Some(key) = key {
                    self.pending.remove(&key);
                    self.emit(EngineEvent::RequestClosed { key });
                }
            }
            _ => {}
        }
    }

    /// The reset of a usage-limit `err` at `now_ms`: the account's rate-limit snapshot
    /// (`account/rateLimits/updated`, built from Codex's reset headers) first, then the reset time
    /// the error text names, read in the Codex process's time zone.
    fn usage_limit_reset_at(
        &self,
        err: &crate::protocol::client::TurnError,
        now_ms: i64,
    ) -> Option<String> {
        self.usage
            .usage_limit_reset_at(now_ms)
            .or_else(|| crate::retry::text_reset_at(err, now_ms, &self.codex_zone))
    }

    /// v1 CodexAdapterV2.ts item/started (916b5ccc1b2): a command, MCP or dynamic tool, web
    /// search, image generation or context compaction of the owned turn shows as a running item
    /// (live only, [EngineEvent::ItemStarted]); its item/completed, with the same id and the
    /// position taken here, supersedes it. A file change shows only when it completes (v1 records
    /// its change kinds at start and emits nothing).
    pub(super) fn on_item_started(&mut self, n: crate::protocol::server::ItemNotification) {
        use crate::protocol::server::ThreadItem;
        // v1 takes a position at start for every item but reasoning; the user's own message is
        // the host's input, never a driver item.
        if matches!(
            n.item,
            ThreadItem::Reasoning { .. } | ThreadItem::UserMessage { .. }
        ) {
            return;
        }
        let running = matches!(
            n.item,
            ThreadItem::CommandExecution { .. }
                | ThreadItem::McpToolCall { .. }
                | ThreadItem::DynamicToolCall { .. }
                | ThreadItem::WebSearch { .. }
                | ThreadItem::ImageGeneration { .. }
                | ThreadItem::ContextCompaction { .. }
        );
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let Some(id) = n.item.id() else {
            return;
        };
        let ordinal = match owned.positions.get(id) {
            Some((ordinal, _)) => *ordinal,
            None => {
                let ordinal = owned.ordinal;
                owned.ordinal += 1;
                owned
                    .positions
                    .insert(id.to_string(), (ordinal, n.started_at_ms));
                ordinal
            }
        };
        // A `sleep` is no item of its own (v1 shows nothing for it), but the turn waits on it,
        // up to minutes: the host counts it as in flight until its item/completed.
        if matches!(n.item, ThreadItem::Sleep { .. }) {
            self.emit(EngineEvent::ToolWait {
                turn_id: n.turn_id.clone(),
                item_id: ItemId::new(id),
                waiting: true,
            });
            return;
        }
        if !running {
            return;
        }
        let ctx = ItemContext {
            thread_id: &self.spec_thread,
            codex_thread_id: &self.codex_thread,
            turn_id: &n.turn_id,
            ordinal,
            started_at_ms: n.started_at_ms,
            completed_at_ms: n.started_at_ms.unwrap_or_else(now_ms),
            root: Some(self.cwd.as_str()),
        };
        if let Some(item) = items::started_item(&n.item, &ctx) {
            self.emit(EngineEvent::ItemStarted {
                turn_id: n.turn_id.clone(),
                item: Box::new(item),
            });
        }
    }

    /// A command's held-back output, when it completes or its turn ends.
    pub(super) fn finish_output(&mut self, turn_id: &str, item_id: &str) {
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == turn_id) else {
            return;
        };
        let Some(mut output) = owned.outputs.remove(item_id) else {
            return;
        };
        if let Some(text) = output.finish(&self.output_redaction) {
            self.emit_output(turn_id.to_string(), item_id.to_string(), text);
        }
    }

    // ---- native subagents (src/subagents.rs) ----

    /// A subagent's change as events: SubagentUpdate (idle protection and progress), then its
    /// item, running (ItemStarted, live only) or ended (ItemCompleted, stored), in the GOAT turn
    /// that spawned it.
    pub(super) fn emit_subagent(&self, emit: crate::subagents::Emit) {
        let frame = crate::subagents::Frame {
            thread_id: &self.spec_thread,
            codex_thread: &self.codex_thread,
            instance: &self.instance,
        };
        let Some(projected) = self.subagents.project(&emit, &frame, now_ms()) else {
            return;
        };
        let progress = match &projected.item.body {
            TurnItemBody::Subagent { progress, .. } => progress.clone(),
            _ => None,
        };
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: Some(projected.origin_turn.clone()),
            subagent_id: projected.subagent_id,
            status: projected.item.status.clone(),
            title: projected.item.title.clone(),
            progress,
        });
        let turn_id = projected.origin_turn;
        let item = Box::new(projected.item);
        self.emit(match emit {
            crate::subagents::Emit::Live(_) => EngineEvent::ItemStarted { turn_id, item },
            crate::subagents::Emit::Final(_) => EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator: None,
            },
        });
    }

    /// A child thread's turn or item: the subagent it belongs to (v1 child turn contexts).
    pub(super) fn on_child_notification(&mut self, notification: Notification) {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::{TurnStart, turn_status};
        match notification {
            Notification::TurnStarted(n) => {
                match self.subagents.turn_started(&n.thread_id, &n.turn.id) {
                    TurnStart::Show(emit) => self.emit_subagent(emit),
                    TurnStart::Interrupt => self.spawn_interrupt_on(&n.thread_id, &n.turn.id),
                    TurnStart::Nothing => {}
                }
            }
            Notification::TurnCompleted(n) => {
                let status = turn_status(n.turn.status);
                self.subagents.touch(&n.thread_id, now_ms());
                if let Some(emit) = self
                    .subagents
                    .turn_completed(&n.thread_id, &n.turn.id, status)
                {
                    self.emit_subagent(emit);
                }
            }
            // v1 reportSubagentProgress: the child's running command or tool is its row's line.
            Notification::ItemStarted(n) => {
                let line = match &n.item {
                    ThreadItem::CommandExecution { command, .. } => Some(command.clone()),
                    ThreadItem::McpToolCall { .. } | ThreadItem::DynamicToolCall { .. } => {
                        let ctx = ItemContext {
                            thread_id: &self.spec_thread,
                            codex_thread_id: &n.thread_id,
                            turn_id: &n.turn_id,
                            ordinal: 0,
                            started_at_ms: n.started_at_ms,
                            completed_at_ms: now_ms(),
                            root: Some(self.cwd.as_str()),
                        };
                        items::started_item(&n.item, &ctx).and_then(|item| {
                            item.title.or(match item.body {
                                TurnItemBody::DynamicTool { tool_name, .. } => tool_name,
                                _ => None,
                            })
                        })
                    }
                    _ => None,
                };
                if let Some(line) = line
                    && let Some(emit) = self.subagents.progress(&n.thread_id, &line)
                {
                    self.emit_subagent(emit);
                }
            }
            Notification::ItemCompleted(n) => {
                let at_ms = n.completed_at_ms.unwrap_or_else(now_ms);
                match &n.item {
                    // v1 :4825-4840: the child's final answer is the subagent's result; record
                    // commentary and final assistant messages as bounded model steps.
                    ThreadItem::AgentMessage {
                        text,
                        phase,
                        delivery,
                        ..
                    } => {
                        self.subagents
                            .record_model_message(&n.thread_id, text, None, at_ms);
                        if delivery.as_deref() != Some("async")
                            && matches!(phase.as_deref(), None | Some("final_answer"))
                            && let Some(emit) = self.subagents.result(&n.thread_id, text)
                        {
                            self.emit_subagent(emit);
                        }
                    }
                    ThreadItem::CommandExecution {
                        command,
                        exit_code,
                        status,
                        aggregated_output,
                        ..
                    } => {
                        let failed = exit_code.is_some_and(|code| code != 0)
                            || matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        self.subagents.record_command(
                            &n.thread_id,
                            command,
                            aggregated_output.as_deref(),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::McpToolCall {
                        server,
                        tool,
                        status,
                        error,
                        ..
                    } => {
                        let failed = error.is_some()
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = if server.is_empty() {
                            tool.clone()
                        } else {
                            format!("{server}.{tool}")
                        };
                        self.subagents.record_tool(
                            &n.thread_id,
                            &name,
                            error.as_ref().map(|e| e.message.as_str()),
                            failed,
                            at_ms,
                        );
                    }
                    ThreadItem::DynamicToolCall {
                        tool,
                        namespace,
                        status,
                        success,
                        ..
                    } => {
                        let failed = *success == Some(false)
                            || matches!(status.as_deref(), Some("failed" | "error"));
                        let name = namespace
                            .as_deref()
                            .filter(|ns| !ns.is_empty())
                            .map_or_else(|| tool.clone(), |ns| format!("{ns}.{tool}"));
                        self.subagents
                            .record_tool(&n.thread_id, &name, None, failed, at_ms);
                    }
                    ThreadItem::FileChange {
                        changes, status, ..
                    } => {
                        let failed =
                            matches!(status.as_deref(), Some("failed" | "error" | "declined"));
                        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
                        self.subagents
                            .record_file_change(&n.thread_id, &paths, failed, at_ms);
                    }
                    // A child's wait or close reports its own children's states (v1 runs
                    // updateSubagentStates for every non-spawn collab item).
                    ThreadItem::CollabAgentToolCall {
                        tool,
                        agents_states,
                        ..
                    } if tool.as_deref() != Some("spawnAgent") => {
                        for emit in self.subagents.states(agents_states) {
                            self.emit_subagent(emit);
                        }
                    }
                    _ => {}
                }
            }
            // A child thread's status never changes this thread's.
            _ => {}
        }
    }

    /// This thread's collab tool calls and subagent activity (v1 emitCompletedItem
    /// :4474-4486, :4678-4697). True when the item was one: it is never an item of its own,
    /// the subagent rows stand for it.
    pub(super) fn on_subagent_item(
        &mut self,
        n: &crate::protocol::server::ItemNotification,
    ) -> bool {
        use crate::protocol::server::ThreadItem;
        use crate::subagents::Spawn;
        let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == n.turn_id);
        match &n.item {
            ThreadItem::CollabAgentToolCall {
                id,
                tool,
                prompt,
                receiver_thread_ids,
                agents_states,
                ..
            } => {
                // v1 drops the collab items of a turn GOAT stopped.
                if self.stopped_turns.contains(&n.turn_id) {
                    return true;
                }
                let reserved = self
                    .owned
                    .as_mut()
                    .filter(|_| owned)
                    .and_then(|o| o.positions.remove(id));
                if owned && tool.as_deref() == Some("spawnAgent") {
                    // v1 registerSubagentThreads: one subagent per spawned thread, the first in
                    // the place the call took when it started.
                    let started_ms = n
                        .started_at_ms
                        .or(reserved.and_then(|(_, at)| at))
                        .unwrap_or_else(now_ms);
                    let mut first = reserved.map(|(ordinal, _)| ordinal);
                    for thread in receiver_thread_ids {
                        let ordinal = first.take().unwrap_or_else(|| {
                            let owned = self.owned.as_mut().expect("owned turn");
                            owned.ordinal += 1;
                            owned.ordinal - 1
                        });
                        if let Some(emit) = self.subagents.register(Spawn {
                            thread,
                            item_id: format!("{id}:{thread}"),
                            origin_turn: &n.turn_id,
                            ordinal,
                            started_ms,
                            prompt: prompt.as_deref().unwrap_or_default(),
                            title: None,
                        }) {
                            self.emit_subagent(emit);
                        }
                    }
                } else if owned {
                    // New input for a child from a later turn: work a Stop ended may run again.
                    self.subagents.resume(receiver_thread_ids);
                }
                for emit in self.subagents.states(agents_states) {
                    self.emit_subagent(emit);
                }
                true
            }
            ThreadItem::SubAgentActivity {
                id,
                agent_thread_id,
                kind,
                ..
            } => {
                let ended = match kind.as_deref() {
                    Some("started") => {
                        self.register_activity(n);
                        None
                    }
                    Some("interrupted") => Some(TurnItemStatus::Interrupted),
                    Some("completed") => Some(TurnItemStatus::Completed),
                    _ => None,
                };
                if let Some(status) = ended
                    && let Some(emit) = self.subagents.activity_ended(agent_thread_id, status)
                {
                    self.emit_subagent(emit);
                }
                if let Some(o) = self.owned.as_mut().filter(|_| owned) {
                    o.positions.remove(id);
                }
                true
            }
            _ => false,
        }
    }

    /// v1 registerSubagentActivity "started": a subagent named by its path, in the place the
    /// activity took in the GOAT turn that runs.
    pub(super) fn register_activity(&mut self, n: &crate::protocol::server::ItemNotification) {
        let crate::protocol::server::ThreadItem::SubAgentActivity {
            id,
            agent_path,
            agent_thread_id,
            ..
        } = &n.item
        else {
            return;
        };
        if self.subagents.is_known(agent_thread_id) {
            return;
        }
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let (ordinal, at) = match owned.positions.get(id) {
            Some(&(ordinal, at)) => (ordinal, at),
            None => {
                let ordinal = owned.ordinal;
                owned.ordinal += 1;
                owned
                    .positions
                    .insert(id.clone(), (ordinal, n.started_at_ms));
                (ordinal, n.started_at_ms)
            }
        };
        if let Some(emit) = self.subagents.register(crate::subagents::Spawn {
            thread: agent_thread_id,
            item_id: format!("{id}:{agent_thread_id}"),
            origin_turn: &n.turn_id,
            ordinal,
            started_ms: n.started_at_ms.or(at).unwrap_or_else(now_ms),
            prompt: "",
            title: Some(agent_path),
        }) {
            self.emit_subagent(emit);
        }
    }

    pub(super) fn emit_output(&self, turn_id: String, item_id: String, text: String) {
        self.emit(EngineEvent::ContentDelta {
            turn_id,
            item_id: ItemId::new(item_id),
            stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
            text,
        });
    }

    /// Surface blocked, stopped, or failed Codex lifecycle hooks (such as `UserPromptSubmit`) as
    /// bounded, redacted `SystemNotice` items and record blocking reasons on the active turn so
    /// an empty hook-blocked turn is never reported as a silent `completed` run (#5531).
    pub(super) fn on_hook_completed(&mut self, n: crate::protocol::server::HookNotification) {
        let Some(owned) = self.owned.as_mut() else {
            return;
        };
        if let Some(turn_id) = n.turn_id.as_deref()
            && turn_id != owned.turn_id
        {
            return;
        }
        let status = n.run.status.trim().to_ascii_lowercase();
        let raw_event_name = if n.run.event_name.trim().is_empty() {
            "hook"
        } else {
            n.run.event_name.trim()
        };
        let scrubbed_event = self
            .output_redaction
            .scrub_output_text(&self.redact.diagnostic(raw_event_name));
        let clean_event: String = scrubbed_event
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let clean_event = clean_event.trim();
        const MAX_HOOK_EVENT_NAME_CHARS: usize = 64;
        let event_name = if clean_event.is_empty() {
            "hook".to_owned()
        } else if clean_event.chars().count() > MAX_HOOK_EVENT_NAME_CHARS {
            let cut: String = clean_event
                .chars()
                .take(MAX_HOOK_EVENT_NAME_CHARS - 1)
                .collect();
            format!("{cut}…")
        } else {
            clean_event.to_owned()
        };
        let has_stop_entry = n.run.entries.iter().any(|entry| {
            entry.kind.trim().eq_ignore_ascii_case("stop") && !entry.text.trim().is_empty()
        });
        let has_error_entry = n.run.entries.iter().any(|entry| {
            entry.kind.trim().eq_ignore_ascii_case("error") && !entry.text.trim().is_empty()
        });
        let is_blocking = matches!(status.as_str(), "blocked" | "stopped")
            || has_stop_entry
            || (status == "failed" && event_name.eq_ignore_ascii_case("userPromptSubmit"));
        let should_surface = is_blocking || status == "failed" || has_error_entry;
        if !should_surface {
            return;
        }
        let mut parts: Vec<String> = Vec::new();
        for kind in ["stop", "error", "feedback", "warning"] {
            for entry in &n.run.entries {
                if entry.kind.trim().eq_ignore_ascii_case(kind) {
                    let text = entry.text.trim();
                    if !text.is_empty() {
                        parts.push(text.to_owned());
                    }
                }
            }
        }
        if parts.is_empty()
            && let Some(msg) = n.run.status_message.as_deref().map(str::trim)
            && !msg.is_empty()
        {
            parts.push(msg.to_owned());
        }
        let raw_detail = parts.join(" — ");
        let scrubbed = self
            .output_redaction
            .scrub_output_text(&self.redact.diagnostic(&raw_detail));
        let cleaned: String = scrubbed
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let cleaned = cleaned.trim();
        const MAX_HOOK_REASON_CHARS: usize = 500;
        let detail = if cleaned.chars().count() > MAX_HOOK_REASON_CHARS {
            let cut: String = cleaned.chars().take(MAX_HOOK_REASON_CHARS - 1).collect();
            format!("{cut}…")
        } else {
            cleaned.to_owned()
        };

        let verb = match status.as_str() {
            "blocked" if event_name.eq_ignore_ascii_case("userPromptSubmit") => {
                "blocked the prompt"
            }
            "blocked" => "blocked execution",
            "stopped" => "stopped the turn",
            "failed" => "failed",
            _ => "interrupted the turn",
        };
        let message = if detail.is_empty() {
            format!("Codex hook ({event_name}) {verb}.")
        } else {
            format!("Codex hook ({event_name}) {verb}: {detail}")
        };

        // Always record the blocking reason before deduplication so a repeated handler ID never
        // lets a blocked turn resolve silently as Done (#5531).
        if is_blocking && owned.hook_block_reason.is_none() {
            owned.hook_block_reason = Some(message.clone());
        }
        let base_id = if n.run.id.trim().is_empty() {
            format!("{event_name}:{status}")
        } else {
            n.run.id.clone()
        };
        let dedupe_key = format!("{}:{base_id}:{message}", owned.turn_id);
        if !owned.reported_hooks.insert(dedupe_key) {
            return;
        }
        let ordinal = owned.ordinal;
        owned.ordinal += 1;
        let turn_id = owned.turn_id.clone();
        let now = now_ms();
        let ts = items::rfc3339_ms(now);
        let item = goat2_contracts::TurnItem {
            id: ItemId::new(format!("hook:{turn_id}:{ordinal}:{base_id}")),
            thread_id: self.spec_thread.clone(),
            run_id: owned.run_id.clone(),
            provider_thread_id: Some(self.codex_thread.clone()),
            provider_turn_id: Some(turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: TurnItemStatus::Completed,
            title: Some(format!("Codex hook ({event_name})")),
            started_at: Some(ts.clone()),
            completed_at: Some(ts.clone()),
            updated_at: ts,
            body: goat2_contracts::TurnItemBody::SystemNotice {
                message,
                severity: Some(goat2_contracts::NoticeSeverity::Warning),
            },
        };
        self.emit(EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(item),
            locator: None,
        });
    }
}
