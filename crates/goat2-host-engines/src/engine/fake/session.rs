//! [EngineSession] for one fake engine process: turns, steers, interrupts and shutdown.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{EngineDriver, EngineTurnRef, ThreadId, TurnItem};

use crate::engine::{
    EngineError, EngineEvent, EngineInput, EngineSession, ProgramStatus, RequestAnswer,
    RunningProgram, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SteerResult, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use crate::util::new_id;

use super::{
    FakeCall, FakeSession, GivenUpWithdrawal, HeldInterruptCall, HeldTurnStart, HeldUngatedTurn,
    HeldWithdrawal, Shared, WithdrawalMark, ids, reply_events, wait_for_release,
};

#[async_trait]
impl EngineSession for FakeSession {
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        self.engine.lock_shared().live_capabilities.clone()
    }
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        let (stalled, skills) = {
            let mut shared = self.engine.lock_shared();
            shared.native_skill_reads += 1;
            (shared.stall_native_skills, shared.native_skills.clone())
        };
        if stalled {
            std::future::pending::<()>().await;
        }
        Ok(skills)
    }
    fn set_goat_turn(&self, goat_turn: Option<String>) {
        let mut shared = self.engine.lock_shared();
        match goat_turn {
            Some(id) => shared.goat_turns.insert(self.thread_id.clone(), id),
            None => shared.goat_turns.remove(&self.thread_id),
        };
    }
    fn goal_recorded(&self, goal: Option<goat2_contracts::ProviderGoal>, recorded: bool) {
        self.engine
            .lock_shared()
            .calls
            .push(FakeCall::GoalRecorded {
                thread_id: self.thread_id.clone(),
                goal,
                recorded,
            });
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// Like a real driver: the gate is passed after the start holds, right before the turn is
    /// "written" (recorded); a refusal records nothing.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let (hold, empty_interrupts_seen, empty_interrupt_notify) = {
            let mut shared = self.engine.lock_shared();
            // An opened (released or dropped) hold holds nothing and counts nothing.
            let hold = shared
                .all_turn_start_hold
                .clone()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                shared.turn_starts_held_by_all += 1;
            }
            let seen = self.empty_interrupts.load(Ordering::SeqCst);
            (hold, seen, shared.empty_interrupt_notify.clone())
        };
        if hold.is_some() {
            // Counted down also when this start is dropped while it waits.
            let _held = HeldTurnStart(self.engine.shared.clone());
            let release = wait_for_release(hold);
            tokio::pin!(release);
            loop {
                let interrupted = empty_interrupt_notify.notified();
                tokio::pin!(interrupted);
                interrupted.as_mut().enable();
                let cancelled = {
                    let mut shared = self.engine.lock_shared();
                    let cancelled = shared.empty_interrupt_cancels_start
                        && self.empty_interrupts.load(Ordering::SeqCst) != empty_interrupts_seen;
                    if cancelled {
                        shared.starts_cancelled_by_empty_interrupts += 1;
                    }
                    cancelled
                };
                if cancelled {
                    return TurnStartResult::Declined {
                        reason: "GOAT stopped this before it was sent to Codex".into(),
                    };
                }
                tokio::select! {
                    () = &mut release => break,
                    () = &mut interrupted => {}
                }
            }
        }
        let gate = match gate {
            Some(gate) => {
                let mut shared = self.engine.lock_shared();
                if shared.refuse_gated_turns > 0 {
                    shared.refuse_gated_turns -= 1;
                    shared.refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
                Some(gate)
            }
            None => {
                let (hold, use_session_gate) = {
                    let mut shared = self.engine.lock_shared();
                    let hold = shared
                        .ungated_turn_hold
                        .clone()
                        .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
                    if hold.is_some() {
                        shared.ungated_turns_held += 1;
                    }
                    (hold, shared.ungated_turns_use_session_gate)
                };
                if hold.is_some() {
                    let _held = HeldUngatedTurn(self.engine.shared.clone());
                    wait_for_release(hold).await;
                }
                use_session_gate
                    .then(|| self.session_gate.clone())
                    .flatten()
            }
        };
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.engine.lock_shared().refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
            },
            None => None,
        };
        let (result, script, started) = {
            let mut shared = self.engine.lock_shared();
            if shared.exited_sessions.contains(&self.thread_id) {
                return TurnStartResult::Declined {
                    reason: "the agent process has ended".into(),
                };
            }
            shared.turn_attempts.push((
                self.thread_id.clone(),
                inputs.iter().map(|input| input.text.clone()).collect(),
            ));
            for input in &inputs {
                shared
                    .input_kinds
                    .push((self.thread_id.clone(), input.kind.clone()));
                shared
                    .input_attachments
                    .push((self.thread_id.clone(), input.attachments.clone()));
            }
            let result = shared
                .turn_results
                .get_mut(&self.thread_id)
                .and_then(VecDeque::pop_front)
                .or_else(|| shared.next_turn_results.pop_front())
                .unwrap_or_else(|| TurnStartResult::Accepted {
                    turn_id: new_id("turn"),
                });
            let mut started = None;
            if let TurnStartResult::Accepted { turn_id } = &result {
                shared
                    .turn_inputs
                    .entry(self.thread_id.clone())
                    .or_default()
                    .push(inputs.clone());
                shared.calls.push(FakeCall::Turn {
                    thread_id: self.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    input_ids: ids(&inputs),
                    texts: inputs.iter().map(|input| input.text.clone()).collect(),
                    model: settings.model_selection.model.clone(),
                });
                shared
                    .active_turn
                    .insert(self.thread_id.clone(), turn_id.clone());
                if settings.model_selection.persistence_mode() == Some(true) {
                    shared
                        .persistent_turn
                        .insert(self.thread_id.clone(), turn_id.clone());
                } else {
                    shared.persistent_turn.remove(&self.thread_id);
                }
                // Like Codex: the recorded turn is running, so its TurnStarted comes before any
                // of its items (and possibly before this answer reaches the host).
                if let Some(run_id) = &settings.run_id {
                    started = Some(EngineEvent::TurnStarted {
                        run_id: run_id.clone(),
                        turn: EngineTurnRef {
                            driver: shared.driver.clone().unwrap_or(EngineDriver::Codex),
                            id: turn_id.clone(),
                        },
                    });
                }
                let text = inputs
                    .iter()
                    .map(|i| i.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                shared
                    .turn_texts
                    .entry(self.thread_id.clone())
                    .or_default()
                    .push(text);
            }
            let script = shared.script.clone();
            let started =
                started.filter(|_| script.reports_turn_started && !script.skip_turn_started);
            // Held TurnStarted: kept with this session's sender (under the same lock that
            // recorded the turn) until FakeEngine::hold_turn_started releases it.
            let started = match (started, shared.held_turn_started.get_mut(&self.thread_id)) {
                (Some(event), Some(held)) => {
                    held.push((self.tx.clone(), event));
                    None
                }
                (started, _) => started,
            };
            (result, script, started)
        };
        if let Some(event) = started {
            if script.turn_started_ms == 0 {
                let _ = self.tx.send(event);
            } else {
                let tx = self.tx.clone();
                let delay = Duration::from_millis(script.turn_started_ms);
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send(event);
                });
            }
        }
        self.wait_turn_start_hold().await;
        if script.turn_start_ms > 0 {
            tokio::time::sleep(Duration::from_millis(script.turn_start_ms)).await;
        }
        if let (TurnStartResult::Accepted { turn_id }, true) = (&result, script.auto_finish) {
            let text = inputs
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let events = reply_events(&self.thread_id, turn_id, &format!("fake reply: {text}"));
            let (tx, turn_id, engine, thread_id) = (
                self.tx.clone(),
                turn_id.clone(),
                self.engine.clone(),
                self.thread_id.clone(),
            );
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(script.turn_ms)).await;
                if engine.active_turn(&thread_id).as_deref() != Some(turn_id.as_str()) {
                    return;
                }
                for event in events {
                    let _ = tx.send(event);
                }
                engine.lock_shared().active_turn.remove(&thread_id);
                let _ = tx.send(EngineEvent::TurnFinished {
                    turn_id,
                    outcome: TurnOutcome::Done,
                });
            });
        }
        result
    }

    /// Like a real driver: the gate is passed right before the continuation is written.
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.engine.lock_shared().refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
            },
            None => None,
        };
        self.start_continuation(key, inputs, settings).await
    }

    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        _settings: &TurnSettings,
    ) -> TurnStartResult {
        self.wait_turn_start_hold().await;
        let delay = self.engine.lock_shared().continuation_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let mut shared = self.engine.lock_shared();
        let result = if shared.decline_continuations {
            TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            }
        } else if shared.unknown_continuations {
            TurnStartResult::Unknown {
                reason: "no answer".into(),
            }
        } else {
            TurnStartResult::Accepted {
                turn_id: new_id("turn"),
            }
        };
        let turn_id = match &result {
            TurnStartResult::Accepted { turn_id } => {
                shared
                    .active_turn
                    .insert(self.thread_id.clone(), turn_id.clone());
                Some(turn_id.clone())
            }
            _ => None,
        };
        shared.calls.push(FakeCall::Continuation {
            thread_id: self.thread_id.clone(),
            key: key.to_owned(),
            turn_id,
            input_ids: ids(&inputs),
        });
        result
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let (result, hold) = {
            let mut shared = self.engine.lock_shared();
            shared
                .steer_inputs
                .entry(self.thread_id.clone())
                .or_default()
                .push(inputs.clone());
            for input in &inputs {
                shared
                    .input_kinds
                    .push((self.thread_id.clone(), input.kind.clone()));
                shared
                    .input_attachments
                    .push((self.thread_id.clone(), input.attachments.clone()));
            }
            let result = shared
                .steer_results
                .get_mut(&self.thread_id)
                .and_then(VecDeque::pop_front)
                .unwrap_or(SteerResult::Accepted);
            shared.calls.push(FakeCall::Steer {
                thread_id: self.thread_id.clone(),
                turn_id: turn_id.to_owned(),
                input_ids: ids(&inputs),
                texts: inputs.into_iter().map(|input| input.text).collect(),
            });
            (result, shared.steer_hold.clone())
        };
        wait_for_release(hold).await;
        result
    }

    async fn read_item(
        &self,
        locator: &goat2_contracts::EngineItemLocator,
    ) -> Result<TurnItem, EngineError> {
        self.engine
            .lock_shared()
            .read_items
            .get(&(
                locator.turn_id.clone(),
                locator.item_id.as_str().to_string(),
            ))
            .cloned()
            .ok_or_else(|| EngineError::Unsupported("read_item".into()))
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        Ok(self
            .engine
            .lock_shared()
            .subagent_details
            .get(item_id)
            .cloned())
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.interrupt_turn(turn_id, false).await
    }

    async fn pause_persistence(&self, turn_id: &str) -> Result<(), EngineError> {
        self.interrupt_turn(turn_id, true).await
    }

    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let mut shared = self.engine.lock_shared();
        shared.calls.push(FakeCall::StopHeldTurn {
            thread_id: self.thread_id.clone(),
            native_turn_id: native_turn_id.to_owned(),
        });
        Ok(goat2_contracts::StopHeldTurnOutcome::Stopping)
    }

    async fn set_config(
        &self,
        settings: &goat2_engine_api::TurnSettings,
    ) -> Result<(), EngineError> {
        let mut shared = self.engine.lock_shared();
        let Some(takes) = shared.takes_settings else {
            return Err(EngineError::Unsupported("set_config".into()));
        };
        if !takes {
            return Err(EngineError::NotAllowed("this mode is refused".into()));
        }
        shared.calls.push(FakeCall::SetConfig {
            thread_id: self.thread_id.clone(),
            runtime_mode: settings.runtime_mode.clone(),
        });
        Ok(())
    }

    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<goat2_engine_api::EngineGoalControlResult, EngineError> {
        use goat2_contracts::{GoalControlAction, ProviderGoal, ProviderGoalStatus};
        let (goal, cleared, resumed_turn_id) = {
            let mut shared = self.engine.lock_shared();
            shared.calls.push(FakeCall::GoalControl {
                thread_id: self.thread_id.clone(),
                action,
                run_id: run_id.clone(),
            });
            match action {
                GoalControlAction::Resume => {
                    let turn_id = format!("fake-goal-turn-{}", shared.calls.len());
                    shared
                        .active_turn
                        .insert(self.thread_id.clone(), turn_id.clone());
                    let goal = ProviderGoal {
                        objective: "fake goal".into(),
                        status: ProviderGoalStatus::Active,
                        tokens_used: None,
                        token_budget: None,
                        time_used_seconds: None,
                        checks: None,
                        last_check: None,
                    };
                    (Some(goal), false, Some(turn_id))
                }
                GoalControlAction::Pause => {
                    let goal = ProviderGoal {
                        objective: "fake goal".into(),
                        status: ProviderGoalStatus::Paused,
                        tokens_used: None,
                        token_budget: None,
                        time_used_seconds: None,
                        checks: None,
                        last_check: None,
                    };
                    (Some(goal), false, None)
                }
                GoalControlAction::Clear => (None, true, None),
            }
        };
        let _ = self
            .tx
            .send(EngineEvent::GoalUpdated { goal: goal.clone() });
        if let (Some(run_id), Some(turn_id)) = (run_id, resumed_turn_id.clone()) {
            let _ = self.tx.send(EngineEvent::TurnStarted {
                run_id,
                turn: goat2_contracts::EngineTurnRef {
                    driver: goat2_contracts::EngineDriver::Codex,
                    id: turn_id,
                },
            });
        }
        Ok(goat2_engine_api::EngineGoalControlResult {
            goal,
            cleared,
            resumed_turn_id,
        })
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let fail = {
            let mut shared = self.engine.lock_shared();
            shared.calls.push(FakeCall::Answer {
                thread_id: self.thread_id.clone(),
                key: key.to_owned(),
                outcome: answer.outcome,
            });
            shared.fail_answers
        };
        if fail {
            return Err(EngineError::Transport(format!("no pending request {key}")));
        }
        let _ = self.tx.send(EngineEvent::RequestClosed {
            key: key.to_owned(),
        });
        Ok(())
    }

    fn reports_turn_started(&self) -> bool {
        // Like Codex by default: an accepted turn with a run id sends TurnStarted (FakeScript
        // can delay or skip it, or play an engine without it).
        self.engine.lock_shared().script.reports_turn_started
    }

    fn process_group_id(&self) -> Option<i32> {
        self.engine
            .lock_shared()
            .pgids
            .get(&self.thread_id)
            .copied()
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        self.engine.lock_shared().rss.get(&self.thread_id).copied()
    }

    fn running_program(&self) -> Option<RunningProgram> {
        self.engine
            .lock_shared()
            .running_program
            .get(&self.thread_id)
            .cloned()
    }

    fn program_status(&self) -> ProgramStatus {
        self.engine
            .lock_shared()
            .program_status
            .get(&self.thread_id)
            .copied()
            .unwrap_or(ProgramStatus::Unknown)
    }

    fn is_exited(&self) -> bool {
        self.engine
            .lock_shared()
            .exited_sessions
            .contains(&self.thread_id)
    }

    fn is_resumable(&self) -> bool {
        let mut shared = self.engine.lock_shared();
        *shared
            .resumable_queries
            .entry(self.thread_id.clone())
            .or_default() += 1;
        !shared.not_resumable.contains(&self.thread_id)
    }

    fn has_pending_background_work(&self) -> bool {
        let shared = self.engine.lock_shared();
        shared.background_work.contains(&self.thread_id)
    }

    async fn keep_detached(
        &self,
    ) -> Result<Option<goat2_engine_api::agent_memory_limit::AgentScope>, String> {
        let shared = self.engine.lock_shared();
        match shared.ends_detached.contains(&self.thread_id) {
            true => Err("the fake engine keeps a daemon".into()),
            false => Ok(None),
        }
    }

    /// P0-01.8: recorded at once; then waits in
    /// [FakeEngine::hold_withdrawals](super::FakeEngine::hold_withdrawals) when set and answers an
    /// error for a thread in [FakeEngine::fail_withdrawals](super::FakeEngine::fail_withdrawals).
    async fn withdraw_memory(
        &self,
        replacement: Option<crate::engine::Instructions>,
    ) -> Result<(), EngineError> {
        let (hold, mark) = {
            let mut shared = self.engine.lock_shared();
            shared
                .withdrawals
                .push((self.thread_id.clone(), replacement));
            let arrived = shared.calls.len();
            shared.withdrawal_marks.push(WithdrawalMark {
                thread_id: self.thread_id.clone(),
                arrived,
                answered: None,
                given_up: None,
            });
            let mark = shared.withdrawal_marks.len() - 1;
            let hold = shared
                .withdraw_holds
                .get(&self.thread_id)
                .cloned()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                *shared
                    .withdrawals_waiting
                    .entry(self.thread_id.clone())
                    .or_default() += 1;
            }
            (hold, mark)
        };
        if hold.is_some() {
            // Counted down when the wait ends, also when the caller gives up (its bound).
            let _waiting = HeldWithdrawal(self.engine.shared.clone(), self.thread_id.clone());
            // Records when the caller gave up, if it drops this call while it waits.
            let mut given_up = GivenUpWithdrawal(Some((self.engine.shared.clone(), mark)));
            wait_for_release(hold).await;
            given_up.0 = None;
        }
        let mut shared = self.engine.lock_shared();
        shared.withdrawal_marks[mark].answered = Some(shared.calls.len());
        if shared.failing_withdrawals.contains(&self.thread_id) {
            return Err(EngineError::Transport("fake withdrawal failure".into()));
        }
        Ok(())
    }

    async fn force_shutdown(&self, reason: &str) {
        self.engine
            .lock_shared()
            .calls
            .push(FakeCall::ForceShutdown {
                thread_id: self.thread_id.clone(),
                reason: reason.to_owned(),
            });
        // A hard teardown kills the process: it never hangs, even where a graceful shutdown would.
        self.stop_process(false).await;
    }

    async fn shutdown(&self) {
        self.stop_process(true).await;
    }

    async fn shutdown_for_idle_reclaim(&self) {
        self.engine
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .push(FakeCall::IdleReclaimShutdown {
                thread_id: self.thread_id.clone(),
            });
        self.stop_process(true).await;
    }
}

