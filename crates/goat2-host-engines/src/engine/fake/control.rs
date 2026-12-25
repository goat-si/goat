//! FakeEngine's control surface: test knobs, holds, queued answers and recorded calls.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{EngineDriver, EngineRef, ItemId, ThreadId, TurnItem};
use tokio::sync::mpsc;

use crate::engine::{
    EngineError, EngineEvent, EngineInput, ProgramStatus, RunningProgram, SteerResult, TurnOutcome,
    TurnStartResult,
};

use super::{FakeCall, FakeEngine, FakeScript, ProbeHold, Shared, WithdrawalMark, reply_events};

impl FakeEngine {
    pub fn set_live_capabilities(&self, caps: Option<goat2_contracts::ProviderCapabilities>) {
        self.shared.lock().expect("fake").live_capabilities = caps;
    }
    /// Builder configuring what `EngineFactory::screen_approval_identity()` reports (defaults to
    /// `true` so fake sessions exercise screen capabilities unless a test opts out).
    pub fn with_screen_approval_identity(self, enabled: bool) -> Self {
        self.set_screen_approval_identity(enabled);
        self
    }

    /// Updates what `EngineFactory::screen_approval_identity()` reports for subsequent starts.
    pub fn set_screen_approval_identity(&self, enabled: bool) {
        self.shared.lock().expect("fake").screen_approval_identity = Some(enabled);
    }

    pub fn set_supports_plan_mode(&self, supported: bool) {
        self.shared.lock().expect("fake").supports_plan_mode = supported;
    }

    /// B-08: whether this fake runs bot API confined sessions.
    pub fn set_bot_api_confinement(&self, supported: bool) {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .bot_api_confinement = supported;
    }

