//! Actor methods: Fenced settle, idle, sign-in keys and session drop and memory withdrawal.

use super::*;
use goat2_host_kit::idle_reclaim::{IdleEngine, IdleTtl, IdleVerdict, idle_verdict};
use std::time::Duration;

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
        self.idle_since = Instant::now();
        let first = self.idle_ttl().unfocused;
        self.arm_idle_in(first);
    }

    /// The idle timer ([Msg::IdleCheck], one live generation at a time). It holds only a weak
    /// mailbox sender, so a pending timer never keeps an evicted actor's mailbox open.
    pub(super) fn arm_idle_in(&mut self, after: Duration) {
        self.idle_gen += 1;
        let (gen_, tx) = (self.idle_gen, self.tx.downgrade());
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::IdleCheck(gen_));
            }
        });
    }

    fn idle_ttl(&self) -> IdleTtl {
        let opts = &self.host.inner.opts;
        IdleTtl::new(opts.idle_stop, opts.idle_stop_unfocused)
    }

    /// Part 4 P4-D: the idle timer fired with no run, no runless request and no live engine
    /// subagent. The engine stops only when its next turn resumes it (the card holds this
    /// session's engine reference and the driver can resume it) and nothing still needs this
    /// process ([goat2_host_kit::idle_reclaim]): the driver's own background work, or work only
    /// this session can finish ([Self::session_holds_work]: an open sign-in the person may still
    /// complete, a queued continuation). The thread holding the warm slot keeps it longer. After
    /// the stop the timer is armed for [Self::evict].
    pub(super) async fn reclaim_idle_engine(&mut self) {
        let holds_work = self.session_holds_work();
        let card_ref = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.engine_ref);
        let Some(session) = &self.session else { return };
        let engine = IdleEngine {
            resumable: session.session.is_resumable()
                && card_ref.is_some_and(|r| !r.id.is_empty() && r == session.engine_ref),
            background_work: holds_work || session.session.has_pending_background_work(),
            focused: self.host.holds_warm_slot(&self.id),
        };
        match idle_verdict(engine, self.idle_since.elapsed(), self.idle_ttl()) {
            IdleVerdict::Reclaim => {
                self.stop_session("idle").await;
                self.idle_since = Instant::now();
                if let Some(after) = self.host.inner.opts.actor_idle_retention {
                    self.arm_idle_in(after);
                }
            }
            IdleVerdict::CheckAgainIn(after) => self.arm_idle_in(after),
            IdleVerdict::Keep => {}
        }
    }

    /// Part 4 P4-D (PERF-P1-03): nothing of this actor's lives only in memory. Its engine is
    /// stopped, and no run, start, wait, timer, hold, request, sign-in, continuation or deferred
    /// switch is open; queued inputs, holds and the card are in the store, so a fresh actor
    /// spawned from the card (as after a host restart) carries on exactly where this one stops.
    fn quiescent(&self) -> bool {
        let past = |at: Option<Instant>| at.is_none_or(|at| at <= Instant::now());
        matches!(self.phase, Phase::Idle)
            && self.session.is_none()
            && !self.preparing
            && self.preparation_cancel.is_none()
            && self.permit_wait.is_none()
            && self.plan_probe_wait.is_none()
            && !self.held
            && self.fork_holds.is_empty()
            && self.stopped_wait_children.is_empty()
            && self.workspace_hold.is_none()
            && self.start_only.is_none()
            && self.start_reply.is_none()
            && self.pending_goal_control.is_none()
            && !self.starts_admitted
            && self.pending_starts == 0
            && !self.tui_wait_armed
            && self.abandoned_checkpoint.is_none()
            && past(self.not_before)
            && past(self.disk_retry_until)
            && !self.workspace_restoring
            && self.disk_retry_wait.is_none()
            && self.restore_failure.is_none()
            && self.usage_limit_snooze.is_none()
            && self.usage_limit_snooze_attempted_until.is_none()
            && self.session_signins.is_empty()
            && self.preserved_signins.is_empty()
            && self.signin_keys.is_empty()
            && self.undeclined_signin_keys.is_empty()
            && self.session_requests.is_empty()
            && self.settle_after.is_none()
            && self.continuations.is_empty()
            && self.progress_wake_inputs.is_empty()
            && !self.watch_updates_held
            && !self.is_fenced()
            && self.live_subagents.is_empty()
            && self.brief_due.is_none()
            && self.deferred_bot_switch.is_none()
            && !self.deleted
            && !self.forgotten
            && self.pending().is_empty()
            && self
                .host
                .runtime_of(&self.id)
                .is_none_or(|rt| !rt.start_interrupts_waiter)
    }

    /// Part 4 P4-D (PERF-P1-03): after an [Msg::IdleCheck] with no engine, leave host memory once
    /// [HostOptions::actor_idle_retention] has passed since the engine stopped and the actor is
    /// [Self::quiescent]. Under the actors lock, the map entry and this actor's own sender must be
    /// the only strong senders and the mailbox empty: a strong sender is only handed out under that
    /// lock, so no host message can be on its way. Weak senders (the idle and provider-wait timers,
    /// the start-interrupt waiter's Tick) can still upgrade: a message they sent before the mailbox
    /// closed is forwarded to a fresh actor, one sent after it is dropped. Each is a wake-up with
    /// nothing left to do for a quiescent actor (no run, no pending input, no armed waiter), and a
    /// fresh actor re-reads everything from the store. True: the caller ends the actor.
    pub(super) fn evict(&mut self, rx: &mut mpsc::UnboundedReceiver<Msg>) -> bool {
        let Some(retention) = self.host.inner.opts.actor_idle_retention else {
            return false;
        };
        // Not quiescent yet (a hold, a request, a deferred switch): look again a retention later.
        let left = if self.quiescent() {
            retention.saturating_sub(self.idle_since.elapsed())
        } else {
            retention
        };
        if !left.is_zero() {
            self.arm_idle_in(left);
            return false;
        }
        let mut actors = self.host.inner.actors.lock().expect("actors");
        let alone = self.tx.strong_count() == 2
            && rx.is_empty()
            && actors
                .get(&self.id)
                .is_some_and(|tx| tx.same_channel(&self.tx));
        if !alone {
            drop(actors);
            self.arm_idle_in(retention);
            return false;
        }
        actors.remove(&self.id);
        rx.close();
        drop(actors);
        while let Ok(msg) = rx.try_recv() {
            self.host.send(&self.id, msg);
        }
        tracing::debug!(thread = %self.id, "idle thread actor evicted");
        true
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
        // An engine that does not take the answer within the shutdown budget counts as a failed
        // decline (retried later): the actor never waits on it longer.
        let declined = tokio::time::timeout(
            crate::core::ENGINE_SHUTDOWN_BUDGET,
            session.session.answer_request(key, answer),
        )
        .await;
        if !matches!(declined, Ok(Ok(_))) {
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
            self.host.inner.secrets.memory().on_session_ended();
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
            s.memory_forced_withdrawn
                || (s.frozen_l1.is_some()
                    && s.memory_policy.is_none_or(|(generation, ceiling)| {
                        !memory_send_allowed(&self.host, &self.id, generation, ceiling)
                    }))
        })
    }

    /// Marks the live session as having its injected memory forcefully revoked (e.g. after
    /// `reset_bot_memory`), fences any in-flight start, runs `withdraw_memory` synchronously with
    /// explicit failure/timeout handling, unconditionally tears down any live session (finishing
    /// an active run cleanly), and verifies the session is gone before returning `Ok`.
    pub(super) async fn force_withdraw_session_memory(&mut self) -> Result<bool, String> {
        self.memory_reset_pending = true;
        let was_starting = matches!(self.phase, Phase::Starting(_));
        let live_info = self.session.as_mut().map(|live| {
            live.memory_forced_withdrawn = true;
            (
                live.session.clone(),
                live.memory_free_instructions.clone(),
                live.pgen,
            )
        });
        if let Some((session, replacement, pgen)) = live_info {
            let withdrawals = self.host.inner.secrets.memory_withdrawals();
            let bound = withdrawals.bound();
            withdrawals.begin(&self.id, pgen);
            let outcome = tokio::time::timeout(bound, session.withdraw_memory(replacement)).await;
            let failed = match outcome {
                Ok(Ok(())) => {
                    withdrawals.ended(&self.id, pgen, true);
                    false
                }
                Ok(Err(error)) => {
                    tracing::warn!(thread = %self.id, %error, "bot memory reset withdraw_memory failed; stopping session");
                    withdrawals.ended(&self.id, pgen, false);
                    true
                }
                Err(_) => {
                    tracing::warn!(thread = %self.id, "bot memory reset withdraw_memory timed out; stopping session");
                    withdrawals.ended(&self.id, pgen, false);
                    true
                }
            };
            let stop_reason = if failed {
                "bot memory reset withdrawal failed"
            } else {
                "bot memory reset"
            };
            self.stop_session(stop_reason).await;
            if matches!(self.phase, Phase::Running(_)) {
                self.finish_run(
                    if failed {
                        RunOutcome::Failed
                    } else {
                        RunOutcome::Interrupted
                    },
                    Some(stop_reason.to_owned()),
                )
                .await;
            }
            if self.session.is_some() {
                return Err(format!(
                    "bot thread {} session remained active after memory reset withdrawal",
                    self.id
                ));
            }
            return Ok(true);
        }
        Ok(was_starting)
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
        let withdrawals = self.host.inner.secrets.memory_withdrawals();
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
            host.inner.secrets.memory_withdrawals().ended(
                &thread,
                pgen,
                failure.is_none() || cut_by_stop,
            );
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
        if let Some(withdrawal) = self.withdrawal_before_stop() {
            withdrawal.wait().await;
        }
    }

    /// The withdrawal a stop of this session waits for before the engine's shutdown
    /// ([Self::withdraw_before_stop]): started here if none was asked for; None when the
    /// session's memory is not withdrawn.
    pub(super) fn withdrawal_before_stop(&mut self) -> Option<crate::core::StopWithdrawal> {
        if !self.session_memory_withdrawn() {
            return None;
        }
        self.withdraw_session_memory();
        let SessionWithdrawal {
            ended,
            host_stopped,
        } = self.session.as_ref()?.memory_withdrawal.clone()?;
        Some(crate::core::StopWithdrawal {
            ended,
            host_stopped,
            // The call answers within the bound; the margin only covers a call task that never
            // got to run.
            wait: self.host.inner.secrets.memory_withdrawals().bound()
                + std::time::Duration::from_secs(1),
        })
    }

    pub(super) fn stale_session_restartable(&mut self) -> bool {
        let Some(s) = &self.session else {
            return false;
        };
        if s.session.program_status() != ProgramStatus::Stale {
            return false;
        }
        !self.session_holds_work()
    }

    /// Work only this session can still finish, which ending it would drop: an open runless
    /// request or session-level sign-in (the person may still answer it through this session), an
    /// engine subagent still running or delivering, a queued engine continuation. A session that
    /// holds any is kept by the restarts that can wait ([Self::stale_session_restartable], the
    /// retirement of an unresponsive session in on_permit).
    pub(super) fn session_holds_work(&mut self) -> bool {
        self.prune_ended_subagents();
        !self.session_requests.is_empty()
            || self.session_signins.iter().any(|id| self.is_open(id))
            || self.preserved_signins.iter().any(|id| self.is_open(id))
            || !self.live_subagents.is_empty()
            || !self.continuations.is_empty()
    }

    /// Ends a session whose engine stopped answering (an out-of-band interrupt it never answered
    /// within the stop grace) without the actor waiting on that engine: the calls an ordinary stop
    /// makes could each wait on it for good. Called only when the session holds no work
    /// ([Self::session_holds_work]), so nothing a person or a parent still waits on is dropped.
    /// Off the actor and bounded, as an ordinary stop does it, withdrawn memory is withdrawn from
    /// the engine first (given up at its bound and counted as an ordinary stop counts it) and then
    /// the engine is shut down, its process group killed if that does not finish
    /// ([crate::core::Host::retire_engine_session]); the process generation moves on, so nothing
    /// from it reaches the next session.
    pub(super) fn retire_unresponsive_session(&mut self, why: &str) {
        // P0-01.8: started before the session is dropped, while it is still the live one.
        let withdrawal = self.withdrawal_before_stop();
        let Some(live) = self.session.as_ref() else {
            return;
        };
        tracing::warn!(thread = %self.id, why, "retiring an unresponsive engine process");
        self.host
            .retire_engine_session(&self.id, live.pgen, live.session.clone(), withdrawal);
        self.drop_session();
        self.pgen += 1;
        let pgen = self.pgen;
        self.host.runtime_update(&self.id, |rt| {
            rt.session_alive = false;
            rt.process_generation = pgen;
        });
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
                    && !matches!(
                        tokio::time::timeout(
                            crate::core::ENGINE_SHUTDOWN_BUDGET,
                            s.session.answer_request(
                                key,
                                RequestAnswer {
                                    outcome: RequestOutcome::Decline,
                                    text: None,
                                    answers: None,
                                },
                            ),
                        )
                        .await,
                        Ok(Ok(_))
                    )
                {
                    tracing::warn!(thread = %self.id, "failed to decline a sign-in before stopping the engine");
                }
            }
            tracing::info!(thread = %self.id, why, "stopping engine process");
            // An engine that does not stop within the shutdown budget has its process group
            // killed, as on host shutdown: a stop, delete or restart never waits on it longer.
            if tokio::time::timeout(crate::core::ENGINE_SHUTDOWN_BUDGET, s.session.shutdown())
                .await
                .is_err()
                && let Some(group) = s.session.process_group_id()
            {
                crate::core::host_lifecycle::kill_engine_group(group);
            }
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
