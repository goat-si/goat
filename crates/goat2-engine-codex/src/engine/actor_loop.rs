//! The session actor's event loop: inbound events, deadlines, emitting and command intake.

use super::*;

impl Actor {
    pub(super) async fn run(mut self) {
        // Everything Codex sent before its thread/start or thread/resume answer is already
        // queued; handle it before any host command, so a status notification older than that
        // answer is never taken for a newer one.
        while let Ok(inbound) = self.inbound.try_recv() {
            self.on_inbound_event(Some(inbound)).await;
            if self.exited {
                break;
            }
        }
        loop {
            if self.exited {
                // Answer whatever is still asked, then stop.
                // Closed first: a send after this fails at the session (Declined, nothing sent)
                // instead of landing in a queue that is dropped unanswered (Unknown).
                self.commands.close();
                // recv (not try_recv): after close it still waits for a send that has counted
                // its message but not yet published it, and returns None only when none is left.
                while let Some(command) = self.commands.recv().await {
                    self.refuse_after_exit(command);
                }
                break;
            }
            let deadline = self.next_deadline();
            tokio::select! {
                Ok(()) = self.force_stop.changed() => {
                    self.exit("stopped by GOAT", false).await;
                }
                Some(answer) = self.settings_answers_rx.recv() => {
                    self.on_settings_answer(answer);
                }
                command = self.commands.recv() => match command {
                    Some(command) => self.on_command(command).await,
                    None => self.exit("the GOAT session was dropped", true).await,
                },
                inbound = self.inbound.recv() => self.on_inbound_event(inbound).await,
                Some(internal) = self.internal_rx.recv() => self.on_internal(internal).await,
                Ok(()) = self.hook_trust.changes.changed(), if self.hook_trust.is_open() => {
                    self.on_hook_trust_changed();
                }
                _ = tokio::time::sleep_until(deadline) => self.on_timer().await,
            }
            // A quiet session starts its idle clock (it is reset only by a host command).
            // SB-04: first ask for background terminals on the quiet edge, so the busy flag the
            // host reads never shows a quiet gap while one may run.
            self.poll_terminals();
            self.tell_waiting_notices();
            if self.idle_deadline.is_none() {
                self.arm_idle();
            }
            self.publish_busy();
        }
    }

    /// Codex closed its output: end the group and read stderr to its end first, so the
    /// diagnostic the reason names has Codex's last lines (owner decision: the reason itself is
    /// fixed text).
    pub(super) async fn exit_after_close(&mut self) {
        // It takes no further turn, though its last output is still being read.
        self.ended.store(true, std::sync::atomic::Ordering::Release);
        let mut reason = "Codex exited unexpectedly (status unknown)".to_string();
        if self.force_stop.borrow().is_none()
            && let Some(mut child) = self.take_child().await
        {
            self.conn.close_input();
            let summary = self.end_child(&mut child, false).await;
            let redact = self
                .redact
                .clone()
                .with_extra_secrets(self.answered_secrets.all());
            let details = diagnostic_ref(
                &self.options,
                &redact,
                self.spec_thread.as_str(),
                "exit",
                &child.stderr_tail(),
            );
            reason = format!(
                "Codex exited unexpectedly ({}){details}",
                status_text(&summary)
            );
        }
        self.exit(&reason, false).await;
    }

    pub(super) async fn on_inbound_event(&mut self, inbound: Option<Inbound>) {
        match inbound {
            Some(Inbound::Retired { method }) => {
                self.exit(
                    &format!("Codex stopped answering ({method} past its deadline)"),
                    false,
                )
                .await;
            }
            Some(Inbound::Closed) | None => self.exit_after_close().await,
            Some(inbound) => self.on_inbound(inbound).await,
        }
    }