    /// B-08: the confined starts so far.
    pub fn confined_starts(&self) -> Vec<super::FakeConfinedStart> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .confined_starts
            .clone()
    }
    pub fn set_fork_capabilities(&self, capabilities: goat2_contracts::ProviderCapabilities) {
        self.shared.lock().expect("fake").fork_capabilities = Some(capabilities);
    }

    pub fn set_fork_result(&self, result: Result<EngineRef, EngineError>) {
        self.shared.lock().expect("fake").fork_result = Some(result);
    }

    pub fn fork_specs(&self) -> Vec<crate::engine::NativeForkSpec> {
        self.shared.lock().expect("fake").fork_specs.clone()
    }

    pub fn hold_forks(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").fork_hold = Some(rx);
        ProbeHold(tx)
    }

    /// From now on start_turn waits, before it decides its answer, until the returned hold is
    /// released (or dropped): a turn start the engine has not accepted yet.
    pub fn hold_all_turn_starts(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").all_turn_start_hold = Some(rx);
        ProbeHold(tx)
    }

    /// start_turn calls waiting on [FakeEngine::hold_all_turn_starts] now.
    /// Starts and turns whose [SendGate](crate::engine::SendGate) refused them (P0-01.8).
    pub fn refused_sends(&self) -> usize {
        self.shared.lock().expect("fake").refused_sends
    }

    pub fn turn_starts_held_by_all(&self) -> usize {
        self.shared.lock().expect("fake").turn_starts_held_by_all
    }

    /// From now on every interrupt call waits, before it records or does anything, until the
    /// returned hold is released (or dropped): an engine whose driver never answers the interrupt.
    pub fn hold_interrupt_calls(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").interrupt_call_hold = Some(rx);
        ProbeHold(tx)
    }

    /// interrupt calls waiting on [FakeEngine::hold_interrupt_calls] now.
    pub fn interrupt_calls_held(&self) -> usize {
        self.shared.lock().expect("fake").interrupt_calls_held
    }

    /// From now on an interrupt that names no turn cancels the start its session holds at that
    /// moment ([FakeEngine::hold_all_turn_starts]): it answers Declined, as Codex's driver declines
    /// its current dispatch on an empty-id stop. A start that begins after it, or one on another
    /// session (a newer engine process), is not touched.
    pub fn empty_interrupts_cancel_held_starts(&self, on: bool) {
        self.shared
            .lock()
            .expect("fake")
            .empty_interrupt_cancels_start = on;
    }

    /// Held starts an empty-id interrupt cancelled so far
    /// ([FakeEngine::empty_interrupts_cancel_held_starts]).
    pub fn starts_cancelled_by_empty_interrupts(&self) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .starts_cancelled_by_empty_interrupts
    }

    /// From now on an ungated start_turn waits, before its gate, until the returned hold is
    /// released (or dropped).
    pub fn hold_ungated_turns(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").ungated_turn_hold = Some(rx);
        ProbeHold(tx)
    }

    /// Ungated start_turn calls waiting on [FakeEngine::hold_ungated_turns] now.
    pub fn ungated_turns_held(&self) -> usize {
        self.shared.lock().expect("fake").ungated_turns_held
    }

    /// From now on an ungated start_turn goes through the gate its session was started with
    /// (ACP passes a first prompt that carries the session's preamble through it).
    pub fn ungated_turns_use_the_session_gate(&self) {
        self.shared
            .lock()
            .expect("fake")
            .ungated_turns_use_session_gate = true;
    }

    /// The next gated start_turn answers `Declined(SEND_REFUSED_MEMORY_WITHDRAWN)` as if its
    /// gate refused it, without asking the gate (the turn's own memory was withdrawn).
    pub fn refuse_next_gated_turn(&self) {
        self.shared.lock().expect("fake").refuse_gated_turns += 1;
    }

    pub fn new(script: FakeScript) -> Self {
        let engine = Self::default();
        engine.shared.lock().expect("fake").script = script;
        engine
    }

    /// Make every later answer_request fail with an error that names the key.
    pub fn fail_answers(&self, fail: bool) {
        self.shared.lock().expect("fake").fail_answers = fail;
    }

    /// Let read_item answer this item for that engine locator (a detail re-read, get_turn_item).
    pub fn set_read_item(&self, turn_id: &str, item_id: &str, item: TurnItem) {
        self.shared
            .lock()
            .expect("fake")
            .read_items
            .insert((turn_id.to_string(), item_id.to_string()), item);
    }

    /// Let read_subagent_detail answer this subagent item's run (G25 2C).
    pub fn set_subagent_detail(&self, item_id: &str, detail: goat2_engine_api::SubagentDetail) {
        self.shared
            .lock()
            .expect("fake")
            .subagent_details
            .insert(item_id.to_string(), detail);
    }

    /// Report these capability flags instead of Codex's.
    pub fn set_capabilities(&self, capabilities: goat2_contracts::ProviderCapabilities) {
        self.shared.lock().expect("fake").capabilities = Some(capabilities);
    }

    /// Say the driver keeps a session to its skill scope (as Codex does, B-14).
    pub fn set_enforces_skill_scope(&self, on: bool) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.enforces_skill_scope = on;
        }
    }

    /// Codex's flags with active steering off (an engine that cannot steer).
    pub fn without_steering(&self) {
        let mut caps = crate::engine::codex::codex_capabilities();
        caps.turns.supports_active_steering = false;
        self.set_capabilities(caps);
    }

    pub fn set_script(&self, script: FakeScript) {
        self.shared.lock().expect("fake").script = script;
    }

    /// What generate_text answers from now on (None: Unsupported, Some(Err): a driver error),
    /// and how long it takes.
    pub fn set_text_answer(
        &self,
        answer: Option<Result<serde_json::Value, String>>,
        delay: Duration,
    ) {
        self.set_text_result(answer.map(|a| a.map_err(EngineError::Transport)), delay);
    }

    /// Like [FakeEngine::set_text_answer], with the driver error given as it is (a refusal).
    pub fn set_text_result(
        &self,
        answer: Option<Result<serde_json::Value, EngineError>>,
        delay: Duration,
    ) {
        let mut shared = self.shared.lock().expect("fake");
        shared.text_answer = answer;
        shared.text_delay = delay;
    }

    /// Hold every generate_text call until [FakeEngine::release_text].
    pub fn hold_text(&self) {
        self.shared.lock().expect("fake").text_hold =
            Some(Arc::new(tokio::sync::Semaphore::new(0)));
    }

    /// Let held generate_text calls answer.
    pub fn release_text(&self) {
        if let Some(hold) = self.shared.lock().expect("fake").text_hold.take() {
            hold.add_permits(tokio::sync::Semaphore::MAX_PERMITS / 2);
        }
    }

    /// Make generate_text panic (true) or answer again (false).
    pub fn panic_text(&self, panic: bool) {
        self.shared.lock().expect("fake").text_panic = panic;
    }

    /// The sessions [crate::engine::EngineFactory::remove_session] was called for.
    pub fn removed_sessions(&self) -> Vec<crate::engine::SessionRemoval> {
        self.shared.lock().expect("fake").removed_sessions.clone()
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.shared.lock().expect("fake").calls.clone()
    }

    /// Texts passed to start_turn, including calls the fake declines.
    pub fn turn_attempts(&self) -> Vec<(ThreadId, Vec<String>)> {
        self.shared.lock().expect("fake").turn_attempts.clone()
    }

    /// The attachments of each input start_turn and steer were handed (declined ones included),
    /// as the engine got them.
    pub fn input_attachments(&self) -> Vec<(ThreadId, Vec<goat2_contracts::ChatAttachment>)> {
        self.shared.lock().expect("fake").input_attachments.clone()
    }

    pub fn input_kinds(&self) -> Vec<(ThreadId, goat2_engine_api::EngineInputKind)> {
        self.shared.lock().expect("fake").input_kinds.clone()
    }

    /// The most concurrent process starts seen.
    pub fn max_concurrent_starts(&self) -> usize {
        self.max_starting.load(Ordering::SeqCst)
    }

    pub fn push_turn_result(&self, thread_id: &ThreadId, result: TurnStartResult) {
        let mut shared = self.shared.lock().expect("fake");
        shared
            .turn_results
            .entry(thread_id.clone())
            .or_default()
            .push_back(result);
    }

    /// Answer the next turn start of any thread (one without its own queued answer) with this,
    /// for a thread whose id is not known yet.
    pub fn push_next_turn_result(&self, result: TurnStartResult) {
        self.shared
            .lock()
            .expect("fake")
            .next_turn_results
            .push_back(result);
    }

    pub fn push_steer_result(&self, thread_id: &ThreadId, result: SteerResult) {
        let mut shared = self.shared.lock().expect("fake");
        shared
            .steer_results
            .entry(thread_id.clone())
            .or_default()
            .push_back(result);
    }

    /// The process group id a thread's fake process reports.
    pub fn set_pgid(&self, thread_id: &ThreadId, pgid: i32) {
        self.shared
            .lock()
            .expect("fake")
            .pgids
            .insert(thread_id.clone(), pgid);
    }

    /// Attach a test child to a session so shutdown reaps it like a real engine.
    pub fn set_shutdown_child(&self, thread_id: &ThreadId, child: tokio::process::Child) {
        self.shared
            .lock()
            .expect("fake")
            .shutdown_children
            .insert(thread_id.clone(), child);
    }

    /// Waits until a hanging shutdown of this thread's session ([FakeEngine::hang_shutdown]) was
    /// given up by its caller (its future dropped): a host that abandoned the engine.
    pub async fn shutdown_abandoned(&self, thread_id: &ThreadId) {
        self.wait_for_shutdowns(|shared| shared.abandoned_shutdowns.get(thread_id))
            .await;
    }

    /// Waits until a hanging shutdown of this thread's session ([FakeEngine::hang_shutdown]) has
    /// begun. The waiter is woken in the shutdown call itself, so it runs before the clock can
    /// move on.
    pub async fn shutdown_hanging(&self, thread_id: &ThreadId) {
        self.wait_for_shutdowns(|shared| shared.hanging_shutdowns.get(thread_id))
            .await;
    }

    async fn wait_for_shutdowns(&self, count: impl Fn(&Shared) -> Option<&usize>) {
        loop {
            let notify = self
                .shared
                .lock()
                .expect("fake")
                .abandoned_shutdown_notify
                .clone();
            let abandoned = notify.notified();
            tokio::pin!(abandoned);
            abandoned.as_mut().enable();
            if count(&self.shared.lock().expect("fake")).is_some_and(|n| *n > 0) {
                return;
            }
            abandoned.await;
        }
    }

    /// Make this thread's session shutdown never finish.
    pub fn hang_shutdown(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .hang_shutdown
            .insert(thread_id.clone());
    }

    /// Shutdowns of this thread's sessions called from now on finish again; one already hanging
    /// ([FakeEngine::hang_shutdown]) keeps hanging.
    pub fn stop_hanging_shutdown(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .hang_shutdown
            .remove(thread_id);
    }

    pub fn set_rss(&self, thread_id: &ThreadId, bytes: u64) {
        self.shared
            .lock()
            .expect("fake")
            .rss
            .insert(thread_id.clone(), bytes);
    }

    /// What this thread's live session answers from program_status until its next process
    /// start (default Unknown).
    pub fn set_program_status(&self, thread_id: &ThreadId, status: ProgramStatus) {
        self.shared
            .lock()
            .expect("fake")
            .program_status
            .insert(thread_id.clone(), status);
    }

    /// Mark this thread's live session as exited/closing until a fresh process start replaces it.
    pub fn mark_exited(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .exited_sessions
            .insert(thread_id.clone());
    }

    /// What this thread's sessions answer from is_resumable (default true), across starts.
    pub fn set_resumable(&self, thread_id: &ThreadId, resumable: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if resumable {
            shared.not_resumable.remove(thread_id);
        } else {
            shared.not_resumable.insert(thread_id.clone());
        }
    }

    /// What this thread's sessions answer from has_pending_background_work (default false).
    pub fn set_background_work(&self, thread_id: &ThreadId, running: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if running {
            shared.background_work.insert(thread_id.clone());
        } else {
            shared.background_work.remove(thread_id);
        }
    }

    /// How often this thread's sessions answered is_resumable (one per host idle check).
    pub fn resumable_queries(&self, thread_id: &ThreadId) -> usize {
        let shared = self.shared.lock().expect("fake");
        shared
            .resumable_queries
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// What this thread's live session answers from running_program until its next process
    /// start (default None).
    pub fn set_running_program(&self, thread_id: &ThreadId, program: RunningProgram) {
        self.shared
            .lock()
            .expect("fake")
            .running_program
            .insert(thread_id.clone(), program);
    }

    /// What the next probes answer.
    pub fn set_probe(&self, probe: Result<goat2_contracts::ProviderProbeResult, EngineError>) {
        self.shared.lock().expect("fake").probe = Some(probe);
    }

    /// What probing one provider instance answers (two instances listing different models).
    pub fn set_probe_for(
        &self,
        instance_id: &str,
        probe: Result<goat2_contracts::ProviderProbeResult, EngineError>,
    ) {
        self.shared
            .lock()
            .expect("fake")
            .probe_for
            .insert(instance_id.to_owned(), probe);
    }

    /// Make every session's native skill list hang (a discovery stuck on a slow folder).
    pub fn stall_native_skill_discovery(&self) {
        self.shared.lock().expect("fake").stall_native_skills = true;
    }

    /// Make every probe take `delay`.
    pub fn set_probe_delay(&self, delay: Duration) {
        self.shared.lock().expect("fake").probe_delay = delay;
    }

    /// Hold every probe from now on until the returned [ProbeHold] is released (each still
    /// counts in [FakeEngine::probes] when it starts): a test keeps a probe in flight across a
    /// step without guessing a delay.
    pub fn hold_probes(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").probe_hold = Some(held);
        ProbeHold(open)
    }

    /// Hold steer answers until the returned handle is released.
    pub fn hold_steers(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").steer_hold = Some(held);
        ProbeHold(open)
    }

    /// From now on auth_logout waits until the returned hold is released, then fails.
    pub fn hold_logout(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").logout_hold = Some(held);
        ProbeHold(open)
    }

    /// From now on auth_logout signs the account out.
    pub fn set_logout_succeeds(&self) {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .logout_succeeds = true;
    }

    /// From now on auth_start counts the call, then waits until the returned hold is released.
    pub fn hold_auth_start(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .auth_start_hold = Some(held);
        ProbeHold(open)
    }

    /// How many auth_logout calls arrived.
    pub fn logouts(&self) -> usize {
        self.shared.lock().expect("fake").logouts
    }

    /// Make start_continuation answer Declined (the engine no longer holds the key).
    pub fn decline_continuations(&self, decline: bool) {
        self.shared.lock().expect("fake").decline_continuations = decline;
    }

    /// Report `driver` in the EngineRef of later starts (the fake stands in for any driver).
    pub fn set_driver(&self, driver: EngineDriver) {
        self.shared.lock().expect("fake").driver = Some(driver);
    }

    /// Make start_continuation answer Unknown (no answer from the engine).
    pub fn unknown_continuations(&self, unknown: bool) {
        self.shared.lock().expect("fake").unknown_continuations = unknown;
    }

    /// B-13: serve (or not) cache keepwarm pings and expiry compactions.
    pub fn set_cache_keepwarm(&self, on: bool) {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cache_keepwarm = on;
    }

    /// B-13: (keepwarm pings, expiry compactions) answered so far.
    pub fn cache_requests(&self) -> (usize, usize) {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cache_requests
    }

    /// Hold every later interrupt: the turn keeps running until [FakeEngine::release_interrupts].
    /// Hold every process start (it counts as starting) until called again with false.
    pub fn hold_starts(&self, hold: bool) {
        self.shared.lock().expect("fake").hold_starts = hold;
        if !hold {
            self.start_gate.notify_waiters();
        }
    }

    /// Process starts in flight now.
    pub fn starts_in_flight(&self) -> usize {
        self.starting.load(Ordering::SeqCst)
    }

    /// Hold every later start_turn and start_continuation of a thread (counted by
    /// [FakeEngine::turn_starts_in_flight]) until called again with false; each held call then
    /// answers as it would have (a pushed TurnStartResult included). An accepted start_turn has
    /// recorded its turn and sent its TurnStarted (unless held or delayed) before it waits, like
    /// Codex reporting turn/started before the turn/start answer.
    pub fn hold_turn_starts(&self, thread_id: &ThreadId, hold: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if hold {
            shared.held_turn_starts.insert(thread_id.clone());
        } else {
            shared.held_turn_starts.remove(thread_id);
            drop(shared);
            self.turn_start_gate.notify_waiters();
        }
    }

    /// start_turn / start_continuation calls of a thread waiting in [FakeEngine::hold_turn_starts].
    pub fn turn_starts_in_flight(&self, thread_id: &ThreadId) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .turn_starts_waiting
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// Hold the TurnStarted of a thread's later accepted turns until called again with false,
    /// which sends the held events in order.
    pub fn hold_turn_started(&self, thread_id: &ThreadId, hold: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if hold {
            shared
                .held_turn_started
                .entry(thread_id.clone())
                .or_default();
        } else if let Some(held) = shared.held_turn_started.remove(thread_id) {
            for (tx, event) in held {
                let _ = tx.send(event);
            }
        }
    }

    pub fn hold_interrupts(&self, hold: bool) {
        self.shared.lock().expect("fake").hold_interrupts = hold;
    }

    /// Answer the held interrupts of a thread: each turn finishes as interrupted.
    pub fn release_interrupts(&self, thread_id: &ThreadId) -> usize {
        let mut shared = self.shared.lock().expect("fake");
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut shared.held_interrupts)
            .into_iter()
            .partition(|(t, _)| t == thread_id);
        shared.held_interrupts = rest;
        for (thread, turn) in &mine {
            if shared.active_turn.get(thread).map(String::as_str) == Some(turn.as_str()) {
                shared.active_turn.remove(thread);
                if let Some(tx) = shared.senders.get(thread) {
                    let _ = tx.send(EngineEvent::TurnFinished {
                        turn_id: turn.clone(),
                        outcome: TurnOutcome::Interrupted,
                    });
                }
            }
        }
        mine.len()
    }

    /// Make start_continuation take `delay` before it answers.
    pub fn set_continuation_delay(&self, delay: Duration) {
        self.shared.lock().expect("fake").continuation_delay = delay;
    }

    /// How many probes ran so far.
    pub fn probes(&self) -> usize {
        self.shared.lock().expect("fake").probes
    }

    /// The instances probes were run for, in order.
    pub fn probe_targets(&self) -> Vec<crate::engine::ProviderTarget> {
        self.shared.lock().expect("fake").probe_targets.clone()
    }

    /// The options each host probe (through
    /// [EngineFactory::probe_instance_with](crate::engine::EngineFactory::probe_instance_with))
    /// received, with its instance id, in order.
    pub fn probe_options(&self) -> Vec<(String, crate::engine::ProbeOptions)> {
        self.shared.lock().expect("fake").probe_options.clone()
    }

    /// The instance each session start was handed, in order.
    /// The instructions each session start was handed, in order.
    pub fn start_instructions(&self) -> Vec<Option<crate::engine::Instructions>> {
        self.shared.lock().expect("fake").start_instructions.clone()
    }

    /// P0-01.8: every withdraw_memory call so far (thread, replacement), in order; recorded when
    /// the call arrives, before any hold.
    pub fn withdrawals(&self) -> Vec<(ThreadId, Option<crate::engine::Instructions>)> {
        self.shared.lock().expect("fake").withdrawals.clone()
    }

    /// P0-01.8: where each withdraw_memory call sits among [FakeEngine::calls] (see
    /// [WithdrawalMark]), in call order.
    pub fn withdrawal_marks(&self) -> Vec<WithdrawalMark> {
        self.shared.lock().expect("fake").withdrawal_marks.clone()
    }

    /// From now on withdraw_memory of `thread_id` waits until the returned hold is released (or
    /// dropped): an engine that has not answered yet.
    pub fn hold_withdrawals(&self, thread_id: &ThreadId) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared
            .lock()
            .expect("fake")
            .withdraw_holds
            .insert(thread_id.clone(), rx);
        ProbeHold(tx)
    }

    /// withdraw_memory calls of `thread_id` waiting in [FakeEngine::hold_withdrawals] now.
    pub fn withdrawals_waiting(&self, thread_id: &ThreadId) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .withdrawals_waiting
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// withdraw_memory of `thread_id` answers an error (after any hold) while `fail` is set.
    pub fn fail_withdrawals(&self, thread_id: &ThreadId, fail: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if fail {
            shared.failing_withdrawals.insert(thread_id.clone());
        } else {
            shared.failing_withdrawals.remove(thread_id);
        }
    }

    /// The session skills each session start was handed, in order.
    pub fn start_skills(&self) -> Vec<crate::engine::SessionSkills> {
        self.shared.lock().expect("fake").start_skills.clone()
    }

    pub(super) fn fence_state(&self) -> std::sync::MutexGuard<'_, Shared> {
        (self.shared.lock()).unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether each session start came with a request for the Vault fence, in order.
    pub fn start_fences(&self) -> Vec<(ThreadId, bool)> {
        self.fence_state().start_fences.clone()
    }

    pub fn set_vault_fence_support(
        &self,
        support: goat2_engine_api::vault_fence::VaultFenceSupport,
    ) {
        self.fence_state().vault_fence_support = support;
    }

    pub fn start_targets(&self) -> Vec<Option<crate::engine::ProviderTarget>> {
        self.shared.lock().expect("fake").start_targets.clone()
    }

    /// The resolved external MCP servers each session start was handed, in order.
    pub fn start_external_mcp_servers(&self) -> Vec<Vec<crate::engine::ResolvedExternalMcpServer>> {
        self.shared
            .lock()
            .expect("fake")
            .start_external_mcp_servers
            .clone()
    }

    /// `(thread_id, engine.cwd, resume_id)` for each session start, in order.
    pub fn start_cwds(&self) -> Vec<(ThreadId, String, Option<String>)> {
        self.shared.lock().expect("fake").start_cwds.clone()
    }

    /// Offer sign-in (`methods`, answering a start with `start`) and install (answering with
    /// `install`).
    pub fn set_provider_setup(
        &self,
        auth: Option<(
            Vec<goat2_contracts::ProviderAuthMethod>,
            goat2_contracts::ProviderAuthState,
        )>,
        install: Option<goat2_contracts::ProviderInstallState>,
    ) {
        let mut shared = self.shared.lock().expect("fake");
        shared.setup = Some(goat2_contracts::ProviderSetup {
            can_authenticate: auth.is_some(),
            can_install: install.is_some(),
            documentation_url: None,
        });
        shared.auth = auth;
        shared.install = install;
    }

    /// The update channel of the last sign-in start, to send its later phases.
    pub fn auth_updates(
        &self,
    ) -> Option<mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>> {
        self.shared.lock().expect("fake").auth_updates.clone()
    }

    pub fn auth_starts(&self) -> usize {
        self.shared.lock().expect("fake").auth_starts
    }

    /// Sign-in answers seen: (flow id, interaction id, credential field names).
    pub fn auth_responses(&self) -> Vec<(String, String, Vec<String>)> {
        self.shared.lock().expect("fake").auth_responses.clone()
    }

    /// Flows a pasted sign-in address finished (flow ids; the address is never kept).
    pub fn auth_completions(&self) -> Vec<String> {
        self.shared.lock().expect("fake").auth_completions.clone()
    }

    /// Make auth_respond answer with `flow_id` and `phase` (a driver that names another flow,
    /// or checks a key on submit).
    pub fn set_auth_respond_answer(
        &self,
        flow_id: Option<&str>,
        phase: goat2_contracts::ProviderAuthPhase,
    ) {
        self.shared.lock().expect("fake").auth_respond_answer =
            Some((flow_id.map(str::to_owned), phase));
    }

    /// The update channel of the last install start.
    pub fn install_updates(
        &self,
    ) -> Option<mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>> {
        self.shared.lock().expect("fake").install_updates.clone()
    }

    /// The text of every turn the engine accepted for a thread (inputs joined by newlines).
    pub fn turn_texts(&self, thread_id: &ThreadId) -> Vec<String> {
        self.shared
            .lock()
            .expect("fake")
            .turn_texts
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Inputs handed to the fake, including in-process provenance, for host integration tests.
    pub fn turn_inputs(&self, thread_id: &ThreadId) -> Vec<Vec<EngineInput>> {
        self.shared
            .lock()
            .expect("fake")
            .turn_inputs
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn steer_inputs(&self, thread_id: &ThreadId) -> Vec<Vec<EngineInput>> {
        self.shared
            .lock()
            .expect("fake")
            .steer_inputs
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    /// The turn currently running in a thread's fake process.
    pub fn active_turn(&self, thread_id: &ThreadId) -> Option<String> {
        self.shared
            .lock()
            .expect("fake")
            .active_turn
            .get(thread_id)
            .cloned()
    }

    /// Send an event from a thread's fake process. Returns false when no process is running.
    pub fn emit(&self, thread_id: &ThreadId, event: EngineEvent) -> bool {
        let mut shared = self.shared.lock().expect("fake");
        if let EngineEvent::TurnFinished { .. } = &event {
            shared.active_turn.remove(thread_id);
        }
        shared
            .senders
            .get(thread_id)
            .is_some_and(|tx| tx.send(event).is_ok())
    }

    /// Emit a content delta for the current turn.
    pub fn content_delta(
        &self,
        thread_id: &ThreadId,
        item_id: ItemId,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: &str,
    ) -> bool {
        let Some(turn_id) = self.active_turn(thread_id) else {
            return false;
        };
        self.emit(
            thread_id,
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text: text.to_owned(),
            },
        )
    }

    /// Finish the running turn with a final answer.
    pub fn finish_turn(&self, thread_id: &ThreadId, answer: &str) -> bool {
        let Some(turn_id) = self.active_turn(thread_id) else {
            return false;
        };
        for event in reply_events(thread_id, &turn_id, answer) {
            self.emit(thread_id, event);
        }
        self.emit(
            thread_id,
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Done,
            },
        )
    }

    /// End a thread's process as if it crashed.
    pub fn crash(&self, thread_id: &ThreadId, reason: &str) -> bool {
        let tx = {
            let mut shared = self.shared.lock().expect("fake");
            shared.active_turn.remove(thread_id);
            shared.senders.remove(thread_id)
        };
        tx.is_some_and(|tx| {
            tx.send(EngineEvent::Exited {
                reason: reason.to_owned(),
            })
            .is_ok()
        })
    }
}
