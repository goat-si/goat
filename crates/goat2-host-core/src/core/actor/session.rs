//! Actor methods: Fenced settle, idle, sign-in keys and session drop and memory withdrawal.

use super::*;

impl Actor {
    /// After the fence tripped: stop the engine (its session sign-ins close with it) and settle
    /// the run phase in memory. No `run.finished` is faked: the store settles the run at the
    /// next start like any run cut off by a crash.
    #[inline(never)]
    pub(super) fn settle_fenced(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.settle_fenced_inner())
    }

    pub(super) async fn settle_fenced_inner(&mut self) {
        // Internal (a failed log write), never inside a fenced message: it always stops.
        let _ = self.stop_screen().await;
        if self.session.is_some() {
            self.stop_session("the thread log could not be written")
                .await;
            // Text that was streaming will never complete: later subscribers must not see it.
            self.host.stream_clear(&self.id);
        }
        if !matches!(self.phase, Phase::Idle) {
            let run_id = match &self.phase {
                Phase::Running(run) => Some(run.run_id.clone()),
                _ => None,
            };
            // Dropping the permit (Running, Starting) or abandoning the wait releases the slot.
            self.phase = Phase::Idle;
            self.workspace_hold = None;
            self.fail_pending_goal_control(
                Reason::RestartRequired,
                "this thread could not save its log; restart GOAT to continue",
            );
            self.host.runtime_update(&self.id, |rt| {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
                rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
            });
            if let Some(run_id) = run_id {
                // The run gets no run.finished (the log takes no writes until restart), but a
                // waiting parent must not wait for a restart: it is told now that the run
                // failed, its wait-mode children stop, and the wait mode is forgotten.
                self.stop_wait_children(&run_id);
                self.host.forget_wait_mode(&run_id);
                self.after_run(
                    Some(run_id),
                    ChildResultStatus::Failed,
                    Some("the thread log could not be written"),
                )
                .await;
            }
        }
    }

    pub(super) fn arm_idle(&mut self) {
        self.idle_gen += 1;
        let (gen_, tx, after) = (
            self.idle_gen,
            self.tx.clone(),
            self.host.inner.opts.idle_stop,
        );
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Msg::IdleCheck(gen_));
        });
    }

    /// Decline one engine sign-in request while the session lives. The engine's error text can
    /// name the key, so only the reason is logged.
    /// A failed decline keeps the key for [Self::retry_undeclined_signin_keys].
    /// Callers remove their own entry first; a key that another open sign-in still holds (the
    /// session and a run can share one) is never declined.
    pub(super) async fn decline_signin_key(&mut self, key: &str, why: &str) {
        if self.signin_keys.iter().any(|(_, live)| live == key)
            || self.settled_signin_keys.contains(key)
        {
            return;
        }
        let Some(session) = &self.session else { return };
        let answer = RequestAnswer {
            outcome: RequestOutcome::Decline,
            text: None,
            answers: None,
        };
        if session.session.answer_request(key, answer).await.is_err() {
            tracing::warn!(thread = %self.id, why, "failed to decline a sign-in; will retry");
            if !self.undeclined_signin_keys.iter().any(|k| k == key) {
                self.undeclined_signin_keys.push(key.to_owned());
            }
        } else {
            self.undeclined_signin_keys.retain(|k| k != key);
            self.settled_signin_keys.insert(key.to_owned());
        }
    }

    /// Retry the declines that failed earlier; a key that fails again stays for the next try.
    pub(super) async fn retry_undeclined_signin_keys(&mut self) {
        for key in std::mem::take(&mut self.undeclined_signin_keys) {
            // Never decline a key that belongs to an open sign-in again.
            if self.signin_keys.iter().any(|(_, live)| live == &key) {
                continue;
            }
            self.decline_signin_key(&key, "retrying an earlier decline")
                .await;
        }
    }

    pub(super) fn drop_session(&mut self) {
        self.host.running_items_clear(&self.id);
        self.signin_keys.clear();
        self.undeclined_signin_keys.clear();
        self.settled_signin_keys.clear();
        self.turn_runs.clear();
        self.cut_items.clear();
        self.live_subagents.clear();
        let signins = std::mem::take(&mut self.session_signins);
        let mut closed = self.close_signins(&signins, "the engine stopped");
        let preserved = std::mem::take(&mut self.preserved_signins);
        closed.extend(self.close_signins(&preserved, "the engine stopped"));
        // Runless requests live only as long as the session that raised them.
        self.settled_session_keys.clear();
        let requests: Vec<RequestId> = self.session_requests.drain(..).map(|(_, id)| id).collect();
        closed.extend(self.close_signins(&requests, "the engine stopped"));
        if !closed.is_empty() {
            self.append(closed);
        }
        // A continuation the session held is gone with it: dropped, never sent as a prompt.
        let continuations: Vec<InputId> = self.continuations.drain(..).map(|(id, _)| id).collect();
        self.cancel_queued(&continuations);
        if let Some(s) = self.session.take() {
            self.host.inner.memory.on_session_ended();
            let mut sessions = self.host.inner.sessions.lock().expect("sessions");
            if sessions.get(&self.id).is_some_and(|(p, _)| *p == s.pgen) {
                sessions.remove(&self.id);
            }
            drop(sessions);
            self.host.engine_groups_changed();
            // What this session reported last, with nothing newer, now reads as stale.
            self.host.inner.providers.usage_session_ended(
                &self.host,
                &crate::providers::UsageProducer::new(self.id.clone(), s.pgen),
            );
        }
        self.host.revoke_tokens(&self.id);
        let mut refreshed = false;
        self.host.runtime_update(&self.id, |rt| {
            rt.session_alive = false;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            if rt.start_hold.take().is_some() {
                refreshed = true;
            }
            if rt.run_stop.take().is_some() {
                refreshed = true;
            }
        });
        if refreshed {
            self.host.refresh_overlay_card(&self.id);
        }
    }

    /// PRD providers P9: the live session runs a program that changed since it started
    /// ([EngineSession::program_status] is Stale) and may stop now under the idle stop's
    /// conditions: no open runless request (the person may still answer it through this
    /// session) and no engine subagent still running or delivering. An open session-level
    /// sign-in keeps it for the same reason as a runless request: the person may still be
    /// finishing that login, and stopping would decline it. A queued engine continuation also
    /// keeps the session: only this session can run it, and stopping would drop it. Callers
    /// check the phase; a running turn is never stopped for this.
    /// P0-01.8 (v1 #3973; coordinator decision 2026-12-04): the live session carries frozen
    /// `<goat_memory>` gathered under a memory policy that no longer holds (memory turned off,
    /// the thread's ceiling changed): it takes no further turn, because some engines send the
    /// session's instructions again with every turn (Codex: turn/start additionalContext).
    /// Callers stop it and start a fresh session without that memory (resuming the same
    /// conversation); like a bot rotation, this stops it whatever else it still holds.
    pub(super) fn session_memory_withdrawn(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.frozen_l1.is_some()
                && s.memory_policy.is_none_or(|(generation, ceiling)| {
                    !memory_send_allowed(&self.host, &self.id, generation, ceiling)
                })
        })
    }

    /// P0-01.8 (v1 #3973; [crate::core::memory_withdraw]): the live session carries withdrawn
    /// memory ([Self::session_memory_withdrawn]) and the engine may keep a copy of it outside the
    /// host's gated writes (OpenCode 2's server-side instructions entry): replace that copy with
    /// the instructions built without memory, once per session. The call runs on its own task,
    /// bounded, so this actor and every other session go on meanwhile; on an error or no answer
    /// in time the session is stopped ([Msg::MemoryWithdrawalFailed]). The session is restarted
    /// before its next turn either way.
    pub(super) fn withdraw_session_memory(&mut self) {
        if !self.session_memory_withdrawn() {
            return;
        }
        let Some(live) = self.session.as_mut() else {
            return;
        };
        if live.memory_withdrawal.is_some() {
            return;
        }
        let (ended_tx, ended) = tokio::sync::watch::channel(false);
        let host_stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        live.memory_withdrawal = Some(SessionWithdrawal {
            ended,
            host_stopped: host_stopped.clone(),
        });
        let (session, replacement, pgen) = (
            live.session.clone(),
            live.memory_free_instructions.clone(),
            live.pgen,
        );
        let (host, thread, tx) = (self.host.clone(), self.id.clone(), self.tx.clone());
        let withdrawals = &self.host.inner.memory_withdrawals;
        let bound = withdrawals.bound();
        withdrawals.begin(&thread, pgen);
        tokio::spawn(async move {
            let failure =
                match tokio::time::timeout(bound, session.withdraw_memory(replacement)).await {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(_) => Some(format!("no answer within {} ms", bound.as_millis())),
                };
            // Review R1 P3: a failure that follows the host's own shutdown of the session (sent
            // only once a stop gave up waiting for this call) is that stop's doing, not the
            // engine's: not counted.
            let cut_by_stop =
                failure.is_some() && host_stopped.load(std::sync::atomic::Ordering::SeqCst);
            host.inner
                .memory_withdrawals
                .ended(&thread, pgen, failure.is_none() || cut_by_stop);
            let _ = ended_tx.send(true);
            match failure {
                Some(why) if cut_by_stop => tracing::info!(
                    thread = %thread,
                    why,
                    "the memory withdrawal ended with the host's stop of the engine session"
                ),
                Some(why) => {
                    tracing::warn!(
                        thread = %thread,
                        why,
                        "could not withdraw memory from the engine session"
                    );
                    // Stops the session if it is still the live one.
                    let _ = tx.send(Msg::MemoryWithdrawalFailed { pgen });
                }
                None => {}
            }
        });
    }

    /// P0-01.8 (review R1 P2-1): a session whose memory is withdrawn is about to stop. A stop
    /// (the restart before the next turn, a refused turn, idle, delete, ...) can reach this actor
    /// before [Msg::WithdrawMemory], and the engine's shutdown cancels a withdrawal still in
    /// flight (OpenCode 2 aborts its entry write), leaving an external server's copy with the
    /// memory. So: start the withdrawal if none was asked for this session, and wait for its
    /// verdict (bounded by [crate::core::memory_withdraw::MemoryWithdrawals::bound], which the
    /// call itself also obeys) before the caller sends the shutdown. An error or timeout is
    /// counted failed by the call and the stop goes on.
    pub(super) async fn withdraw_before_stop(&mut self) {
        if !self.session_memory_withdrawn() {
            return;
        }
        self.withdraw_session_memory();
        let Some(SessionWithdrawal {
            ended,
            host_stopped,
        }) = self
            .session
            .as_ref()
            .and_then(|s| s.memory_withdrawal.clone())
        else {
            return;
        };
        let mut ended = ended;
        // The call answers within the bound; the margin only covers a call task that never got
        // to run. A wait that ends there marks the stop as the cause of any later failure.
        let wait = self.host.inner.memory_withdrawals.bound() + std::time::Duration::from_secs(1);
        if tokio::time::timeout(wait, ended.wait_for(|ended| *ended))
            .await
            .is_err()
        {
            host_stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub(super) fn stale_session_restartable(&mut self) -> bool {
        let Some(s) = &self.session else {
            return false;
        };
        if s.session.program_status() != ProgramStatus::Stale {
            return false;
        }
        self.prune_ended_subagents();
        self.session_requests.is_empty()
            && !self.session_signins.iter().any(|id| self.is_open(id))
            && !self.preserved_signins.iter().any(|id| self.is_open(id))
            && self.live_subagents.is_empty()
            && self.continuations.is_empty()
    }

    #[inline(never)]
    pub(super) fn stop_session<'a>(&'a mut self, why: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(self.stop_session_inner(why))
    }

    pub(super) async fn stop_session_inner(&mut self, why: &str) {
        // P0-01.8: withdrawn memory leaves the engine's copy before the engine stops.
        self.withdraw_before_stop().await;
        // Last chance for declines that failed earlier; the session ends after this.
        self.retry_undeclined_signin_keys().await;
        if let Some(s) = &self.session {
            let mut declined: Vec<&String> = Vec::new();
            for (id, key) in &self.signin_keys {
                // Each key is declined once; the engine's error text can name it, so it is not
                // logged.
                if declined.contains(&key) || self.settled_signin_keys.contains(key) {
                    continue;
                }
                declined.push(key);
                if self.is_open(id)
                    && s.session
                        .answer_request(
                            key,
                            RequestAnswer {
                                outcome: RequestOutcome::Decline,
                                text: None,
                                answers: None,
                            },
                        )
                        .await
                        .is_err()
                {
                    tracing::warn!(thread = %self.id, "failed to decline a sign-in before stopping the engine");
                }
            }
            tracing::info!(thread = %self.id, why, "stopping engine process");
            s.session.shutdown().await;
        }
        self.drop_session();
        // Events from the stopped process are ignored from here on.
        self.pgen += 1;
        let pgen = self.pgen;
        self.host.runtime_update(&self.id, |rt| {
            rt.session_alive = false;
            rt.process_generation = pgen;
        });
    }
}
