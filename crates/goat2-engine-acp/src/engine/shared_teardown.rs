//! Process failure, stop, force-stop and exit.

use super::*;

impl Shared {
    /// v1 an `onStderr` transport error: the open turn fails with `message` and the process ends,
    /// so the next turn starts a fresh one.
    pub(super) fn fail_process(self: &Arc<Self>, message: String) {
        self.closing.store(true, Ordering::SeqCst);
        let current = self
            .state
            .lock()
            .expect("state")
            .turn
            .as_ref()
            .map(|t| (t.turn_id.clone(), t.prompt_seq));
        if let Some((turn_id, seq)) = current {
            self.settle(&turn_id, seq, Err(message.clone()));
        }
        self.terminate(message);
    }

    pub(super) fn terminate(self: &Arc<Self>, reason: String) {
        self.closing.store(true, Ordering::SeqCst);
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            shared.stop(reason).await;
        });
    }

    pub(super) async fn wait_teardown(&self) {
        let mut rx = self.teardown_done.subscribe();
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }

    pub(super) async fn stop(&self, reason: String) {
        self.stop_inner(reason, false).await;
    }

    /// Planned idle engine reclaim shutdown: claims teardown ownership first, verifies zero
    /// interrupted work (and zero expired unreported outliving commands) all the way through
    /// `child.shutdown()` and `on_exit`, and only then records `(provider_instance_key, session_id)`
    /// in [Shared::idle_reclaimed]. Any concurrent crash, non-idle stop, or budget-timeout drop
    /// leaves no planned idle-reclaim marker behind.
    pub(super) async fn stop_for_idle_reclaim(&self) {
        self.stop_inner("idle".into(), true).await;
    }

    async fn stop_inner(&self, reason: String, planned_idle: bool) {
        if self
            .stopping
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.closing.store(true, Ordering::SeqCst);
            self.wait_teardown().await;
            if !planned_idle && let Some(session_id) = self.session_id.get() {
                self.idle_reclaimed
                    .remove(&self.provider_instance_key, session_id);
            }
            return;
        }
        let was_closing = self.closing.swap(true, Ordering::SeqCst);
        let terminals_running = self
            .terminals
            .as_ref()
            .is_some_and(|terminals| terminals.has_running());
        let mcp_in_flight = self
            .mcp_over_acp
            .get()
            .is_some_and(|bridge| bridge.has_in_flight());
        // Take the child BEFORE signalling shutdown_tx so the connection exit task cannot grab
        // the `child` mutex and wait 2 s on `wait_stderr_closed` during an explicit stop.
        let child = self.child.lock().await.take();
        // Require the child process group to still be alive before teardown so a crash right
        // before `stop_for_idle_reclaim` claimed `stopping` cannot record a planned-reclaim marker.
        let child_alive_before_stop = child.as_ref().is_none_or(|c| c.group_alive());
        if let Some(bridge) = self.mcp_over_acp.get() {
            bridge.dispose().await;
        }
        if let Some(tx) = self.shutdown_tx.lock().expect("shutdown").take() {
            let _ = tx.send(());
        }
        // v1 adapter.ts:380-382: the session's end ends its client terminals.
        if let Some(terminals) = &self.terminals {
            terminals.dispose_all().await;
        }
        if let Some(mut child) = child {
            let summary = child.shutdown().await;
            if let Some(status) = summary.status {
                let mut exit = self.last_exit.lock().expect("exit");
                if exit.is_none() {
                    *exit = Some(status.to_string());
                }
            }
            let tail = child.stderr_tail();
            if !tail.is_empty() {
                let mut stderr = self.last_stderr.lock().expect("stderr");
                if stderr.is_empty() {
                    *stderr = tail;
                }
            }
        }
        self.on_exit_inner(
            reason,
            planned_idle
                && !was_closing
                && !terminals_running
                && !mcp_in_flight
                && child_alive_before_stop,
        );
        self.teardown_done.send_replace(true);
    }

    /// Hard process-group teardown for wedged cancels and restart-after-interrupt: skips the
    /// stdin-close grace, sends TERM then KILL within 300 ms, reaps the leader, and emits
    /// `EngineEvent::Exited` before returning so the next turn immediately respawns cleanly.
    pub(super) async fn force_stop(&self, reason: String) {
        self.closing.store(true, Ordering::SeqCst);
        if self.stopping.swap(true, Ordering::SeqCst) {
            self.wait_teardown().await;
            if let Some(session_id) = self.session_id.get() {
                self.idle_reclaimed
                    .remove(&self.provider_instance_key, session_id);
            }
            return;
        }
        let child = self.child.lock().await.take();
        if let Some(bridge) = self.mcp_over_acp.get() {
            bridge.dispose().await;
        }
        if let Some(tx) = self.shutdown_tx.lock().expect("shutdown").take() {
            let _ = tx.send(());
        }
        if let Some(terminals) = &self.terminals {
            terminals.dispose_all().await;
        }
        if let Some(mut child) = child {
            let summary = child
                .terminate_group_within(Duration::from_millis(300))
                .await;
            if let Some(status) = summary.status {
                let mut exit = self.last_exit.lock().expect("exit");
                if exit.is_none() {
                    *exit = Some(status.to_string());
                }
            }
        }
        self.on_exit(reason);
        self.teardown_done.send_replace(true);
    }

    /// The process or connection ended: fail an open turn, then `Exited` once.
    pub(super) fn on_exit(&self, reason: String) {
        self.on_exit_inner(reason, false);
    }

    fn on_exit_inner(&self, reason: String, allow_idle_reclaim_marker: bool) {
        let _gate = self.wake_gate.lock().expect("wake gate");
        if self.exited.swap(true, Ordering::SeqCst) {
            return;
        }
        let reason = crate::stderr::redact_extra_secrets(&reason, &self.extra_secrets);
        abort_url_auth_waits(&self.url_auth_waits);
        // v1 adapter.ts:380-382: the session scope ends its client terminals on every end, the
        // agent exiting on its own included (review P2: stop alone missed that path).
        if let Some(terminals) = self.terminals.clone() {
            tokio::spawn(async move { terminals.dispose_all().await });
        }
        let mut out = Vec::new();
        let clean_idle_reclaim = {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let clean_idle = allow_idle_reclaim_marker
                && !state.has_pending_work(std::time::Instant::now(), self.background_command_hold)
                && !state.outliving_commands.had_expired();
            if let Some(wake) = state.wake.take().filter(|wake| wake.offered) {
                out.push(EngineEvent::ContinuationWithdrawn { key: wake.key });
            }
            let mut open_turn = state.turn.take();
            if let Some(turn) = open_turn.as_mut() {
                state.subagents.release_held_tools(&mut turn.projector);
            }
            state.subagents.exited(&mut out);
            // Commands that outlived their run die with the process (outliving.rs).
            state.outliving_commands.clear();
            if let Some(mut turn) = open_turn {
                turn.abort_prompts();
                if let Some(timer) = turn.idle_timer.take() {
                    timer.abort();
                }
                if let Some(timer) = turn.transcript_timer.take() {
                    timer.abort();
                }
                turn.background_command_tasks.clear();
                turn.unnamed_background_command_tasks.clear();
                turn.schedule_tool_calls.clear();
                turn.processed_task_kills.clear();
                let status = if turn.interrupted {
                    TurnItemStatus::Interrupted
                } else {
                    TurnItemStatus::Failed
                };
                turn.projector
                    .end_background_tasks_with(BackgroundStatus::Failed, &mut out);
                turn.projector.finish(status, &mut out);
                let outcome = if turn.interrupted {
                    TurnOutcome::Interrupted
                } else {
                    TurnOutcome::Failed {
                        reason: format!("agent exited: {reason}"),
                    }
                };
                let turn_id = turn.turn_id.clone();
                shared_settle::emit_remaining_steers(
                    &turn_id,
                    &mut turn,
                    &outcome,
                    !state.pending.is_empty(),
                    &mut out,
                );
                let _ = turn.settled_tx.send(true);
                out.push(EngineEvent::TurnFinished { turn_id, outcome });
            }
            self.cancel_pending(state, &mut out);
            clean_idle
        };
        for event in out {
            emit(self, event);
        }
        if let Some(session) = self.session_id.get() {
            if clean_idle_reclaim {
                self.idle_reclaimed
                    .record(&self.provider_instance_key, session);
            } else {
                self.idle_reclaimed
                    .remove(&self.provider_instance_key, session);
            }
            self.flavor.release_runtime(session);
        }
        emit(self, EngineEvent::Exited { reason });
    }
}
