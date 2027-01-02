//! `turn/start` answers, decode failures, timers and actor exit.

use super::*;

/// Below [CodexSession::force_shutdown]'s own limit, so that call sees the end.
const FORCED_END_LIMIT: Duration = Duration::from_millis(1500);

impl Actor {
    pub(super) async fn on_turn_start_answer(
        &mut self,
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    ) {
        if self.dispatch.as_ref().map(|d| d.attempt) != Some(attempt) {
            return;
        }
        let early = std::mem::take(&mut self.early);
        match result {
            Ok(value) => match value.pointer("/turn/id").and_then(Value::as_str) {
                Some(turn) if self.foreign_start_reply(turn, &value, &early) => {
                    // The message was written. It is unsafe both to adopt this turn
                    // and to assume the message can be sent again.
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "The running turn does not match the requested mode change.".into(),
                    });
                }
                Some(turn) => {
                    let started = value.pointer("/turn/status").and_then(Value::as_str)
                        == Some("inProgress")
                        || self.native_running.as_deref() == Some(turn);
                    if self.native_running.as_deref() == Some(turn) {
                        self.native_running = None;
                    }
                    let run_id = self
                        .dispatch
                        .as_ref()
                        .and_then(|d| d.settings.run_id.clone());
                    let activate_goal = self.dispatch.as_ref().is_some_and(|d| d.activate_goal);
                    // Never announce a turn stopped before its start reply.
                    let interrupt = std::mem::take(&mut self.interrupt_pending);
                    let active_settings =
                        self.dispatch.as_ref().filter(|d| !d.compact).map(|d| {
                            ActiveTurnSettings::from_selection(&d.settings.model_selection)
                        });
                    if let Some(active) = active_settings.clone() {
                        self.last_turn_settings = Some(active.clone());
                        self.thread_settings = Some(active);
                    }
                    self.owned = Some(Owned {
                        model: self
                            .dispatch
                            .as_ref()
                            .filter(|d| !d.compact)
                            .map(|d| d.settings.model_selection.model.clone()),
                        active_settings,
                        settings_unknown: false,
                        turn_id: turn.to_string(),
                        host_turn: turn.to_string(),
                        hold: None,
                        retry_attempt: None,
                        started,
                        interrupting: interrupt,
                        persistent: self.dispatch.as_ref().is_some_and(|d| {
                            !d.compact
                                && d.settings.model_selection.persistence_mode() == Some(true)
                        }),
                        pause_requested: false,
                        ordinal: 0,
                        ticket,
                        run_id,
                        announced: std::cell::Cell::new(false),
                        positions: HashMap::new(),
                        outputs: HashMap::new(),
                        mcp_progress: Default::default(),
                        completed: HashSet::new(),
                        accepted_steers: HashMap::new(),
                        consumed_client_ids: HashSet::new(),
                        pending_finish: None,
                        answered_turn: None,
                        streamed_text: HashSet::new(),
                        saw_user_message: false,
                        hook_block_reason: None,
                        reported_hooks: HashSet::new(),
                        reviews: Default::default(),
                    });
                    if started {
                        self.announce();
                    }
                    if activate_goal && !interrupt {
                        self.goal_activating = true;
                        self.goal_activation_stopped = false;
                        self.goal_activation_generation += 1;
                        let generation = self.goal_activation_generation;
                        let goal_rev = self.goal_revision;
                        let conn = self.conn.clone();
                        let internal = self.internal.clone();
                        let thread = self.codex_thread.clone();
                        tokio::spawn(async move {
                            // Goal status carries no GOAT context.
                            let result = conn
                                .request_value(
                                    "thread/goal/set",
                                    &json!({"threadId": thread, "status": "active"}),
                                )
                                .await;
                            let _ = internal.send(Internal::GoalActivated {
                                generation,
                                goal_rev,
                                result,
                            });
                        });
                    }
                    self.finish_dispatch(TurnStartResult::Accepted {
                        turn_id: turn.to_string(),
                    });
                    if interrupt {
                        let turn = turn.to_string();
                        let _ = self.interrupt(&turn);
                    }
                }
                None => {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Codex answered turn/start with a body GOAT cannot read".into(),
                    });
                    self.decode_failure("turn/start answered without a turn id")
                        .await;
                    return;
                }
            },
            // No write occurred. Only the host can retry without withdrawn memory or with a new
            // session.
            Err(CallError::SendRefused) => self.finish_dispatch(TurnStartResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            }),
            Err(CallError::Rpc(error)) => {
                let active_writer = crate::retry::is_active_writer_conflict(&error);
                let reason = crate::retry::active_writer_message(&error)
                    .map(str::to_owned)
                    .unwrap_or(error.message);
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: reason.clone(),
                });
                if active_writer {
                    self.exit(&reason, false).await;
                    return;
                }
            }
            Err(error) => self.finish_dispatch(TurnStartResult::Unknown {
                reason: error.to_string(),
            }),
        }
        for inbound in early {
            Box::pin(self.handle_inbound(inbound)).await;
        }
    }

    fn foreign_start_reply(&self, turn: &str, value: &Value, early: &[Inbound]) -> bool {
        let Some(dispatch) = self
            .dispatch
            .as_ref()
            .filter(|d| !d.compact && d.settings.model_selection.persistence_mode().is_some())
        else {
            return false;
        };
        let expected = dispatch
            .settings
            .run_id
            .as_ref()
            .map(|id| id.as_str().trim());
        let mismatched = |echo: &str| expected.is_some_and(|id| id != echo);
        self.late_deferred.contains(turn)
            || self.stopped_turns.contains(turn)
            || self.settled.iter().any(|id| id == turn)
            || self.native_running.as_deref() == Some(turn)
            || value
                .pointer("/turn/clientTurnId")
                .and_then(Value::as_str)
                .is_some_and(mismatched)
            || early.iter().any(|event| {
                matches!(event,
                    Inbound::Notification(Notification::TurnStarted(n))
                        if n.thread_id == self.codex_thread && n.turn.id == turn
                        && n.turn.client_turn_id.as_deref().is_some_and(mismatched)
                )
            })
    }

    pub(super) async fn decode_failure(&mut self, what: &str) {
        self.exit(&format!("{what}; GOAT stopped the Codex process"), false)
            .await;
    }

    pub(super) async fn on_timer(&mut self) {
        let now = Instant::now();
        self.send_due_mcp_progress(now);
        if let Some(generation) = self.catalog_refresh.take_due(now) {
            let conn = self.conn.clone();
            let redact = self.redact.clone();
            let internal = self.internal.clone();
            let deadline = now + self.options.guard_list_timeout;
            tokio::spawn(async move {
                let models = crate::probe::refresh_model_catalog(&conn, &redact, deadline)
                    .await
                    .ok();
                let _ = internal.send(Internal::CatalogRefreshed { generation, models });
            });
        }
        if matches!(&self.dispatch, Some(Dispatch { phase: DispatchPhase::CompactWaiting { deadline, .. }, .. }) if now >= *deadline)
        {
            self.finish_dispatch(TurnStartResult::Unknown {
                reason: "Codex accepted compaction but did not report its turn".into(),
            });
            self.exit("Codex did not report the compaction turn", false)
                .await;
            return;
        }
        if self.stop_deadline.is_some_and(|at| now >= at) {
            self.stop_deadline = None;
            self.exit(
                "the stop did not finish within the grace period; GOAT ended the Codex process",
                false,
            )
            .await;
            return;
        }
        let due: Vec<String> = self
            .late_stops
            .iter()
            .filter(|(_, at)| now >= **at)
            .map(|(turn, _)| turn.clone())
            .collect();
        for turn in due {
            // Ended: nothing to stop. Running and not ended within the grace: end the process.
            // Running means Codex named it (turn/started) or reports the thread active with no
            // other turn it named and no run of GOAT's (the late answer said it started). Not
            // running (queued, or the thread idle): it costs nothing yet; look again a grace later.
            let running = self.native_running.as_deref() == Some(turn.as_str())
                || (self.native_running.is_none() && self.owned.is_none() && self.thread_active);
            if self.settled.contains(&turn) {
                self.late_stops.remove(&turn);
            } else if running {
                self.late_stops.clear();
                self.exit(
                    "the stop did not finish within the grace period; GOAT ended the Codex process",
                    false,
                )
                .await;
                return;
            } else {
                self.late_stops.insert(turn, now + self.options.stop_grace);
            }
        }
        // The goal's next turn did not start within the grace: the goal is paused, so Codex does
        // not continue it unowned, and the run ends as its last turn did (v1 pauseClaimedGoal,
        // CodexAdapterV2.ts:5562-5620).
        if self
            .owned
            .as_ref()
            .and_then(|o| o.hold.as_ref())
            .is_some_and(|(_, until)| now >= *until)
        {
            if self.goal_active {
                self.spawn_goal_pause(Vec::new());
            }
            self.settle_hold(None);
        }
        if self.idle_deadline.is_some_and(|at| now >= at) {
            self.idle_deadline = None;
            if !self.is_quiet() {
                // Became busy after the clock was armed; the loop re-arms once quiet again.
                return;
            }
            if self.resume_busy {
                // The resume answered busy and nothing has settled it yet: list turns instead of
                // stopping; a running turn keeps the process, an idle thread re-arms the clock.
                self.spawn_turns_list();
                return;
            }
            // goat-si/goat#8154: what its commands left running on their own outlives this stop too, or there is none.
            let pid = self.child.lock().await.as_ref().map(|child| child.pid());
            if let Some(pid) = pid
                && let Err(why) = goat2_engine_api::agent_memory_limit::keep_detached(pid).await
            {
                eprintln!(
                    "goat2: warning: an idle Codex stays, or its stop would end what its commands left running: {why}"
                );
                return;
            }
            // The move took a moment. What Codex began by itself meanwhile, or the host asked for, keeps it.
            while let Ok(inbound) = self.inbound.try_recv() {
                self.on_inbound_event(Some(inbound)).await;
                if self.exited {
                    return;
                }
            }
            if !self.commands.is_empty() || !self.is_quiet() {
                return;
            }
            self.exit("idle", true).await;
            return;
        }
        let quiet_due = matches!(
            &self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Guarding {
                    quiet_wait: Some((_, at)),
                    ..
                },
                ..
            }) if now >= *at
        );
        if quiet_due {
            self.advance_dispatch().await;
        }
        let interval = self.options.foreign_turn_recheck;
        if let Some(Dispatch {
            phase: DispatchPhase::Guarding {
                recheck: Some(at), ..
            },
            ..
        }) = self.dispatch.as_mut()
            && now >= *at
        {
            *at = now + interval;
            self.spawn_status_read();
        }
        let expired: Vec<u64> = self
            .steers
            .iter()
            .filter(|(_, s)| s.start_deadline.is_some_and(|at| now >= at))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(mut s) = self.steers.remove(&id)
                && let Some(reply) = s.reply.take()
            {
                let _ = reply.send(SteerResult::Declined {
                    reason: "the turn has not started in Codex, so the steer was not sent".into(),
                });
            }
        }
    }

    /// End the process once: close open requests, answer waiting calls, kill the group, emit
    /// Exited (v1 CodexAppServerExit.ts: the session ends and the next open starts a fresh one).
    pub(super) async fn exit(&mut self, reason: &str, orderly: bool) {
        if self.exited {
            return;
        }
        self.ended.store(true, std::sync::atomic::Ordering::Release);
        self.clear_start_hold();
        self.exited = true;
        let keys: Vec<String> = self.pending.drain().map(|(key, _)| key).collect();
        for key in keys {
            self.emit(EngineEvent::RequestClosed { key });
        }
        // Only a start that wrote turn/start may have reached Codex; one still guarding or
        // reading its settings sent nothing (host: Declined holds the inputs for a safe retry).
        let sent = self.dispatch.as_ref().is_some_and(|d| d.goal_mutated)
            || matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(
                    DispatchPhase::Sending
                        | DispatchPhase::CompactWaiting { .. }
                        | DispatchPhase::Adopting { .. }
                )
            );
        self.finish_dispatch(if sent {
            TurnStartResult::Unknown {
                reason: reason.to_string(),
            }
        } else {
            TurnStartResult::Declined {
                reason: reason.to_string(),
            }
        });
        for (_, reply) in self.direct_goals.drain() {
            let _ = reply.send(Err(EngineError::Transport(reason.to_string())));
        }
        for (_, mut steer) in self.steers.drain() {
            if let Some(reply) = steer.reply.take() {
                // A steer still waiting for its turn's native start was never written.
                let reason = reason.to_string();
                let _ = reply.send(if steer.start_deadline.is_some() {
                    SteerResult::Declined { reason }
                } else {
                    SteerResult::Unknown { reason }
                });
            }
        }
        // Subagents still working end with the process (as ACP's do; v1 ends them interrupted
        // when their work stops).
        for emit in self.subagents.end_all() {
            self.emit_subagent(emit);
        }
        self.conn.close_input();
        if let Some(mut child) = self.take_child().await {
            self.end_child(&mut child, orderly).await;
        }
        let forced = self.force_stop.borrow().clone();
        self.emit(EngineEvent::Exited {
            reason: forced.unwrap_or_else(|| reason.to_string()),
        });
    }

    /// The process, unless a forced stop took it; then it is gone once this returns.
    pub(super) async fn take_child(&mut self) -> Option<ChildProcess> {
        self.child.lock().await.take()
    }

    /// Ends the process group. A forced stop also cuts short an ordinary one that is waiting out
    /// its grace, and then waits only [FORCED_END_LIMIT] for the group to be gone.
    pub(super) async fn end_child(
        &mut self,
        child: &mut ChildProcess,
        orderly: bool,
    ) -> crate::process::ExitSummary {
        let ended = tokio::select! {
            biased;
            Ok(_) = self.force_stop.wait_for(Option::is_some) => None,
            summary = async {
                if orderly {
                    child.shutdown().await
                } else {
                    child.terminate_group().await
                }
            } => Some(summary),
        };
        if let Some(summary) = ended {
            return summary;
        }
        end_child_now(child).await
    }
}

/// Kills the process group and waits [FORCED_END_LIMIT] for it to be gone.
pub(super) async fn end_child_now(child: &mut ChildProcess) -> crate::process::ExitSummary {
    child.kill_group();
    tokio::time::timeout(FORCED_END_LIMIT, child.terminate_group())
        .await
        .unwrap_or(crate::process::ExitSummary {
            status: None,
            signalled: true,
            killed: true,
        })
}
