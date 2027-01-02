//! Process failure, stop, force-stop and exit.

use std::sync::PoisonError;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShutdownMode {
    Graceful { planned_idle: bool },
    Force,
}

impl Shared {
    /// v1 an `onStderr` transport error: the open turn fails with `message` and the process ends,
    /// so the next turn starts a fresh one.
    pub(super) fn fail_process(self: &Arc<Self>, message: String) {
        self.closing.store(true, Ordering::SeqCst);
        let current = self
            .state()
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
        self.stop_inner(
            reason,
            ShutdownMode::Graceful {
                planned_idle: false,
            },
        )
        .await;
    }

    /// Planned idle engine reclaim shutdown: claims teardown ownership first, verifies zero
    /// interrupted work (and zero expired unreported outliving commands) all the way through
    /// `child.shutdown()` and `on_exit`, and only then records `(provider_instance_key, session_id)`
    /// in [Shared::idle_reclaimed]. Any concurrent crash, non-idle stop, or budget-timeout drop
    /// leaves no planned idle-reclaim marker behind.
    pub(super) async fn stop_for_idle_reclaim(&self) {
        self.stop_inner("idle".into(), ShutdownMode::Graceful { planned_idle: true })
            .await;
    }

    /// Hard process-group teardown for wedged cancels and restart-after-interrupt: skips the
    /// stdin-close grace, sends TERM then KILL within 300 ms, reaps the leader, and emits
    /// `EngineEvent::Exited` before returning so the next turn immediately respawns cleanly.
    pub(super) async fn force_stop(&self, reason: String) {
        self.stop_inner(reason, ShutdownMode::Force).await;
    }