    pub(super) fn next_deadline(&self) -> Instant {
        let mut deadline = far_future();
        let mut take = |at: Option<Instant>| {
            if let Some(at) = at {
                deadline = deadline.min(at);
            }
        };
        take(self.stop_deadline);
        for at in self.late_stops.values() {
            take(Some(*at));
        }
        take(self.idle_deadline);
        take(self.terminals.deadline());
        if let Some(Dispatch {
            phase: DispatchPhase::CompactWaiting { deadline: at, .. },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        if let Some(Dispatch {
            phase:
                DispatchPhase::Guarding {
                    quiet_wait: Some((_, at)),
                    ..
                },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        for steer in self.steers.values() {
            take(steer.start_deadline);
        }
        if let Some(owned) = &self.owned {
            take(owned.hold.as_ref().map(|(_, until)| *until));
            take(owned.mcp_progress.deadline(Instant::now()));
        }
        if let Some(Dispatch {
            phase: DispatchPhase::Guarding {
                recheck: Some(at), ..
            },
            ..
        }) = &self.dispatch
        {
            take(Some(*at));
        }
        deadline
    }

    /// Every event reaching the host has the instance's private home replaced (never shown or
    /// logged): reasons and Codex's text, request summaries and the waiting and completed
    /// items with their commands, file paths and prompts.
    pub(super) fn emit(&self, mut event: EngineEvent) {
        if let EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } =
            &mut event
        {
            crate::output::scrub_tool_call(item, &self.output_redaction);
        }
        // TurnStarted comes before anything of the turn GOAT started (engine API promise).
        if let Some(turn) = turn_scoped(&event)
            && self.owned.as_ref().is_some_and(|o| o.turn_id == turn)
        {
            self.announce();
        }
        // A goal continuation turn of a run reaches the host under the run's turn id.
        if !self.turn_aliases.is_empty() {
            retarget_turn(&mut event, &|turn| self.host_turn_of(turn));
        }
        let event = redact_event(&self.redact, event);
        for event in self.answered_secrets.hide(event) {
            let _ = self.events.send(event);
        }
    }

    /// TurnStarted for the turn GOAT started, once: when Codex reports it running (its
    /// turn/start answer says inProgress, or turn/started arrives for it), or before its first
    /// item, request or delta. Never for a turn GOAT did not start (v1 CodexAdapterV2.ts:4012-4030
    /// resolves only its own turn context's start on turn/started).
    pub(super) fn announce(&self) {
        if let Some(owned) = &self.owned
            && !owned.announced.get()
            // A turn GOAT is stopping (also one stopped before Codex answered its start) is
            // never announced: the host must not bind calls to a stopped run.
            && !owned.interrupting
            && let Some(run_id) = &owned.run_id
        {
            owned.announced.set(true);
            let _ = self.events.send(EngineEvent::TurnStarted {
                run_id: run_id.clone(),
                turn: EngineTurnRef {
                    driver: EngineDriver::Codex,
                    id: owned.host_turn.clone(),
                },
            });
        }
    }

    pub(super) fn arm_idle(&mut self) {
        self.idle_deadline = match self.options.idle_timeout {
            Some(idle) if self.is_quiet() => Some(Instant::now() + idle),
            _ => None,
        };
    }

    /// Part 4 P4-D: tells the host's idle reclaim whether this driver is quiet.
    pub(super) fn publish_busy(&self) {
        self.busy
            .store(!self.is_quiet(), std::sync::atomic::Ordering::Release);
    }

    /// Nothing runs or waits. A native turn GOAT does not own keeps the process too: stopping
    /// it would kill that turn (v1 treats a working thread as busy, CodexTurnStartGuard.ts:78-105),
    /// and so does a native subagent still working (v1 keeps background subagents alive), and a
    /// background terminal (SB-04, v1 codexThreadStatuses.ts terminalsRunning) or a list of them
    /// still out.
    pub(super) fn is_quiet(&self) -> bool {
        self.turns_quiet() && !self.terminals.holds()
    }

    /// [Self::is_quiet] without background terminals: what decides when they are asked for.
    fn turns_quiet(&self) -> bool {
        self.owned.is_none()
            && self.dispatch.is_none()
            && self.pending.is_empty()
            && self.steers.is_empty()
            && self.direct_goals.is_empty()
            && !self.thread_active
            && self.native_running.is_none()
            && !self.subagents.any_active()
    }

    /// SB-04: sends the background terminal lists that are due ([terminal_watch::TerminalWatch::due]).
    /// Each is an optional read with a short limit: no answer counts as running and never retires
    /// the connection (which would end the terminals it protects).
    pub(super) fn poll_terminals(&mut self) {
        let quiet = self.turns_quiet();
        let Some((generation, threads)) =
            self.terminals
                .due(quiet, &self.codex_thread, Instant::now())
        else {
            return;
        };
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let mut answers = Vec::with_capacity(threads.len());
            for thread in threads {
                let result = conn
                    .optional_read(
                        methods::THREAD_BACKGROUND_TERMINALS_LIST,
                        &json!({ "threadId": thread }),
                        terminal_watch::PROBE_LIMIT,
                    )
                    .await;
                answers.push((thread, terminal_watch::terminals(&result)));
            }
            let _ = internal.send(Internal::TerminalsListed {
                generation,
                answers,
            });
        });
    }

    // ---- commands ----

    pub(super) async fn on_command(&mut self, command: Command) {
        self.idle_deadline = None;
        match command {
            Command::StartTurn {
                inputs,
                settings,
                gate,
                reply,
            } => self.start_turn(inputs, settings, gate, reply).await,
            Command::Steer {
                turn_id,
                inputs,
                reply,
            } => self.steer(turn_id, inputs, reply),
            Command::SetConfig { settings, reply } => self.set_config(settings, reply).await,
            Command::StopSubagent { subagent_id, reply } => {
                let _ = reply.send(self.stop_subagent(&subagent_id));
            }
            Command::Interrupt { turn_id, reply } => {
                let _ = reply.send(self.interrupt(&turn_id));
            }
            Command::PausePersistence { turn_id, reply } => {
                // Already queued completions and goal changes take precedence.
                while let Ok(inbound) = self.inbound.try_recv() {
                    self.on_inbound_event(Some(inbound)).await;
                    if self.exited {
                        return;
                    }
                }
                self.pause_persistence(turn_id, reply);
            }
            Command::StopHeldTurn {
                native_turn_id,
                reply,
            } => {
                let _ = reply.send(self.stop_held_turn(&native_turn_id));
            }
            Command::GoalControl {
                action,
                run_id,
                reply,
            } => self.direct_goal_control(action, run_id, reply),
            Command::Answer { key, answer, reply } => {
                let _ = reply.send(self.answer(&key, answer));
            }
            Command::ReadSubagentDetail { item_id, reply } => {
                let detail = self.subagents.detail_for_item(&item_id, &|text| {
                    let text = self.output_redaction.scrub_output_text(text);
                    self.answered_secrets.hide_in_text(text)
                });
                let _ = reply.send(detail);
            }
            Command::Shutdown { reply } => {
                self.exit("shut down by GOAT", true).await;
                let _ = reply.send(());
            }
        }
        self.arm_idle();
    }

    pub(super) fn refuse_after_exit(&self, command: Command) {
        let reason = "the Codex process has ended".to_string();
        match command {
            Command::StartTurn { reply, .. } => {
                let _ = reply.send(TurnStartResult::Declined { reason });
            }
            Command::Steer { reply, .. } => {
                let _ = reply.send(SteerResult::Declined { reason });
            }
            Command::SetConfig { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
            Command::Interrupt { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
            Command::StopHeldTurn { reply, .. } => {
                let _ = reply.send(Ok(goat2_contracts::StopHeldTurnOutcome::None));
            }
            Command::GoalControl { reply, .. } => {
                let _ = reply.send(Err(EngineError::Transport(reason)));
            }
            Command::PausePersistence { reply, .. } | Command::Answer { reply, .. } => {
                let _ = reply.send(Err(EngineError::Transport(reason)));
            }
            Command::ReadSubagentDetail { reply, .. } => {
                let _ = reply.send(None);
            }
            Command::StopSubagent { reply, .. } => {
                let _ = reply.send(false);
            }
            Command::Shutdown { reply } => {
                let _ = reply.send(());
            }
        }
    }
}
