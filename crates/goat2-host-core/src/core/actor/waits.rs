//! Actor methods: Waits, wait checks and retry items.

use super::*;

impl Actor {
    /// The wait of a run that starts now.
    pub(super) fn new_wait(
        &mut self,
        run_id: &RunId,
    ) -> Box<crate::core::provider_wait::ProviderWatch> {
        // A new run clears the last one's wait from the card (an exhausted one stays until here).
        self.publish_wait(None);
        let watch = crate::core::provider_wait::ProviderWatch::new(
            run_id.clone(),
            self.host.inner.opts.provider_wait,
            crate::core::provider_wait::Now::read(),
        );
        if let Some(at) = watch.next_check() {
            self.arm_wait_check(at);
        }
        Box::new(watch)
    }

    /// Serve the run's wait on the thread's card (republished at the same cardSeq, as the fence).
    pub(super) fn publish_wait(&self, wait: Option<goat2_contracts::ProviderWait>) {
        let mut changed = false;
        self.host.runtime_update(&self.id, |rt| {
            if rt.provider_wait != wait {
                rt.provider_wait = wait.clone();
                changed = true;
            }
        });
        if changed {
            self.host.refresh_overlay_card(&self.id);
        }
    }

    /// One timer at a time: a later deadline waits for the armed one, which looks again. It holds
    /// a weak mailbox sender: with no run it has nothing left to do, so it never keeps an idle
    /// actor from being evicted (P4-D).
    pub(super) fn arm_wait_check(&mut self, at: Instant) {
        if self.wait_timer_at.is_some_and(|armed| armed <= at) {
            return;
        }
        self.wait_timer_at = Some(at);
        let tx = self.tx.downgrade();
        tokio::spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::ProviderWaitCheck);
            }
        });
    }

    /// The live and final timeline row of a provider retry (v1 makeProviderRetryTurnItem: an
    /// error item carrying the retry, one per episode of the run).
    pub(super) fn retry_item(
        &self,
        run: &ActiveRun,
        episode: u32,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
        since_ms: i64,
        status: TurnItemStatus,
    ) -> TurnItem {
        let now = crate::util::now_rfc3339();
        TurnItem {
            id: ItemId::new(format!("provider-retry:{}:{episode}", run.run_id)),
            thread_id: self.id.clone(),
            run_id: Some(run.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!run.turn_id.is_empty()).then(|| run.turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            completed_at: (status != TurnItemStatus::Running).then(|| now.clone()),
            status,
            title: None,
            started_at: Some(crate::thread_actions::format_ms(since_ms)),
            updated_at: now,
            body: TurnItemBody::Error {
                failure,
                retry: Some(retry),
            },
        }
    }

    /// The engine event as a signal for the running run's wait: a retry, model output (the
    /// provider answers), or other activity. An event of another turn of this thread (a late
    /// item, a native subagent's) is a sign of life too: v1 counts any event on the thread
    /// (ProviderRetryStallWatch.ts:34-53). Events outside a run do nothing.
    pub(super) fn watch_engine_event(&mut self, event: &EngineEvent) {
        enum Signal<'a> {
            Retry(
                &'a goat2_contracts::ProviderFailure,
                &'a goat2_contracts::ProviderRetry,
            ),
            Output,
            /// The model writes text (assistant, reasoning, plan): output, and the turn waits on
            /// no tool any more.
            Text,
            Activity,
            /// A tool call without an item of its own started (true) or ended.
            ToolWait(&'a ItemId, bool),
        }
        let (turn, signal) = match event {
            EngineEvent::ProviderRetry {
                turn_id,
                failure,
                retry,
            } => (Some(turn_id.as_str()), Signal::Retry(failure, retry)),
            EngineEvent::TextDelta { turn_id, .. } => (Some(turn_id.as_str()), Signal::Text),
            EngineEvent::ContentDelta {
                turn_id,
                stream_kind:
                    goat2_contracts::ContentStreamKind::AssistantText
                    | goat2_contracts::ContentStreamKind::ReasoningText
                    | goat2_contracts::ContentStreamKind::ReasoningSummaryText
                    | goat2_contracts::ContentStreamKind::PlanText,
                ..
            } => (Some(turn_id.as_str()), Signal::Text),
            EngineEvent::ContentDelta { turn_id, .. }
            | EngineEvent::ItemStarted { turn_id, .. }
            | EngineEvent::RequestOpened { turn_id, .. } => {
                (Some(turn_id.as_str()), Signal::Output)
            }
            // A completed item can be a late tool result of the turn before the retry: a sign of
            // life, never proof the model answers (v1 CodexAdapterV2.ts:1347 recovers only on
            // deltas, plans and item/started).
            EngineEvent::ItemCompleted { turn_id, .. } => {
                (Some(turn_id.as_str()), Signal::Activity)
            }
            EngineEvent::SubagentUpdate { turn_id, .. }
            | EngineEvent::TokenUsage { turn_id, .. } => (turn_id.as_deref(), Signal::Activity),
            EngineEvent::AuthRequired { turn_id, .. }
            | EngineEvent::UsageLimited { turn_id, .. } => (turn_id.as_deref(), Signal::Activity),
            EngineEvent::SteerUpdated { turn_id, .. } => (Some(turn_id.as_str()), Signal::Activity),
            EngineEvent::ToolWait {
                turn_id,
                item_id,
                waiting,
            } => (Some(turn_id.as_str()), Signal::ToolWait(item_id, *waiting)),
            // Ends the run, or not the run's.
            EngineEvent::TurnFinished { .. }
            | EngineEvent::TurnStarted { .. }
            | EngineEvent::ProviderUsage { .. }
            | EngineEvent::ProviderUsageRouted { .. }
            | EngineEvent::AccountSignal { .. }
            | EngineEvent::ProviderCatalog { .. }
            | EngineEvent::SessionRequestOpened { .. }
            | EngineEvent::RequestClosed { .. }
            | EngineEvent::ContinuationRequested { .. }
            | EngineEvent::ContinuationWithdrawn { .. }
            | EngineEvent::NativeCodeModeDetected { .. }
            | EngineEvent::StartHoldChanged { .. }
            // Session-level, never a sign of the run's model output.
            | EngineEvent::GoalUpdated { .. }
            // Sent after its turn finished: never a sign of a running turn's output.
            | EngineEvent::PromptSuggestion { .. }
            | EngineEvent::Exited { .. } => return,
        };
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() {
            return;
        }
        // Another turn's event: alive, never a retry, recovery or wait of this run; a wait's end
        // still settles it (a late end named by the turn that started it).
        let signal = match signal {
            Signal::ToolWait(id, false) => Signal::ToolWait(id, false),
            _ if turn.is_some_and(|t| t != run.turn_id) => Signal::Activity,
            other => other,
        };
        let active_output = matches!(
            signal,
            Signal::Output | Signal::Text | Signal::ToolWait(_, true)
        );
        let now = crate::core::provider_wait::Now::read();
        // Republished only when something was or is shown (a delta is the common case).
        let was_shown = run.wait.shown();
        let recovered = match signal {
            Signal::Retry(failure, retry) => {
                run.retry_recovery.on_provider_retry();
                run.wait.on_retry(now, failure.clone(), retry.clone());
                let episode = run.wait.episode();
                let row = run
                    .wait
                    .retrying()
                    .map(|(f, r, since)| (f.clone(), r.clone(), since));
                if let Phase::Running(run) = &self.phase
                    && let Some((failure, retry, since)) = row
                {
                    let item = self.retry_item(
                        run,
                        episode,
                        failure,
                        retry,
                        since,
                        TurnItemStatus::Running,
                    );
                    self.host.item_started(&self.id, Box::new(item));
                }
                None
            }
            Signal::Output => run.wait.on_output(now),
            Signal::Text => run.wait.on_model_text(now),
            Signal::ToolWait(item_id, waiting) => {
                run.wait.tool_wait(now, item_id.as_str(), waiting)
            }
            Signal::Activity => {
                run.wait.on_activity(now);
                None
            }
        };
        if let Some(end) = recovered
            && let Phase::Running(run) = &self.phase
        {
            // v1 "Provider recovered (N retries)": the row is kept, completed.
            let item = self.retry_item(
                run,
                end.episode,
                end.failure,
                end.retry,
                end.since_ms,
                TurnItemStatus::Completed,
            );
            let run_id = run.run_id.clone();
            self.append(vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id,
                item,
                engine_locator: None,
                blob: None,
            }))]);
        }
        if active_output
            && let Phase::Running(run) = &mut self.phase
            && run.usage_limited
        {
            run.usage_limited = false;
            self.on_usage_limit_cleared("usage limit cleared");
        }
        if let Phase::Running(run) = &self.phase
            && (was_shown || run.wait.shown())
        {
            let view = run.wait.view();
            self.publish_wait(view);
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// Thread activity outside the engine (an input reached the thread) while a run waits on its
    /// model: a sign of life of the thread, as an engine event of another turn.
    pub(super) fn note_run_activity(&mut self) {
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() {
            return;
        }
        let was_shown = run.wait.shown();
        run.wait
            .on_activity(crate::core::provider_wait::Now::read());
        if was_shown {
            let view = run.wait.view();
            self.publish_wait(view);
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// The armed timer fired: look at the run's wait, show silence, or give up on the retry.
    #[inline(never)]
    pub(super) fn on_wait_check(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.on_wait_check_inner())
    }

    pub(super) async fn on_wait_check_inner(&mut self) {
        self.wait_timer_at = None;
        // Something the run waits on besides the model: a tool, an approval or question, a
        // sign-in, a native subagent.
        let pending = self.host.has_running_items(&self.id)
            || self.live_subagents.values().any(|s| s.ended.is_none());
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id.is_empty() || run.stopping {
            // A start in flight or a stop on its way: look again later.
            if let Some(at) = run.wait.next_check() {
                let at = at.max(Instant::now() + std::time::Duration::from_secs(1));
                self.arm_wait_check(at);
            }
            return;
        }
        let pending = pending || !run.engine_requests.is_empty() || !run.signins.is_empty();
        let now = crate::core::provider_wait::Now::read();
        match run.wait.check(now, pending) {
            crate::core::provider_wait::Check::Unchanged => {}
            crate::core::provider_wait::Check::Changed => {
                let view = run.wait.view();
                self.publish_wait(view);
            }
            crate::core::provider_wait::Check::GiveUp(_) => {
                self.give_up_on_retry().await;
                return;
            }
        }
        if let Phase::Running(run) = &self.phase
            && let Some(at) = run.wait.next_check()
        {
            self.arm_wait_check(at);
        }
    }

    /// The retry budget ran out (GOAT 1 failStalledProviderRetry, CodexAdapterV2.ts:6206): the
    /// card shows the cause and the turn is stopped. How the turn then ends decides the run
    /// ([Self::finish_run_inner]): the interrupt fails it with the cause and keeps the wait on the
    /// card (Retry, Change model); a turn that completed after all (its answer was already on the
    /// way) completes the run, records the retry as recovered and clears the card.
    pub(super) async fn give_up_on_retry(&mut self) {
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        run.stopping = true;
        let turn = run.turn_id.clone();
        let view = run.wait.view();
        tracing::warn!(thread = %self.id, run = %run.run_id, "the provider did not recover: stopping the turn");
        self.publish_wait(view);
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.interrupt_or_fence(&turn).await;
    }

    pub(super) fn stream_delta(
        &mut self,
        turn_id: &str,
        item_id: &ItemId,
        kind: ContentStreamKind,
        text: &str,
    ) {
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if run.turn_id != turn_id || text.is_empty() {
            return; // an empty delta is only a sign of life ([Self::watch_engine_event])
        }
        if kind != ContentStreamKind::AssistantText {
            self.host.stream_text(&self.id, item_id, kind, text);
            return;
        }
        let plan = run.retry_recovery.on_assistant_delta(item_id, text);
        for stale in plan.retire_streams {
            self.host.stream_done(&self.id, &stale);
        }
        if let Some(delta) = plan.emit_text {
            self.host.stream_text(&self.id, item_id, kind, &delta);
        }
    }

    // ------------------------------------------------------------------ engine events
}
