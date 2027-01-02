//! App-server notifications: items, output, subagent threads and their activity.

mod child_events;

use super::actor_turns::{MAX_DETAIL_CHARS, MAX_NAME_CHARS, notice_text};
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
                let parsed = provider_goal(goal);
                self.goal_knowledge
                    .send_replace(if matches!(parsed, Some(Some(_))) {
                        GoalKnowledge::Verified
                    } else {
                        GoalKnowledge::Unknown
                    });
                if let Some(goal) = parsed {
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
                self.goal_knowledge.send_replace(GoalKnowledge::Verified);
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
        if notification.is_model_text()
            && let Some(owned) = self.owned.as_mut()
            && notification.turn_id() == Some(owned.turn_id.as_str())
        {
            owned.mcp_progress.hold(false);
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
                        self.tell_waiting_notices();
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
                        owned.active_settings = self.thread_settings.clone();
                        owned.settings_unknown = owned.active_settings.is_none();
                        owned.persistent = false;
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
                    // Pause and stop unowned goal continuations so resumed work cannot run unseen or
                    // block the next start.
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
                    if matches!(n.turn.status, Some(TurnStatusWire::Failed))
                        && let Some(err) = n.turn.error.as_ref()
                    {
                        let now = now_ms();
                        let reset_at = crate::retry::is_usage_limit(err)
                            .then(|| self.usage_limit_reset_at(err, now))
                            .flatten();
                        if let Some(signal) =
                            crate::retry::account_signal(err, reset_at.as_deref(), now)
                        {
                            self.emit(EngineEvent::AccountSignal { signal });
                        }
                    }
                    let outcome = match n.turn.status {
                        Some(TurnStatusWire::Completed)
                            if owned.interrupting && !owned.pause_requested =>
                        {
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
                            if (n.turn.error.as_ref())
                                .is_some_and(crate::retry::credentials_refused) =>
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
                        owned.mcp_progress = Default::default();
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
                        owned.mcp_progress = Default::default();
                        owned.pending_finish = Some(outcome);
                        self.owned = Some(owned);
                    } else {
                        if let Some(reconciled) = self.rollout_usage.reconcile_turn_end() {
                            self.emit(EngineEvent::TokenUsage {
                                turn_id: Some(host_turn.clone()),
                                usage: reconciled,
                            });
                        }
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
                self.note_file_change(&n);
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
                self.forget_file_change(&n);
                if self.on_subagent_item(&n) {
                    return;
                }
                if self.owned.as_ref().is_none_or(|o| o.turn_id != n.turn_id) {
                    return;
                }
                let review = n.item.id().and_then(|id| self.take_review(id));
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
                        owned.mcp_progress.finished(&id);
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
                    if let Some(native) = item.native_item_ref.as_mut() {
                        native.auto_review = review;
                    }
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
                    // Codex reports paths only. Copy images off-thread before scratch files change
                    // or disappear.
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
                        let read = tokio::task::spawn_blocking(move || {
                            crate::detail::load_raster_image_block(&path, Some(&cwd))
                        });
                        // A file on a disk that does not answer does not hold up a forced stop.
                        let block = tokio::select! {
                            block = read => block.ok().flatten(),
                            Ok(_) = self.force_stop.wait_for(Option::is_some) => None,
                        };
                        if let Some(block) = block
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
                        auto_review: None,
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
                    && let Some(snapshot) = goat2_usage::codex::usage::parse_token_usage(&usage)
                {
                    self.rollout_usage.observe_streamed_usage(&snapshot);
                    self.emit(EngineEvent::TokenUsage {
                        turn_id: Some(turn_id),
                        usage: snapshot,
                    });
                }
            }
            Notification::ModelListChanged(n) => {
                self.audio.clear();
                self.catalog_refresh.on_changed(
                    n.model_provider,
                    Instant::now(),
                    self.options.catalog_refresh_debounce,
                );
            }
            Notification::GatewayOAuthChanged(n) => {
                if n.status != crate::protocol::client::GatewayOAuthStatus::Started {
                    self.grants
                        .finish_gateway_login(self.instance.as_str(), n.login_id.as_deref());
                }
                let msg = format!("provider={} status={:?}", n.provider_id, n.status);
                self.note("gateway_oauth", &msg);
            }
            Notification::AuthRecoveryStarted(n) | Notification::AuthRecoveryCompleted(n) => {
                let msg = self.redact.apply(&n.message);
                self.note("auth_recovery", &format!("provider={}: {msg}", n.provider));
            }
            Notification::McpToolCallProgress(n) => self.on_mcp_progress(n),
            // Codex retries its provider for the run's turn (v1 CodexAdapterV2.ts:4121): the host
            // shows the wait and gives up when its budget runs out. A final error (no willRetry)
            // comes back with the turn's completion.
            Notification::Error(n) if n.will_retry => {
                if let Some(owned) = self.owned.as_mut()
                    && owned.turn_id == n.turn_id
                {
                    owned.mcp_progress.hold(true);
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
                        let signal =
                            crate::retry::account_signal(&n.error, reset_at.as_deref(), now);
                        self.emit(EngineEvent::UsageLimited {
                            turn_id: Some(turn_id),
                            message,
                            reset_at,
                        });
                        if let Some(signal) = signal {
                            self.emit(EngineEvent::AccountSignal { signal });
                        }
                    }
                }
            }
            Notification::HookStarted(_) | Notification::AutoReviewStarted(_) => {}
            Notification::AutoReviewCompleted(n) => self.on_review_completed(n),
            Notification::StrictReviewRequired(n) => self.on_strict_review(&n.turn_id),
            Notification::GuardianWarning(n) => self.on_guardian_warning(&n.message),
            Notification::ModelRerouted(n) => self.on_model_rerouted(&n),
            Notification::SafetyBuffering(n) => self.on_safety_buffering(&n),
            Notification::McpStartupStatus(n) => self.on_mcp_startup(&n),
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

    /// A file change that starts, in this thread or a native subagent's: its approval request names
    /// no files, only the item.
    fn note_file_change(&mut self, n: &crate::protocol::server::ItemNotification) {
        if let crate::protocol::server::ThreadItem::FileChange { id, changes, .. } = &n.item {
            let files = changes
                .iter()
                .map(|c| (c.path.clone(), c.kind.clone()))
                .collect();
            self.file_change_kinds
                .insert(file_change_key(&n.thread_id, id), files);
        }
    }

    fn forget_file_change(&mut self, n: &crate::protocol::server::ItemNotification) {
        if let crate::protocol::server::ThreadItem::FileChange { id, .. } = &n.item {
            self.file_change_kinds
                .remove(&file_change_key(&n.thread_id, id));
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

    /// Completion supersedes the live [EngineEvent::ItemStarted] at the same ID and position. File
    /// changes appear only on completion. Mark commentary at start so bots can omit it.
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
        ) || matches!(&n.item, ThreadItem::AgentMessage { phase: Some(phase), .. }
            if items::is_working_note(phase));
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        let Some(id) = n.item.id() else {
            return;
        };
        owned.mcp_progress.hold(false);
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
            owned.mcp_progress.started(&n.item, &item);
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

    pub(super) fn emit_output(&self, turn_id: String, item_id: String, text: String) {
        self.emit(EngineEvent::ContentDelta {
            turn_id,
            item_id: ItemId::new(item_id),
            stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
            text,
        });
    }

    /// Emit bounded, redacted hook notices. Record blocking reasons so an empty blocked turn cannot
    /// resolve as completed.
    pub(super) fn on_hook_completed(&mut self, n: crate::protocol::server::HookNotification) {
        self.note_hook_completed(&n);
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
        let clean = |raw: &str, max| notice_text(&self.redact, &self.output_redaction, raw, max);
        let event_name = match clean(raw_event_name, MAX_NAME_CHARS) {
            name if name.is_empty() => "hook".to_owned(),
            name => name,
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
        let detail = clean(&parts.join(" — "), MAX_DETAIL_CHARS);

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

        // Record the block before deduplication so a repeated handler ID cannot mask it.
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
