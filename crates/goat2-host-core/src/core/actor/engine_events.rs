//! Actor methods: Engine events, subagents, steer requeue and sign-in requests.

use super::*;

impl Actor {
    /// The engine went on after the held message, so it was not the answer: stored as it is.
    pub(super) async fn release_held_reply(&mut self, turn_id: &str) {
        if let Phase::Running(run) = &mut self.phase
            && run.turn_id == turn_id
            && let Some(line) = run.held_reply.take()
        {
            self.host.stream_done(&self.id, &line.item.id);
            self.append_async(vec![LogEvent::ItemCompleted(line)]).await;
        }
    }

    #[inline(never)]
    pub(super) fn on_engine(&mut self, event: EngineEvent) -> BoxFuture<'_, ()> {
        // A finished item or usage report of a running turn retries the board wakes it queued.
        let tick = matches!(
            event,
            EngineEvent::ItemCompleted { .. } | EngineEvent::TokenUsage { .. }
        );
        Box::pin(async move {
            self.on_engine_inner(event).await;
            if tick && matches!(self.phase, Phase::Running(_)) {
                self.steer_board_wakes().await;
            }
        })
    }

    pub(super) async fn on_engine_inner(&mut self, event: EngineEvent) {
        self.watch_engine_event(&event);
        self.note_account_event(&event);
        // The late end or output of a tool call from before the answer does not make it a note.
        match &event {
            EngineEvent::TextDelta { turn_id, .. }
            | EngineEvent::ItemStarted { turn_id, .. }
            | EngineEvent::RequestOpened { turn_id, .. } => self.release_held_reply(turn_id).await,
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if matches!(item.body, TurnItemBody::AssistantMessage { .. })
                    // Codex reports some work only when it is done, so it never had a start. The plan that ACP
                    // closes after the answer is no work.
                    || !(matches!(item.body, TurnItemBody::TodoList { .. })
                        || self.host.is_item_running(&self.id, &item.id)) =>
            {
                self.release_held_reply(turn_id).await;
            }
            _ => {}
        }
        match event {
            // Recorded by [Self::note_account_event].
            EngineEvent::AccountSignal { .. } => {}
            EngineEvent::GoalUpdated { goal } => {
                let recorded = match self.host.inner.store.card(&self.id) {
                    Some(card) if card.goal == goal => true,
                    Some(_) => self
                        .append_async(vec![LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                            goal: goal.clone(),
                        })])
                        .await
                        .is_some(),
                    None => false,
                };
                if let Some(session) = &self.session {
                    session.session.goal_recorded(goal, recorded);
                }
            }
            EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            } => {
                // Live text only for the running turn; a late item arrives whole.
                self.stream_delta(&turn_id, &item_id, ContentStreamKind::AssistantText, &text);
            }
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } => self.stream_delta(&turn_id, &item_id, stream_kind, &text),
            // An engine that names a message's phase before its text ([EngineEvent::ItemStarted]).
            // The text itself streams, so it never becomes a running row.
            EngineEvent::ItemStarted { turn_id, item }
                if matches!(
                    item.body,
                    TurnItemBody::AssistantMessage {
                        phase: Some(
                            AssistantMessagePhase::Commentary
                                | AssistantMessagePhase::PartialAnswer
                        ),
                        ..
                    }
                ) =>
            {
                if let Phase::Running(run) = &mut self.phase
                    && run.turn_id == turn_id
                    && self.host.mute_working_note(&self.id, &item.id)
                {
                    run.retry_recovery.ignore_stream(&item.id);
                }
            }
            EngineEvent::ItemStarted { turn_id, mut item } => {
                self.note_private_tool(&item);
                if let Phase::Running(run) = &self.phase
                    && run.turn_id == turn_id
                {
                    item.run_id = Some(run.run_id.clone());
                    item.thread_id = self.id.clone();
                    self.strip_google_data(&run.run_id, &mut item);
                    item.redact_screen_tool();
                    self.host.inner.mcp.cell_recovery().hydrate_started_code(
                        &self.id,
                        &run.run_id,
                        &mut item,
                    );
                    redact_approval_item(&self.host, &mut item);
                    if matches!(item.body, TurnItemBody::FileChange { .. }) {
                        redact_tool_output_values(&self.host, &mut item.body);
                        if let TurnItemBody::FileChange {
                            patch, diff_str, ..
                        } = &mut item.body
                        {
                            if let Some(patch) = patch {
                                *patch = goat2_thread_store::scrub_unified_patch_with(
                                    patch,
                                    crate::secrets::redact::redact_text,
                                );
                            }
                            if let Some(diff_str) = diff_str {
                                *diff_str = goat2_thread_store::scrub_unified_patch_with(
                                    diff_str,
                                    crate::secrets::redact::redact_text,
                                );
                            }
                        }
                    }
                    self.host.item_started(&self.id, item);
                }
            }
            EngineEvent::ItemCompleted {
                turn_id,
                item,
                locator,
            } => {
                self.note_private_tool(&item);
                // A subagent's finished item ends its hold on its turn and on the engine, also
                // when the item itself cannot be filed.
                if let TurnItemBody::Subagent { subagent_id, .. } = &item.body
                    && is_terminal(item.status.clone())
                    && self.live_subagents.remove(subagent_id).is_some()
                    && matches!(self.phase, Phase::Idle)
                    // The others (if any) only wait for their items: the idle check runs again.
                    && self.live_subagents.values().all(|s| s.ended.is_some())
                {
                    self.arm_idle();
                }
                if self.cut_items.contains_key(&item.id) {
                    tracing::debug!(thread = %self.id, item = %item.id, "late item already stored as cut off: dropped");
                    return;
                }
                // The run of the item's turn: the active run, or the earlier run of this session
                // a late item (a background subagent finishing after its turn) belongs to. It is
                // appended after that run's run.finished; the run is not reopened.
                let active = matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id);
                let run_id = if active {
                    self.active_run_id()
                } else {
                    self.turn_runs
                        .iter()
                        .rev()
                        .find(|(t, _)| *t == turn_id)
                        .map(|(_, r)| r.clone())
                };
                let Some(run_id) = run_id else {
                    tracing::warn!(thread = %self.id, "item for a turn this session did not start: dropped");
                    return;
                };
                // MCP telemetry counts each accepted tool item once (PERF-P0-09).
                if let TurnItemBody::DynamicTool {
                    tool_name: Some(tool_name),
                    ..
                } = &item.body
                {
                    self.host.inner.mcp.mcp_telemetry().record_tool_call(
                        self.id.as_str(),
                        self.session.as_ref().map(|s| s.pgen),
                        item.id.as_str(),
                        tool_name,
                    );
                }
                let mut item = *item;
                item.run_id = Some(run_id.clone());
                item.thread_id = self.id.clone();
                // Before images are ingested below: nothing a Google Workspace connector returned
                // is written to disk or published.
                self.strip_google_data(&run_id, &mut item);
                item.redact_screen_tool();
                let item_id = item.id.clone();
                // An html.render row whose engine lost the page (Antigravity's summary results)
                // gets it back from the host's own record of this run (html_render/recover.rs).
                self.host
                    .inner
                    .files
                    .html_renders()
                    .recover(&self.id, &run_id, &mut item);
                self.host
                    .inner
                    .mcp
                    .cell_recovery()
                    .recover_code_run(&self.id, &run_id, &mut item);
                self.host
                    .inner
                    .mcp
                    .cell_recovery()
                    .recover_screen_run(&self.id, &run_id, &mut item);
                item.redact_screen_tool();
                redact_approval_item(&self.host, &mut item);
                if crate::core::tool_images::output_has_inline_images(&item)
                    && let TurnItemBody::DynamicTool { output, .. } = &mut item.body
                    && let Some(raw_output) = output.take()
                {
                    let assets = self.host.inner.files.assets().clone();
                    let thread_id = self.id.clone();
                    match tokio::task::spawn_blocking(move || {
                        let mut ingested = raw_output;
                        crate::core::tool_images::ingest_tool_output_value(
                            &assets,
                            &thread_id,
                            &mut ingested,
                        );
                        ingested
                    })
                    .await
                    {
                        Ok(ingested) => *output = Some(ingested),
                        Err(err) => {
                            tracing::warn!(
                                thread = %self.id,
                                item = %item_id,
                                "tool image ingestion failed: {err}"
                            );
                        }
                    }
                }
                let mut pre_events = Vec::new();
                if active && let Phase::Running(active_run) = &mut self.phase {
                    let (retire, flushed) = active_run.retry_recovery.reconcile_assistant_item(
                        &self.id,
                        &run_id,
                        &turn_id,
                        &mut item,
                        crate::util::now_rfc3339,
                    );
                    for stale in retire {
                        self.host.stream_done(&self.id, &stale);
                    }
                    for partial in flushed {
                        self.host.stream_done(&self.id, &partial.item.id);
                        self.cut_items
                            .insert(partial.item.id.clone(), turn_id.clone());
                        pre_events.push(LogEvent::ItemCompleted(Box::new(partial)));
                    }
                }
                if active
                    && let TurnItemBody::AssistantMessage { phase, text, .. } = &item.body
                    && !matches!(phase, Some(AssistantMessagePhase::Commentary))
                    // A bot chat never shows a partial answer, so it is not the bot's reply either.
                    && !(matches!(phase, Some(AssistantMessagePhase::PartialAnswer))
                        && self.host.is_bot_conversation(&self.id))
                    // A blank message (an engine closing its turn with an empty final answer after
                    // the real one) never replaces the run's answer.
                    && !text.trim().is_empty()
                {
                    let text = goat2_host_kit::genui_sanitize::sanitize_owned(text);
                    self.host
                        .runtime_update(&self.id, |rt| rt.last_answer = text);
                }
                if active
                    && let TurnItemBody::FileChange {
                        file_name, changes, ..
                    } = &item.body
                    && let Phase::Running(active_run) = &mut self.phase
                {
                    const MAX_TOUCHED_PATHS: usize = 64;
                    let mut push_path = |p: &str| {
                        let clean = p.trim();
                        if !clean.is_empty()
                            && active_run.digest_capture.touched_paths.len() < MAX_TOUCHED_PATHS
                            && !active_run
                                .digest_capture
                                .touched_paths
                                .iter()
                                .any(|e| e == clean)
                        {
                            active_run
                                .digest_capture
                                .touched_paths
                                .push(clean.to_owned());
                        }
                    };
                    if let Some(details) = changes {
                        for detail in details {
                            push_path(&detail.path);
                        }
                    }
                    push_path(file_name);
                }
                let files_wait = active
                    && goat2_host_kit::reply_files::may_carry_files(&item)
                    && self
                        .host
                        .runtime_of(&self.id)
                        .is_some_and(|rt| rt.reply_files.count(&run_id) > 0);
                let line = Box::new(ItemCompleted::new(run_id, item, locator));
                if files_wait && let Phase::Running(run) = &mut self.phase {
                    // Its text stays live until the line is stored.
                    run.held_reply = Some(line);
                    if !pre_events.is_empty() {
                        self.append_async(pre_events).await;
                    }
                    return;
                }
                // The stream leaves the live set before its item.completed is appended: a
                // subscriber never sends its text after that line (core/mod.rs StreamingText).
                self.host.stream_done(&self.id, &item_id);
                pre_events.push(LogEvent::ItemCompleted(line));
                self.append_async(pre_events).await;
            }
            EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id,
                kind,
                summary,
                item,
            } => {
                let summary = if kind == RequestKind::Approval {
                    self.host.inner.secrets.approval_values().redact(&summary)
                } else {
                    summary
                };
                let mut item = item;
                if kind == RequestKind::Approval
                    && let Some(item) = &mut item
                {
                    redact_approval_item(&self.host, item);
                }
                // An in-turn request belongs to the turn it names. One for a turn that is not
                // running (late, or none runs) is declined so the engine does not wait on a
                // request nobody can see; runless requests come as SessionRequestOpened.
                let Phase::Running(run) = &mut self.phase else {
                    self.decline_engine_request(&key, "no turn is running")
                        .await;
                    return;
                };
                if run.turn_id != turn_id {
                    self.decline_engine_request(
                        &key,
                        "the request names a turn that is not running",
                    )
                    .await;
                    return;
                }
                let request_id = RequestId::new(new_id("req"));
                run.engine_requests.push((key.clone(), request_id.clone()));
                let run_id = run.run_id.clone();
                let item_id = item
                    .as_ref()
                    .map(|i| i.id.clone())
                    .or(item_id)
                    .unwrap_or_else(|| goat2_contracts::ItemId::new(new_id("engine-request")));
                let restart_questions = crate::core::restart_recovery_helpers::restart_questions(
                    item.as_ref().map(Box::as_ref),
                );
                // The waiting item (approval_request / user_input_request) goes into the timeline
                // first, so the UI renders the choices; the request points at it.
                let mut events = if kind == RequestKind::Question {
                    self.superseded_message_questions()
                } else {
                    Vec::new()
                };
                if let Some(item) = item {
                    let mut item = *item;
                    item.run_id = Some(run_id.clone());
                    item.thread_id = self.id.clone();
                    events.push(LogEvent::ItemCompleted(Box::new(ItemCompleted::new(
                        run_id.clone(),
                        item,
                        None,
                    ))));
                }
                let opened = RequestOpened {
                    restart_questions,
                    item_id: Some(item_id),
                    ..RequestOpened::new(
                        request_id,
                        Some(run_id),
                        kind,
                        goat2_contracts::text::clamp_chars(
                            &summary,
                            goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                        ),
                    )
                };
                events.push(LogEvent::RequestOpened(opened.clone()));
                if self.append_async(events).await.is_none() {
                    // Nobody can see it (a fence stops the engine anyway): never leave it waiting.
                    if let Phase::Running(run) = &mut self.phase {
                        run.engine_requests.retain(|(k, _)| *k != key);
                    }
                    let why = "the request could not be logged";
                    self.decline_engine_request(&key, why).await;
                    return;
                }
                // A worker's question goes to the thread that started it first (O-1).
                if self.parent.is_some() {
                    tokio::spawn(crate::bot::routing::opened(
                        self.host.clone(),
                        self.id.clone(),
                        opened,
                    ));
                }
            }
            EngineEvent::RequestClosed { key } => {
                let mut request = match &mut self.phase {
                    Phase::Running(run) => {
                        let found = run.engine_requests.iter().position(|(k, _)| *k == key);
                        found.map(|i| run.engine_requests.remove(i).1)
                    }
                    _ => None,
                };
                // A runless request of this session the engine closed itself.
                if request.is_none()
                    && let Some(index) = self.session_requests.iter().position(|(k, _)| *k == key)
                {
                    let (_, request_id) = self.session_requests.remove(index);
                    self.settled_session_keys.insert(key.clone());
                    request = Some(request_id);
                }
                // The engine closed a keyed sign-in itself (e.g. an interrupt cancelled the
                // agent's request): close the person's sign-in too, and treat the key as
                // answered so nothing answers it later.
                if request.is_none()
                    && let Some(index) = self.signin_keys.iter().position(|(_, k)| *k == key)
                {
                    let (request_id, _) = self.signin_keys.remove(index);
                    self.undeclined_signin_keys.retain(|k| *k != key);
                    self.settled_signin_keys.insert(key.clone());
                    self.host.forget_signin_link(&request_id);
                    request = Some(request_id);
                } else if request.is_none() && self.undeclined_signin_keys.contains(&key) {
                    // A replaced key whose decline failed: the engine closed it, so no retry.
                    self.undeclined_signin_keys.retain(|k| *k != key);
                    self.settled_signin_keys.insert(key.clone());
                }
                // If this write fails, the request stays listed under its run or session and is
                // closed when that ends; its key is already settled, so nothing answers the
                // engine for it, and a person resolving it first reaches no engine either.
                if let Some(request_id) = request
                    && self.is_open(&request_id)
                {
                    self.append_async(vec![LogEvent::RequestResolved(RequestResolved {
                        request_id,
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some("closed by the engine".to_owned()),
                        answers: None,
                    })])
                    .await;
                }
            }
            EngineEvent::TurnFinished { turn_id, outcome } => {
                let matches_turn =
                    matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id);
                if matches_turn {
                    // A turn that finishes before it ever ran (no TurnStarted) refuses calls
                    // still waiting for it.
                    if let Some(run_id) = self.active_run_id() {
                        self.host.refuse_start_gate(&self.id, &run_id);
                        // A native next-prompt suggestion names this turn after it finished.
                        self.last_finished_turn = Some((turn_id.clone(), run_id));
                    }
                    let (outcome, reason) = match outcome {
                        TurnOutcome::Done => (RunOutcome::Completed, None),
                        TurnOutcome::Failed { reason } => (RunOutcome::Failed, Some(reason)),
                        TurnOutcome::Interrupted => {
                            if let Phase::Running(run) = &mut self.phase
                                && run.pause_requested
                                && self
                                    .host
                                    .runtime_of(&self.id)
                                    .and_then(|rt| rt.run_stop)
                                    .is_some_and(|stop| {
                                        stop.run_id == run.run_id && stop.unresponsive_at.is_none()
                                    })
                            {
                                run.interrupted_by = Some(Box::new(InterruptedBy {
                                    reason: None,
                                    stopped_by: Some(goat2_contracts::StoppedBy::PersistencePause),
                                }));
                            }
                            (RunOutcome::Interrupted, None)
                        }
                    };
                    self.finish_run(outcome, reason).await;
                }
            }
            // Offered for the run its turn belonged to; the host keeps it only while that run is
            // still the thread's last completed one (prompt_suggestions.rs).
            EngineEvent::PromptSuggestion { turn_id, text } => {
                if let Some((finished, run_id)) = &self.last_finished_turn
                    && *finished == turn_id
                {
                    self.host
                        .offer_prompt_suggestion(&self.id, run_id, &text, true);
                }
            }
            // Bound by the event-forwarding task as soon as it arrives (it can precede the
            // start_turn answer, while this actor still awaits it); see Host::bind_start_gate.
            EngineEvent::TurnStarted { .. } => {}
            // Shown and timed by [Self::watch_engine_event]; a usage-limit retry also opens the
            // thread-level `usage_limit` request (idempotent).
            EngineEvent::ProviderRetry {
                turn_id, failure, ..
            } => {
                if failure.class == goat2_contracts::ProviderFailureClass::UsageLimit {
                    self.on_usage_limited(
                        Some(turn_id),
                        failure.message,
                        failure.reset_at.flatten(),
                    );
                }
            }
            EngineEvent::ToolWait { .. } => {}
            EngineEvent::TokenUsage { turn_id, usage } => {
                if let Phase::Running(run) = &mut self.phase
                    && turn_id.as_ref().is_none_or(|id| id == &run.turn_id)
                {
                    run.usage = Some(Box::new(usage.clone()));
                    self.host.usage_update(&self.id, usage);
                }
            }
            // Session-level: kept whether or not a run is going (never gated by TurnStarted).
            EngineEvent::ProviderUsage { usage } => {
                let Some((epoch, pgen)) = self.session.as_ref().map(|s| (s.usage_epoch, s.pgen))
                else {
                    return;
                };
                let instance = self
                    .host
                    .inner
                    .store
                    .card(&self.id)
                    .map(|card| card.engine.provider_instance_id);
                self.host.inner.providers.record_usage(
                    &self.host,
                    instance.as_ref(),
                    epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), pgen),
                    usage,
                );
            }
            // Shown over the account's limits while this session lives (OpenCodex routing).
            EngineEvent::ProviderUsageRouted { usage } => {
                let Some((epoch, pgen)) = self.session.as_ref().map(|s| (s.usage_epoch, s.pgen))
                else {
                    return;
                };
                let instance = self
                    .host
                    .inner
                    .store
                    .card(&self.id)
                    .map(|card| card.engine.provider_instance_id);
                self.host.inner.providers.record_routed_usage(
                    &self.host,
                    instance.as_ref(),
                    epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), pgen),
                    usage,
                );
            }
            EngineEvent::ProviderCatalog {
                instance_id,
                session_id,
                config_epoch,
                slash_commands,
                skills,
            } => {
                let Some(session) = self.session.as_ref() else {
                    return;
                };
                if session.provider_instance_id != instance_id.as_str()
                    || session.engine_ref.id != session_id
                {
                    return;
                }
                self.host.inner.providers.record_live_catalog(
                    &self.host,
                    instance_id.as_str(),
                    &session.cwd,
                    config_epoch,
                    crate::providers::UsageProducer::new(self.id.clone(), session.pgen),
                    session_id,
                    slash_commands,
                    skills,
                );
            }
            EngineEvent::AuthRequired {
                key,
                turn_id,
                url,
                message,
            } => self.on_auth_required(turn_id, key, url, message).await,
            EngineEvent::UsageLimited {
                turn_id,
                message,
                reset_at,
            } => self.on_usage_limited(turn_id, message, reset_at),
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                ..
            } => {
                // Progress of an unfinished native subagent: not stored (PRD storage.md: no
                // progress updates in the log). The finished subagent arrives as an item. There
                // is no live wire frame for it yet (docs/structure/30_wire.md). A running one keeps
                // the engine from being idle-stopped.
                tracing::debug!(thread = %self.id, %subagent_id, "subagent progress (not stored)");
                let running = match &self.phase {
                    Phase::Running(run) if !run.turn_id.is_empty() => Some(run.turn_id.clone()),
                    _ => None,
                };
                if is_terminal(status) {
                    // Ended, but its finished item comes separately: keep its origin and the
                    // idle protection until that item is recorded, or until the grace runs out.
                    // A subagent first heard of at its end gets the same hold.
                    let live =
                        self.live_subagents
                            .entry(subagent_id)
                            .or_insert_with(|| LiveSubagent {
                                origin: turn_id.or(running),
                                ended: None,
                            });
                    live.ended.get_or_insert_with(Instant::now);
                    if matches!(self.phase, Phase::Idle)
                        && self.live_subagents.values().all(|s| s.ended.is_some())
                    {
                        self.arm_idle();
                    }
                } else {
                    // The subagent's origin turn: the one an update names; for a first update
                    // without one, the turn running now (drivers report a subagent during the
                    // turn that started it); with no turn running it stays unknown, which
                    // stops all eviction while it lives. A later named turn replaces it.
                    match self.live_subagents.entry(subagent_id) {
                        std::collections::hash_map::Entry::Occupied(mut known) => {
                            let known = known.get_mut();
                            known.ended = None;
                            if turn_id.is_some() {
                                known.origin = turn_id;
                            }
                        }
                        std::collections::hash_map::Entry::Vacant(new) => {
                            new.insert(LiveSubagent {
                                origin: turn_id.or(running),
                                ended: None,
                            });
                        }
                    }
                }
            }
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status,
            } => match status {
                crate::engine::SteerStatus::Completed => {
                    // The engine read these steers: persist that durably so a later crash/restart
                    // does not treat already-consumed steers as unread, and ignore any later
                    // cancel. Record early completions in `run.steers.read` so a concurrent
                    // `SteerResult::Accepted` appends `input.steer_read` in the same batch.
                    let durable_read = if let Phase::Running(run) = &mut self.phase
                        && run.turn_id == turn_id
                    {
                        let mut seen = std::collections::HashSet::new();
                        let mut read_now = Vec::new();
                        for id in &input_ids {
                            if !seen.insert(id.clone()) {
                                continue;
                            }
                            if !run.steers.read.contains(id) {
                                run.steers.read.push(id.clone());
                            }
                            if let Some(pos) = run.steered.iter().position(|s| s == id) {
                                run.steered.remove(pos);
                                read_now.push(id.clone());
                            }
                        }
                        (!read_now.is_empty()).then(|| (run.run_id.clone(), read_now))
                    } else {
                        None
                    };
                    if let Some((run_id, read_now)) = durable_read {
                        let events: Vec<LogEvent> = read_now
                            .into_iter()
                            .map(|input_id| {
                                LogEvent::InputSteerRead(InputSteerRead {
                                    input_id,
                                    run_id: run_id.clone(),
                                })
                            })
                            .collect();
                        let _ = self.write_durable_async(events).await;
                    }
                }
                crate::engine::SteerStatus::Cancelled { reason } => {
                    self.requeue_cancelled_steer(&turn_id, input_ids, &reason)
                        .await;
                }
            },
            // Engine work outside a GOAT-started turn (Muse, Pi, OpenCode background turns).
            EngineEvent::SessionRequestOpened {
                key,
                item_id,
                kind,
                summary,
                item,
            } => {
                self.on_session_request(key, item_id, kind, summary, item)
                    .await
            }
            EngineEvent::ContinuationRequested { key, text } => {
                self.on_continuation(key, text).await;
            }
            EngineEvent::ContinuationWithdrawn { key } => {
                let withdrawn: Vec<InputId> = self
                    .continuations
                    .iter()
                    .filter(|(_, k)| *k == key)
                    .map(|(id, _)| id.clone())
                    .collect();
                self.continuations.retain(|(_, k)| *k != key);
                // Still queued: cancelled. Once its run started this changes nothing.
                self.cancel_queued(&withdrawn);
            }
            EngineEvent::Exited { reason } => {
                self.drop_session();
                if matches!(self.phase, Phase::Running(_)) {
                    self.finish_run(RunOutcome::Failed, Some(format!("engine exited: {reason}")))
                        .await;
                }
            }
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source,
            } => {
                self.host.inner.mcp.code_mode_probes().record_engine_probe(
                    &self.id,
                    self.pgen,
                    has_native_code_mode,
                    source,
                );
            }
            EngineEvent::StartHoldChanged { .. } => {}
        }
    }

    pub(super) fn is_open(&self, request_id: &RequestId) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|f| f.open_requests.iter().any(|r| &r.request_id == request_id))
    }

    /// Make room in [Actor::turn_runs] before a new turn is recorded: below [TURN_RUNS_KEPT],
    /// dropping the oldest turns without a live subagent. Turns with live subagents stay even
    /// past the cap. While a live subagent's origin is unknown nothing is dropped, since any
    /// turn could be its origin; the record shrinks back once it ends.
    pub(super) fn forget_settled_turn(&mut self) {
        self.prune_ended_subagents();
        if self.live_subagents.values().any(|s| s.origin.is_none()) {
            return;
        }
        while self.turn_runs.len() >= TURN_RUNS_KEPT {
            let live_subagents = &self.live_subagents;
            let Some(pos) = self.turn_runs.iter().position(|(t, _)| {
                !live_subagents
                    .values()
                    .any(|s| s.origin.as_deref() == Some(t))
            }) else {
                return;
            };
            self.turn_runs.remove(pos);
            let turns = &self.turn_runs;
            self.cut_items
                .retain(|_, turn| turns.iter().any(|(t, _)| t == turn));
        }
    }

    /// Forget subagents that reported their end longer than the grace ago and whose item never
    /// came (a driver that sends none): they no longer hold a turn or the engine.
    pub(super) fn prune_ended_subagents(&mut self) {
        let grace = self.host.inner.opts.subagent_item_grace;
        let now = Instant::now();
        self.live_subagents
            .retain(|_, s| s.ended.is_none_or(|t| now.duration_since(t) < grace));
    }

    /// An accepted steer the engine later cancelled (owner 2026-11-29, a deliberate difference
    /// from v1, which marks it cancelled): its inputs go back to the queue as followups with the
    /// same input ids, like [SteerResult::Declined]. The log gets a second `input.delivered`
    /// (steer, declined) per input; the fold puts the input back. No new message is written.
    pub(super) async fn requeue_cancelled_steer(
        &mut self,
        turn_id: &str,
        input_ids: Vec<InputId>,
        reason: &str,
    ) {
        // Drivers report a turn's steers before its TurnFinished (engine-api contract); one
        // after it would be refused by the store once the next run started, so it is ignored.
        let Phase::Running(run) = &mut self.phase else {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        };
        if run.turn_id != turn_id {
            tracing::warn!(thread = %self.id, "steer settled after its turn ended: ignored");
            return;
        }
        let run_id = run.run_id.clone();
        // Only inputs this turn accepted as steers, each once.
        let mut requeue = Vec::new();
        for id in input_ids {
            match run.steered.iter().position(|s| *s == id) {
                Some(pos) => requeue.push(run.steered.remove(pos)),
                None => {
                    tracing::warn!(thread = %self.id, input = %id, "cancelled steer for an input this turn did not accept as a steer: skipped")
                }
            }
        }
        let events: Vec<LogEvent> = requeue
            .iter()
            .cloned()
            .map(|input_id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id,
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::Declined,
                })
            })
            .collect();
        if events.is_empty() {
            return;
        }
        tracing::info!(thread = %self.id, reason, "steer cancelled by the engine: requeued as followup");
        if self.append_async(events).await.is_none() {
            // Not recorded: the inputs stay accepted steers of this run, so a later cancel for
            // them can still requeue them.
            if let Phase::Running(run) = &mut self.phase {
                run.steered.extend(requeue);
            }
            return;
        }
        // Queued again for the next run: their guards go on there.
        crate::bot::inputs_unbound(&self.host, &run_id, &requeue);
        self.sync_runtime();
        self.maybe_start();
    }

    /// The engine needs the person to sign in: a `signin` request, answered by the person. A
    /// sign-in naming a turn belongs to that run and only while it runs; one naming a turn that
    /// is no longer running is dropped (the next turn asks again). One without a turn belongs to
    /// the engine session. Each scope keeps at most one open sign-in; a repeat refreshes its link.
    pub(super) async fn on_auth_required(
        &mut self,
        turn_id: Option<String>,
        key: Option<String>,
        url: Option<String>,
        message: String,
    ) {
        // Each engine key is answered at most once per session (keys are unique per engine
        // request): a later event naming a settled key is ignored, with no request and no answer.
        if let Some(key) = &key
            && self.settled_signin_keys.contains(key)
        {
            tracing::debug!(thread = %self.id, "sign-in for a key already answered: ignored");
            return;
        }
        // The engine says this provider's credentials do not work (e.g. Codex rejected a saved
        // key): its provider row is checked again now, not at the next manual refresh.
        self.reprobe_provider();
        let run_id = match (&turn_id, &self.phase) {
            (Some(turn), Phase::Running(run)) if run.turn_id == *turn => {
                Some(Some(run.run_id.clone()))
            }
            (Some(_), _) => None,
            (None, _) => Some(None),
        };
        let Some(run_id) = run_id else {
            tracing::debug!(thread = %self.id, "sign-in for a turn that is not running: dropped");
            // The engine still waits for an answer to a keyed request: decline it.
            if let Some(key) = key {
                self.decline_signin_key(&key, "the sign-in named a turn that is not running")
                    .await;
            }
            return;
        };
        // One engine key has at most one sign-in request: a key an open sign-in already holds
        // refreshes that request, so every answer, decline and close stays one-to-one.
        if let Some(key) = &key
            && let Some(existing) = self
                .signin_keys
                .iter()
                .find(|(id, held)| held == key && self.is_open(id))
                .map(|(id, _)| id.clone())
        {
            match url.filter(|u| !u.trim().is_empty()) {
                Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                    thread_id: self.id.clone(),
                    request_id: existing,
                    url,
                    message,
                }),
                None => self.host.forget_signin_link(&existing),
            }
            return;
        }
        let scope: &[RequestId] = match (&run_id, &self.phase) {
            (Some(_), Phase::Running(run)) => &run.signins,
            _ => &self.session_signins,
        };
        let open = scope.iter().find(|id| self.is_open(id)).cloned();
        let request_id = match open {
            Some(request_id) => request_id,
            None => {
                // Close any preserved sign-in from an earlier failed turn when a newer sign-in
                // request replaces it so the thread never accumulates duplicate sign-in prompts.
                let replaced = std::mem::take(&mut self.preserved_signins);
                for old_id in &replaced {
                    if let Some(index) = self.signin_keys.iter().position(|(id, _)| id == old_id) {
                        let (_, old_key) = self.signin_keys.remove(index);
                        if self.is_open(old_id) {
                            self.decline_signin_key(
                                &old_key,
                                "a newer sign-in request replaced it",
                            )
                            .await;
                        }
                    }
                }
                let mut open_events =
                    self.close_signins(&replaced, "a newer sign-in request replaced it");
                let request_id = RequestId::new(new_id("req"));
                open_events.push(LogEvent::RequestOpened(RequestOpened {
                    item_id: Some(goat2_contracts::ItemId::new(format!("signin:{request_id}"))),
                    ..RequestOpened::new(
                        request_id.clone(),
                        run_id.clone(),
                        RequestKind::Signin,
                        SIGNIN_SUMMARY.to_owned(),
                    )
                }));
                let recorded = self.append_async(open_events).await;
                if recorded.is_none() {
                    // Nobody can see or answer an unrecorded request: decline the engine's
                    // request now instead of holding its key.
                    if let Some(key) = &key {
                        self.decline_signin_key(key, "the sign-in request could not be recorded")
                            .await;
                    }
                    return;
                }
                match (&run_id, &mut self.phase) {
                    (Some(_), Phase::Running(run)) => run.signins.push(request_id.clone()),
                    _ => self.session_signins.push(request_id.clone()),
                }
                request_id
            }
        };
        if let Some(key) = key {
            // A repeat with a new key replaces the earlier engine request: decline that one so it
            // does not wait forever.
            if let Some(index) = self
                .signin_keys
                .iter()
                .position(|(id, _)| id == &request_id)
            {
                let (_, old) = self.signin_keys.remove(index);
                if old != key {
                    self.decline_signin_key(&old, "a newer sign-in request replaced it")
                        .await;
                }
            }
            // A key that is live again is no longer waiting for a retried decline.
            self.undeclined_signin_keys.retain(|k| k != &key);
            self.signin_keys.push((request_id.clone(), key));
        }
        match url.filter(|u| !u.trim().is_empty()) {
            Some(url) => self.host.set_signin_link(crate::core::SigninLink {
                thread_id: self.id.clone(),
                request_id,
                url,
                message,
            }),
            None => self.host.forget_signin_link(&request_id),
        }
    }

    /// Close the still open sign-ins among `ids` with `why`; their links are dropped.
    pub(super) fn close_signins(&self, ids: &[RequestId], why: &str) -> Vec<LogEvent> {
        let mut events = Vec::new();
        for request_id in ids {
            self.host.forget_signin_link(request_id);
            if self.is_open(request_id) {
                events.push(LogEvent::RequestResolved(RequestResolved {
                    request_id: request_id.clone(),
                    outcome: RequestOutcome::Cancel,
                    option_id: None,
                    text: Some(why.to_owned()),
                    answers: None,
                }));
            }
        }
        events
    }
}