    async fn stop_inner(&self, reason: String, mode: ShutdownMode) {
        let (already_stopping, planned_idle) = match mode {
            ShutdownMode::Graceful { planned_idle } => (
                self.stopping
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err(),
                planned_idle,
            ),
            ShutdownMode::Force => {
                self.closing.store(true, Ordering::SeqCst);
                self.force_requested.store(true, Ordering::SeqCst);
                self.force_stop_notify.notify_waiters();
                (self.stopping.swap(true, Ordering::SeqCst), false)
            }
        };
        if already_stopping {
            self.closing.store(true, Ordering::SeqCst);
            self.wait_teardown().await;
            if !planned_idle && let Some(session_id) = self.session_id.get() {
                self.idle_reclaimed
                    .remove(&self.provider_instance_key, session_id);
            }
            return;
        }
        let was_closing = self.closing.swap(true, Ordering::SeqCst);
        let terminals_running = planned_idle
            && self
                .terminals
                .as_ref()
                .is_some_and(|terminals| terminals.has_running());
        let mcp_in_flight = planned_idle
            && self
                .mcp_over_acp
                .get()
                .is_some_and(|bridge| bridge.has_in_flight());
        // Send ACP `session/close` on graceful teardown for agents advertising `session.close`
        // with a bounded drain that fits inside the host shutdown budget and aborts immediately
        // if a `Force` stop arrives.
        let mut close_timed_out = false;
        if matches!(mode, ShutdownMode::Graceful { .. })
            && !self.force_requested.load(Ordering::SeqCst)
            && !self.exited.load(Ordering::SeqCst)
            && self.init.get().is_some_and(|init| init.session_close)
            && let Some(session_id) = self.session_id.get().filter(|id| !id.is_empty())
            && self.conn.get().is_some()
        {
            let close_fut = self.request(
                "session/close",
                json!({ "sessionId": session_id }),
                rewind::SESSION_CLOSE_DRAIN_TIMEOUT,
            );
            tokio::select! {
                biased;
                _ = self.force_stop_notify.notified() => {}
                res = close_fut => {
                    close_timed_out = res.is_err();
                }
            }
        }
        // Take the child BEFORE signalling shutdown_tx so the connection exit task cannot grab
        // the `child` mutex and wait 2 s on `wait_stderr_closed` during an explicit stop.
        let child = self.child.lock().await.take();
        // Require the child process group to still be alive before teardown so a crash right
        // before `stop_for_idle_reclaim` claimed `stopping` cannot record a planned-reclaim marker.
        let child_alive_before_stop =
            !planned_idle || child.as_ref().is_none_or(|c| c.group_alive());
        if let Some(bridge) = self.mcp_over_acp.get() {
            bridge.dispose().await;
        }
        if let Some(tx) = self
            .shutdown_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = tx.send(());
        }
        // v1 adapter.ts:380-382: the session's end ends its client terminals.
        if let Some(terminals) = &self.terminals {
            terminals.dispose_all().await;
        }
        if let Some(mut child) = child {
            let force_now = matches!(mode, ShutdownMode::Force)
                || self.force_requested.load(Ordering::SeqCst)
                || close_timed_out;
            let summary = if force_now {
                child
                    .terminate_group_within(Duration::from_millis(300))
                    .await
            } else {
                child.shutdown().await
            };
            if let Some(status) = summary.status {
                let mut exit = self
                    .last_exit
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if exit.is_none() {
                    *exit = Some(status.to_string());
                }
            }
            if matches!(mode, ShutdownMode::Graceful { .. }) {
                let tail = child.stderr_tail();
                if !tail.is_empty() {
                    let mut stderr = self
                        .last_stderr
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if stderr.is_empty() {
                        *stderr = tail;
                    }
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

    /// The process or connection ended: fail an open turn, then `Exited` once.
    pub(super) fn on_exit(&self, reason: String) {
        self.on_exit_inner(reason, false);
    }

    fn on_exit_inner(&self, reason: String, allow_idle_reclaim_marker: bool) {
        // The gate holds no data, only the order of updates and the exit: an update that panicked
        // under it must not keep the host from hearing that the agent ended. Such an update was cut
        // short, so this end is never recorded as a clean idle reclaim.
        let _gate = self
            .wake_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let allow_idle_reclaim_marker = allow_idle_reclaim_marker && !self.wake_gate.is_poisoned();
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
            let mut guard = self.state();
            let state = &mut *guard;
            let clean_idle = allow_idle_reclaim_marker
                && !state.has_pending_work(std::time::Instant::now(), self.background_command_hold)
                && !state.outliving_commands.had_expired();
            if let Some(wake) = state.wake.take().filter(|wake| wake.offered) {
                out.push(EngineEvent::ContinuationWithdrawn { key: wake.key });
            }
            let mut open_turn = state.turn.take();
            let stopped = open_turn.as_ref().is_some_and(|turn| turn.interrupted);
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
            self.cancel_pending(state, &mut out, !stopped);
            out.extend(state.held.iter().filter_map(|held| held.closing()));
            self.keep_held_requests(state);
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

#[cfg(test)]
mod tests {
    use super::super::test_support::{active_turn, test_shared};
    use super::*;

    /// An update that panicked under the wake gate: the exit still fails the open turn and
    /// reports Exited once, and is not recorded as a clean idle reclaim.
    #[tokio::test]
    async fn an_exit_after_a_panicked_update_still_reaches_the_host() {
        let (shared, mut events) = test_shared();
        shared.state.lock().unwrap().turn = Some(active_turn(1, "hi"));
        let updating = Arc::clone(&shared);
        std::thread::spawn(move || {
            let _gate = updating.wake_gate.lock().unwrap();
            panic!("update failed");
        })
        .join()
        .unwrap_err();

        shared.on_exit_inner("gone".into(), true);
        shared.on_exit_inner("again".into(), true);

        let mut finished = 0;
        let mut exited = Vec::new();
        while let Ok(event) = events.try_recv() {
            match event {
                EngineEvent::TurnFinished { turn_id, outcome } => {
                    assert_eq!(turn_id, "turn-1");
                    assert!(matches!(outcome, TurnOutcome::Failed { .. }));
                    finished += 1;
                }
                EngineEvent::Exited { reason } => exited.push(reason),
                _ => {}
            }
        }
        assert_eq!(finished, 1);
        assert_eq!(exited, ["gone"]);
    }

    /// The same panicked update on an idle session: a planned reclaim leaves no marker, while an
    /// undisturbed one does.
    #[tokio::test]
    async fn a_panicked_update_leaves_no_idle_reclaim_marker() {
        for panicked in [false, true] {
            let (shared, _events) = test_shared();
            if panicked {
                let updating = Arc::clone(&shared);
                std::thread::spawn(move || {
                    let _gate = updating.wake_gate.lock().unwrap();
                    panic!("update failed");
                })
                .join()
                .unwrap_err();
            }
            shared.on_exit_inner("idle".into(), true);
            assert_eq!(
                shared
                    .idle_reclaimed
                    .take(&shared.provider_instance_key, "sess-1"),
                !panicked
            );
        }
    }
}