impl FakeSession {
    async fn interrupt_turn(&self, turn_id: &str, pause: bool) -> Result<(), EngineError> {
        let hold = {
            let mut shared = self.engine.lock_shared();
            // An opened (released or dropped) hold holds nothing and counts nothing.
            let hold = shared
                .interrupt_call_hold
                .clone()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                shared.interrupt_calls_held += 1;
            }
            hold
        };
        if hold.is_some() {
            // Counted down also when this call is dropped while it waits.
            let _held = HeldInterruptCall(self.engine.shared.clone());
            wait_for_release(hold).await;
        }
        let was_active = {
            let mut shared = self.engine.lock_shared();
            if pause
                && (shared.active_turn.get(&self.thread_id).map(String::as_str) != Some(turn_id)
                    || shared
                        .persistent_turn
                        .get(&self.thread_id)
                        .map(String::as_str)
                        != Some(turn_id)
                    || shared.held_turn_started.contains_key(&self.thread_id)
                    || shared.exited_sessions.contains(&self.thread_id)
                    || shared
                        .held_interrupts
                        .iter()
                        .any(|(id, turn)| id == &self.thread_id && turn == turn_id))
            {
                return Err(EngineError::NotAllowed(
                    "No matching persistent turn.".into(),
                ));
            }
            shared.calls.push(FakeCall::Interrupt {
                thread_id: self.thread_id.clone(),
                turn_id: turn_id.to_owned(),
            });
            if turn_id.is_empty() {
                self.empty_interrupts.fetch_add(1, Ordering::SeqCst);
                shared.empty_interrupt_notify.notify_waiters();
            }
            let active =
                shared.active_turn.get(&self.thread_id).map(String::as_str) == Some(turn_id);
            if active && shared.hold_interrupts {
                shared
                    .held_interrupts
                    .push((self.thread_id.clone(), turn_id.to_owned()));
                return Ok(());
            }
            if active {
                shared.active_turn.remove(&self.thread_id);
            }
            active
        };
        if was_active {
            let _ = self.tx.send(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome: TurnOutcome::Interrupted,
            });
        }
        Ok(())
    }

    /// `shutdown` (`may_hang`: as [FakeEngine::hang_shutdown](super::FakeEngine::hang_shutdown) says) or the
    /// process end of `force_shutdown`.
    async fn stop_process(&self, may_hang: bool) {
        let (hangs, child) = {
            let mut shared = self.engine.lock_shared();
            shared.calls.push(FakeCall::Shutdown {
                thread_id: self.thread_id.clone(),
            });
            shared.senders.remove(&self.thread_id);
            shared.active_turn.remove(&self.thread_id);
            (
                may_hang && shared.hang_shutdown.contains(&self.thread_id),
                shared.shutdown_children.remove(&self.thread_id),
            )
        };
        if let Some(mut child) = child {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if hangs {
            {
                let mut shared = self.engine.lock_shared();
                *shared
                    .hanging_shutdowns
                    .entry(self.thread_id.clone())
                    .or_default() += 1;
                shared.abandoned_shutdown_notify.notify_waiters();
            }
            // Counted as abandoned when the caller drops this shutdown while it hangs.
            struct Abandoned(Arc<Mutex<Shared>>, ThreadId);
            impl Drop for Abandoned {
                fn drop(&mut self) {
                    if let Ok(mut shared) = self.0.lock() {
                        *shared
                            .abandoned_shutdowns
                            .entry(self.1.clone())
                            .or_default() += 1;
                        shared.abandoned_shutdown_notify.notify_waiters();
                    }
                }
            }
            let _abandoned = Abandoned(self.engine.shared.clone(), self.thread_id.clone());
            std::future::pending::<()>().await;
        }
    }
}
