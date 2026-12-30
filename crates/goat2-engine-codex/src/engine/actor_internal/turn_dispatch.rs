use super::super::*;

impl Actor {
    pub(super) fn on_persistence_interrupt(
        &mut self,
        ticket: u64,
        turn_id: String,
        accepted: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    ) {
        let current = self
            .owned
            .as_mut()
            .filter(|o| o.ticket == ticket && o.turn_id == turn_id);
        if !accepted || current.as_ref().is_some_and(|o| !o.pause_requested) {
            if let Some(owned) = current.filter(|o| o.pause_requested) {
                owned.interrupting = false;
                owned.pause_requested = false;
            }
            let _ = reply.send(Err(EngineError::Transport(
                "The server did not confirm the pause request.".into(),
            )));
            return;
        }
        let running = current.is_some_and(|o| o.pending_finish.is_none());
        if running {
            self.stopped_turns.insert(turn_id.clone());
            self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
        }
        let targets = self.subagents.stop(&turn_id);
        self.spawn_interrupts(targets);
        if !running {
            for emit in self.subagents.sweep(&turn_id) {
                self.emit_subagent(emit);
            }
        }
        let _ = reply.send(Ok(()));
    }

    pub(super) async fn on_turns_listed(
        &mut self,
        status_gen: u64,
        result: Result<Value, CallError>,
    ) {
        // Notifications Codex sent before answering the list are queued: apply them
        // first, so the list is judged against the state at its answer (v1 re-checks
        // after the list, CodexTurnStartGuard.ts:78-86).
        if !self.drain_inbound().await {
            return;
        }
        let list = result
            .ok()
            .and_then(|value| serde_json::from_value::<TurnsListResponse>(value).ok())
            // The schema requires every turn's status; one without it cannot be judged.
            .filter(|list| list.data.iter().all(|turn| turn.status.is_some()));
        if status_gen != self.status_gen {
            // A newer notification supersedes the list. Trust a listed busy turn only while
            // the thread is still working (CodexTurnStartGuard.ts:78-86).
            self.resume_busy = false;
            if self.thread_active
                && self.native_running.is_none()
                && let Some(list) = list
            {
                self.native_running = list
                    .data
                    .into_iter()
                    .find(|t| t.status == Some(TurnStatusWire::InProgress))
                    .map(|t| t.id);
            }
            self.advance_dispatch().await;
            return;
        }
        match list {
            Some(list) => {
                // Only a readable list settles a busy resume.
                self.resume_busy = false;
                if self.native_running.is_none() {
                    self.native_running = list
                        .data
                        .into_iter()
                        .find(|t| t.status == Some(TurnStatusWire::InProgress))
                        .map(|t| t.id);
                }
            }
            None if self.resume_busy && self.native_running.is_none() => {
                // v1 classify: busy with no turn named is "unknown" and fails closed;
                // the busy resume stays unsettled, so a retry lists again.
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex reported this conversation busy and its turns could not be listed, so this could not start. Try again when that turn ends.".into(),
                });
                return;
            }
            None => {}
        }
        self.advance_dispatch().await;
    }

    pub(super) async fn on_compact_answered(
        &mut self,
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    ) {
        if !self.dispatch.as_ref().is_some_and(|d| {
            d.attempt == attempt && d.compact && matches!(d.phase, DispatchPhase::Sending)
        }) {
            return;
        }
        match result {
            Ok(_) => {
                let turn = self.early.iter().find_map(|inbound| match inbound {
                    Inbound::Notification(Notification::TurnStarted(n))
                        if n.thread_id == self.codex_thread =>
                    {
                        Some(n.turn.id.clone())
                    }
                    _ => None,
                });
                if let Some(turn) = turn {
                    self.on_turn_start_answer(
                        attempt,
                        ticket,
                        Ok(json!({"turn":{"id":turn,"status":"inProgress"}})),
                    )
                    .await;
                } else if let Some(dispatch) = self.dispatch.as_mut() {
                    dispatch.phase = DispatchPhase::CompactWaiting {
                        ticket,
                        deadline: Instant::now() + Duration::from_secs(30),
                    };
                }
            }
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
                } else {
                    for inbound in std::mem::take(&mut self.early) {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                }
            }
            Err(error) => {
                self.finish_dispatch(TurnStartResult::Unknown {
                    reason: error.to_string(),
                });
                self.exit("Codex compaction outcome is unknown", false)
                    .await;
            }
        }
    }

    pub(super) async fn on_config_read(
        &mut self,
        ticket: Option<u64>,
        audio_supported: Option<bool>,
        attempt: u64,
        supported: bool,
        summary: Option<String>,
        native_code_mode: Option<bool>,
    ) {
        // What Codex sent before answering config/read is queued: apply it first.
        if !self.drain_inbound().await {
            return;
        }
        if let Some(has_native_code_mode) = native_code_mode
            && self.native_code_mode_reported != Some(has_native_code_mode)
        {
            self.native_code_mode_reported = Some(has_native_code_mode);
            self.emit(EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source: "codex_config_read".into(),
            });
        }
        let current = self
            .dispatch
            .as_ref()
            .is_some_and(|d| d.attempt == attempt && matches!(d.phase, DispatchPhase::Configuring));
        if !current {
            return;
        }
        if !supported {
            self.finish_dispatch(TurnStartResult::Declined {
                reason: "Could not verify persistence mode for this model. Refresh models or turn persistence mode off.".into(),
            });
            return;
        }
        if self.thread_active || self.native_running.is_some() || self.resume_busy {
            // A turn GOAT does not own appeared while the setting was read: judge the
            // start again before anything is sent (v1 CodexTurnStartGuard.ts:113-116).
            self.begin_guarding();
            self.advance_dispatch().await;
            return;
        }
        let audio = self.record_start_audio(ticket, audio_supported);
        self.send_configured_turn_start(attempt, summary, audio);
    }

    pub(super) async fn on_status_read(&mut self, status_gen: u64, quiet: Option<bool>) {
        // Codex reports the thread quiet and nothing newer arrived since the read: the
        // turn the start waits for no longer runs (a stale list entry).
        let waiting = matches!(
            &self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Guarding {
                    refused_steer: Some(_),
                    ..
                },
                ..
            })
        );
        if !waiting {
            return;
        }
        if quiet == Some(true) && status_gen == self.status_gen {
            self.thread_active = false;
            self.resume_busy = false;
            self.native_running = None;
            self.advance_dispatch().await;
            return;
        }
        // A successful read resets the failure count. On exhaustion, decline without sending
        // and leave the input with the user.
        let mut give_up = false;
        if let Some(Dispatch {
            phase: DispatchPhase::Guarding { failed_reads, .. },
            ..
        }) = self.dispatch.as_mut()
        {
            if quiet.is_none() {
                *failed_reads += 1;
                give_up = *failed_reads >= FOREIGN_TURN_READ_FAILURES;
            } else {
                *failed_reads = 0;
            }
        }
        if give_up {
            self.finish_dispatch(TurnStartResult::Declined {
                reason: "Codex is running a turn GOAT did not start and could not report whether it is still running, so this message was not sent. Send it again.".into(),
            });
        }
    }

    pub(super) async fn on_steer_answered(&mut self, steer: u64, result: Result<Value, CallError>) {
        let Some(mut waiting) = self.steers.remove(&steer) else {
            return;
        };
        let answer = match result {
            Ok(value) => {
                if value
                    .get("turnId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
                {
                    SteerResult::Accepted
                } else {
                    // Codex accepted something GOAT cannot confirm (v1 treats it as maybe-taken).
                    self.decode_failure("turn/steer answered without a turnId")
                        .await;
                    SteerResult::Unknown {
                        reason: "Codex answered the steer with a body GOAT cannot read".into(),
                    }
                }
            }
            Err(CallError::Rpc(error)) => SteerResult::Declined {
                reason: error.message,
            },
            Err(error) => SteerResult::Unknown {
                reason: error.to_string(),
            },
        };
        let accepted = matches!(answer, SteerResult::Accepted);
        if let Some(reply) = waiting.reply.take() {
            let _ = reply.send(answer);
        }
        if accepted && let Some(cid) = waiting.inputs.first().map(|i| i.input_id.to_string()) {
            let input_ids: Vec<InputId> =
                waiting.inputs.iter().map(|i| i.input_id.clone()).collect();
            let completed_now = if let Some(owned) = self
                .owned
                .as_mut()
                .filter(|o| o.host_turn == waiting.turn_id || o.turn_id == waiting.turn_id)
            {
                if owned.consumed_client_ids.remove(&cid) {
                    Some((owned.host_turn.clone(), input_ids))
                } else {
                    owned.accepted_steers.insert(cid, input_ids);
                    None
                }
            } else {
                None
            };
            if let Some((turn_id, input_ids)) = completed_now {
                self.emit(EngineEvent::SteerUpdated {
                    turn_id,
                    input_ids,
                    status: SteerStatus::Completed,
                });
            }
        }
        if let Some(host_turn) = self
            .owned
            .as_ref()
            .filter(|o| o.pending_finish.is_some())
            .map(|o| o.host_turn.clone())
            && !self
                .steers
                .values()
                .any(|s| s.start_deadline.is_none() && s.turn_id == host_turn)
            && let Some(owned) = self.owned.take()
            && let Some(outcome) = owned.pending_finish
        {
            self.cancel_unread_steers(&host_turn, owned.accepted_steers);
            self.decline_waiting_steers(&host_turn);
            self.last_finished_host_turn = Some(host_turn.clone());
            self.emit(EngineEvent::TurnFinished {
                turn_id: host_turn,
                outcome,
            });
            self.after_quiet().await;
        }
    }
}
