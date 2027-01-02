//! Claude CLI stdout framing, EOF draining, idempotent exit settlement, generation tracking,
//! and process group shutdown.

use super::super::*;

fn exit_item_status(interrupted: bool) -> TurnItemStatus {
    if interrupted {
        TurnItemStatus::Interrupted
    } else {
        TurnItemStatus::Failed
    }
}

impl Inner {
    pub(in crate::engine) async fn kill_process(&self) {
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Some(mut process) = self.process.lock().await.take() {
            process.child.shutdown().await;
        }
    }

    pub(in crate::engine) fn on_line(self: &Arc<Self>, generation: u64, line: &str) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        if let Some(hook) = &self.options.frame_hook {
            hook(generation, line);
        }
        let _gate = self.frame_gate.lock();
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let Ok(frame) = protocol::parse_line(line) else {
            return;
        };
        match frame {
            Inbound::ControlResponse { request_id, result } => {
                // A refused interrupt is undone before any later frame is read, so the turn's own
                // result decides its outcome; a result held for this answer is applied now.
                if let Ok(mut state) = self.state.lock()
                    && let Some((id, turn_id)) = state.interrupt_request.take()
                {
                    if id != request_id {
                        state.interrupt_request = Some((id, turn_id));
                    } else if let Some(turn) = state.turn.as_mut()
                        && turn.id == turn_id
                    {
                        if result.is_err() {
                            turn.interrupted = false;
                        }
                        if let Some(held) = turn.held_for_interrupt.take() {
                            self.on_result(&mut state, &held);
                        }
                    }
                }
                let waiter = self
                    .controls
                    .lock()
                    .ok()
                    .and_then(|mut controls| controls.remove(&request_id));
                if let Some(waiter) = waiter {
                    let _ = waiter.send(result);
                }
            }
            Inbound::ControlRequest {
                request_id,
                request,
            } => self.on_control_request(&request_id, &request),
            Inbound::ControlCancel { request_id } => {
                let removed = self
                    .state
                    .lock()
                    .map(|mut state| state.take_pending(&request_id).is_some())
                    .unwrap_or(false);
                if removed {
                    self.emit(EngineEvent::RequestClosed { key: request_id });
                }
            }
            Inbound::KeepAlive => {}
            Inbound::Message(message) => {
                let mut end = false;
                if let Ok(mut state) = self.state.lock() {
                    self.on_message(&mut state, &message);
                    self.watch_workflow_reports(&mut state);
                    end = self.stop_empty_thinking(&mut state);
                }
                if end {
                    let inner = Arc::clone(self);
                    tokio::spawn(async move { inner.end_process(generation).await });
                }
            }
        }
    }

    pub(super) async fn on_eof(
        &self,
        generation: u64,
        initialized: bool,
        boot_exit: &crate::pre_compaction::BootExitPolicy,
    ) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        if boot_exit.try_hold_eof() {
            if let Ok(mut controls) = self.controls.lock() {
                controls.clear();
            }
            self.reap(generation).await;
            return;
        }
        self.finish_eof(generation, initialized).await;
    }

    pub(super) async fn finish_eof(&self, generation: u64, initialized: bool) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let source = self.stderr.lock().ok().and_then(|s| {
            s.as_ref()
                .filter(|(g, _, _)| *g == generation)
                .map(|(_, tail, closed)| (Arc::clone(tail), closed.clone()))
        });
        let stderr = match source {
            Some((tail, mut closed)) => {
                // stdout and stderr close together; read the reason only once stderr is drained.
                let _ = tokio::time::timeout(STDERR_DRAIN, closed.wait_for(|done| *done)).await;
                tail.lock().map(|t| t.text()).unwrap_or_default()
            }
            None => String::new(),
        };
        let last = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim();
        let reason = if !initialized {
            goat2_engine_api::cli::node_startup_cause(&stderr)
                .map(|cause| format!("Claude exited: {cause}"))
                .unwrap_or_else(|| "Claude exited".into())
        } else if last.is_empty() {
            "Claude exited".to_string()
        } else {
            format!(
                "Claude exited: {}",
                items::truncate(&self.redact_secrets(last), 500)
            )
        };
        let exited = self.settle_exit(Some(generation), &reason);
        // Reap the leader and end its group before saying nothing more follows. A shutdown or
        // close holding the process finishes its own stop first.
        self.reap(generation).await;
        if let Some(reason) = exited {
            self.emit(EngineEvent::Exited { reason });
        }
    }

    /// The one exit settlement (idempotent): stop writing, fail waiting controls and steers,
    /// close open requests, settle the active turn and end retained background subagents.
    /// Returns the `Exited` reason when this call settled, None when the session had already.
    /// `generation` names the process whose exit this is; an older one never touches the
    /// session that replaced it. The check and every change happen under the state lock, which
    /// also guards each generation bump.
    pub(in crate::engine) fn settle_exit(
        &self,
        generation: Option<u64>,
        observed: &str,
    ) -> Option<String> {
        let mut state = self.state.lock().ok()?;
        if generation.is_some_and(|g| g != self.generation.load(Ordering::SeqCst)) {
            return None;
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Ok(mut controls) = self.controls.lock() {
            controls.clear();
        }
        if state.exited {
            return None;
        }
        state.exited = true;
        let reason = if state.shutting_down {
            "shutdown".to_string()
        } else {
            state
                .exit_hint
                .take()
                .unwrap_or_else(|| observed.to_string())
        };
        state.session_requests.clear();
        for (key, _) in state.pending.drain() {
            self.emit(EngineEvent::RequestClosed { key });
        }
        // Waiting steers have no verdict and answer Unknown; failed-write steers already
        // resolved from their delivery error (Declined when Claude was not running).
        state.steer_waiters.clear();
        // A wake the host has not run is gone with the process.
        if let Some(wake) = state.wake.take() {
            self.emit(EngineEvent::ContinuationWithdrawn { key: wake.key });
        }
        let stopping = state.stopping || state.shutting_down;
        if !stopping {
            self.end_unstarted_resumption(&mut state);
            self.end_unstarted_follow_up(&mut state);
        }
        if let Some(turn) = state.turn.as_mut() {
            turn.resumption.restore_stitch(&mut turn.held_text);
        }
        self.flush_text(&mut state, AssistantMessagePhase::Commentary);
        if let Some(turn) = state.turn.take() {
            self.settle_active_turn_on_exit(&mut state, turn, stopping, &reason);
        }
        self.settle_background_subagents_on_exit(&mut state, stopping);
        self.interrupt_workflows(&mut state, stopping, &reason);
        // Background commands and subagents die with the process.
        state.forget_process_work();
        drop(state);
        self.settled.notify_waiters();
        self.lifecycle_known.notify_waiters();
        Some(reason)
    }

    fn settle_active_turn_on_exit(
        &self,
        state: &mut State,
        mut turn: Turn,
        stopping: bool,
        reason: &str,
    ) {
        let tools_status = exit_item_status(turn.interrupted || stopping);
        self.end_open_tools(state, &mut turn, tools_status);
        let steers = std::mem::take(&mut turn.steers);
        self.end_steers(&turn.id, steers, &mut state.steer_waiters, reason);
        if !turn.confirmed {
            return;
        }
        let outcome = if turn.interrupted || stopping {
            TurnOutcome::Interrupted
        } else if turn.billing_failure {
            let code = if turn.billing_spend_limit {
                goat2_engine_api::AccountErrorCode::SpendLimit
            } else {
                goat2_engine_api::AccountErrorCode::BillingRequired
            };
            self.emit(EngineEvent::AccountSignal {
                signal: goat2_engine_api::AccountSignal::of(code),
            });
            TurnOutcome::Failed {
                reason: results::billing_guidance().to_owned(),
            }
        } else {
            if turn.usage_limit && !turn.usage_limit_emitted {
                let reset_at = turn
                    .usage_limit_reset_at
                    .take()
                    .or_else(|| self.cached_usage_limit_reset_at());
                let signal = self.with_account_window(
                    goat2_engine_api::AccountSignal::usage_limit(reset_at.as_deref()),
                );
                self.emit(EngineEvent::UsageLimited {
                    turn_id: Some(turn.id.clone()),
                    message: "Claude API rate limit reached. Try again later.".to_owned(),
                    reset_at,
                });
                self.emit(EngineEvent::AccountSignal { signal });
            }
            TurnOutcome::Failed {
                reason: reason.to_owned(),
            }
        };
        self.emit(EngineEvent::TurnFinished {
            turn_id: turn.id,
            outcome,
        });
    }

    fn settle_background_subagents_on_exit(&self, state: &mut State, stopping: bool) {
        let mut background: Vec<(String, BackgroundSubagent)> =
            state.async_subagents.drain().collect();
        background.sort_by(|a, b| a.0.cmp(&b.0));
        for (tool_use_id, subagent) in background {
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: Some(subagent.turn_id.clone()),
                subagent_id: tool_use_id.clone(),
                status: exit_item_status(stopping),
                title: None,
                progress: None,
                detail: None,
            });
            let body = self.subagent_body(state, &tool_use_id, &subagent.call, None);
            let mut item = self.item(
                state,
                &subagent.turn_id,
                &tool_use_id,
                Some(&tool_use_id),
                exit_item_status(stopping),
                body,
            );
            subagent.call.keep_start(&mut item);
            self.complete(state, &subagent.turn_id, item, Some(&tool_use_id));
        }
    }

    /// Whether this CLI reports `command_lifecycle`, waiting (up to the steer deadline) for the
    /// first frame after the turn's prompt if it has not shown it yet. Unknown when the turn
    /// ends or the deadline passes first.
    pub(in crate::engine) async fn known_lifecycle(&self, turn_id: &str) -> Lifecycle {
        let decided = tokio::time::timeout(self.options.steer_ack_timeout, async {
            loop {
                let known = self.lifecycle_known.notified();
                tokio::pin!(known);
                known.as_mut().enable();
                let (lifecycle, active) = match self.state.lock() {
                    Ok(state) => (
                        state.lifecycle,
                        state.turn.as_ref().is_some_and(|t| t.id == turn_id),
                    ),
                    Err(_) => return Lifecycle::Unknown,
                };
                if lifecycle != Lifecycle::Unknown || !active {
                    return lifecycle;
                }
                known.await;
            }
        })
        .await;
        decided.unwrap_or(Lifecycle::Unknown)
    }

    /// Whether this live session still has process-bound background work running.
    pub(in crate::engine) fn has_pending_background_work(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.exited {
            return false;
        }
        self.settle_overdue_workflows(&mut state);
        state.holds_background_work()
    }

    /// [Self::bump_generation], unless background work runs (then None, nothing changes).
    pub(in crate::engine) fn bump_generation_unless_background(&self) -> Option<u64> {
        let _gate = self.frame_gate.lock();
        let mut state = self.state.lock().ok()?;
        self.settle_overdue_workflows(&mut state);
        if state.holds_background_work() {
            return None;
        }
        self.settle_replaced(&mut state);
        Some(self.generation.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// The next process generation, taken under the state lock so an exit settlement sees either
    /// the old generation with the old session or the new one. The replaced process settles nothing
    /// when it exits, so what it leaves is settled here.
    pub(in crate::engine) fn bump_generation(&self) -> u64 {
        let _gate = self.frame_gate.lock();
        let mut state = self.state.lock();
        if let Ok(state) = state.as_mut() {
            self.settle_replaced(state);
        }
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Wait for and end the process of `generation` (leader and group), if it is still held.
    pub(super) async fn reap(&self, generation: u64) {
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.shutdown().await;
        }
    }

    /// Stop the process of `generation` now (TERM, then KILL after the grace): a broken stdin, or
    /// the close after an interrupt (v1 `interruptUnlessClosed` closes the query). The reader's
    /// EOF then settles the session.
    pub(in crate::engine) async fn close_process(&self, generation: u64, reason: String) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if generation != self.generation.load(Ordering::SeqCst) {
                return;
            }
            self.begin_close(&mut state, reason);
        }
        self.end_process(generation).await;
    }

    /// Settles that this process ends, and why: from here nothing is written to it.
    pub(in crate::engine) fn begin_close(&self, state: &mut State, reason: String) {
        if state.exit_hint.is_none() {
            state.exit_hint = Some(reason);
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
    }

    pub(in crate::engine) async fn end_process(&self, generation: u64) {
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.terminate_group().await;
        }
    }
}
