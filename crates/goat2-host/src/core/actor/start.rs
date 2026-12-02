use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::{
    ChildResultStatus, InputId, LogEvent, RunFinished, RunId, RunOutcome, RunStarted,
};

use super::Actor;
use super::msg::Msg;
use super::phase::{
    ActorPhase, PermitWaitGuard, RunSteers, Session, SettleStart, StartingProcessState,
    WaitingPermitState, native_subagent_limit, priority_of, screen_capable_driver,
    start_failed_hold, start_failure,
};
use crate::core::sched::RunPermit;
use crate::engine::{EngineEvent, EngineHandle, EngineSession, McpEndpoint, SessionSpec};
use crate::util::new_id;

impl Actor {
    pub(super) fn maybe_start(&mut self) {
        if !self.phase.is_idle()
            || (self.queue.held && self.queue.start_only.is_none())
            || !self.fork.holds.is_empty()
            || self.resend_blocked()
            || self.is_fenced()
        {
            return;
        }
        let pending = self.pending();
        let head = match &self.queue.start_only {
            Some(only) => pending.iter().find(|q| q.input_id == *only),
            None => pending.first(),
        };
        let Some(head) = head else {
            // A queued start's input left the queue while it waited: nothing starts.
            self.queue.start_only = None;
            return;
        };
        // A worktree is prepared before the first run asks for a permit (PRD part5/worktree §3):
        // nothing is sent until it is ready, and a failed preparation holds the queue until
        // Retry (never retried by itself).
        if self.preparation_blocks() {
            return;
        }
        // A queued start runs its input now; a collect window waits only for the queue.
        if self.queue.start_only.is_none()
            && let Some(at) = self.queue.not_before
        {
            if Instant::now() < at {
                return;
            }
            self.queue.not_before = None;
        }
        let priority = priority_of(&head.source);
        let mut rx = self.host.inner.sched.acquire_for(priority, self.id.clone());
        let tx = self.tx.clone();
        // Decided by the acquisition itself (a snapshot taken before it could race another
        // thread for the last slot): granted now, or the run waits and its inputs are queued.
        if let Ok(permit) = rx.try_recv() {
            self.phase = ActorPhase::WaitingPermit(WaitingPermitState {
                admitted: true,
                wait: None,
            });
            let _ = tx.send(Msg::Permit(permit));
            return;
        }
        let wait = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        self.phase = ActorPhase::WaitingPermit(WaitingPermitState {
            admitted: false,
            wait: Some(PermitWaitGuard(wait.abort_handle())),
        });
        self.withdraw_starts();
    }

    pub(super) async fn on_permit(&mut self, permit: RunPermit) {
        if !matches!(self.phase, ActorPhase::WaitingPermit(_)) {
            return;
        }
        let ActorPhase::WaitingPermit(waiting) =
            std::mem::replace(&mut self.phase, ActorPhase::Idle)
        else {
            unreachable!("matched WaitingPermit");
        };
        let admitted = waiting.admitted;
        // A newer wait may be outstanding (stop, then a new input, while this permit was on its
        // way): dropping `waiting` aborts the wait task, and sched withdraws any stale request.
        if waiting.wait.is_some() {
            drop(waiting);
            self.host.inner.sched.withdraw(&self.id);
        }
        // A start in flight never crosses the fence.
        if (self.queue.held && self.queue.start_only.is_none())
            || self.is_fenced()
            || self.resend_blocked()
            || self.batch_from(&self.pending()).is_empty()
        {
            // A queued start's pick that cannot start now (its input left the queue while it
            // waited, the fence, a resend hold) does not happen: the thread is stopped again.
            self.queue.start_only = None;
            return;
        }
        // Internal wakes and replayed inputs can reach the scheduler without a fresh send. Watch
        // for finished terminals before checking, so a TUI that exits right after is not missed.
        let released = self
            .tui
            .check_needed
            .then(|| self.host.inner.terminals.watch_finished());
        if let Err(refusal) = self.check_tui_free().await {
            // The session's terminal UI holds the thread: the start waits, its inputs queue.
            self.withdraw_starts();
            if let Some(released) = released {
                tracing::info!(thread = %self.id, reason = %refusal.message, queued = self.pending().len(), "queued work waits for the session's terminal UI");
                self.arm_tui_wait(released);
            }
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        // The run holds its folder shared until it ends (lane E, claim ordering of the worktree
        // removal): a cleanup removing it holds it exclusively, and then the start waits, with
        // its inputs queued, and tries again shortly.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        let workspace_hold = match crate::worktree::lease::try_share(std::path::Path::new(
            &engine.cwd,
        )) {
            Ok(hold) => hold,
            Err(reason) => {
                self.withdraw_starts();
                tracing::info!(thread = %self.id, reason, "the start waits: its worktree is being cleaned up");
                self.queue.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                self.arm_tick();
                return;
            }
        };
        // A bot whose profile or notes changed since its session was briefed starts a fresh
        // engine session (v1 channelBotSessionRotation.ts). A pending provider handoff also
        // always starts a fresh engine session on the target provider (v1 ProviderHandoffPending.ts
        // + ProviderTurnStartService.ts:939-952: retries after Declined/Unknown/crash never reuse
        // an ambiguous native session).
        let rotate = crate::bot::rotation_due(&self.host, &card, card.engine_ref.as_ref());
        let pending_handoff_fresh = card.handoff_pending.is_some();
        if (rotate.is_some() || pending_handoff_fresh) && self.session.live.is_some() {
            let reason = match rotate {
                Some(why) => format!("bot session rotation: {why}"),
                None => "pending provider handoff requires a fresh session".to_owned(),
            };
            self.stop_session(&reason).await;
            if self.is_fenced() {
                return;
            }
        }
        if let Some(session) = &self.session.live {
            if session.session.is_exited() {
                tracing::info!(
                    thread = %self.id,
                    "the engine session ended: starting a fresh engine session before the next turn"
                );
                self.stop_session("the engine session ended").await;
                if self.is_fenced() || self.batch_from(&self.pending()).is_empty() {
                    self.queue.start_only = None;
                    return;
                }
            } else if !self.stale_session_restartable() {
                self.begin_run(permit, workspace_hold, None).await;
                return;
            } else {
                // PRD providers P9: the reused session runs a program that changed since it started
                // (the terminal's program was updated or replaced). Stop it as the idle stop does
                // and start a new process below (resume, new process_generation, current provider
                // settings) before this turn; the permit stays held.
                tracing::info!(thread = %self.id, "the provider program changed: restarting the engine session before the next turn");
                self.stop_session("the provider program changed").await;
                if self.is_fenced() {
                    return;
                }
            }
        }
        // Nothing starts once the host is shutting down; an admitted start is tracked by the
        // host until it is registered or its engine is shut down.
        let Some(start) = self.host.admit_start() else {
            return;
        };
        self.session.pgen += 1;
        let pgen = self.session.pgen;
        let spec = SessionSpec {
            thread_id: self.id.clone(),
            engine: crate::worktree::wiring::engine_in_workspace(&card),
            resume: if rotate.is_some() || pending_handoff_fresh {
                None
            } else {
                card.engine_ref.clone()
            },
            mcp: McpEndpoint {
                url: self.host.inner.mcp_url.get().cloned().unwrap_or_default(),
                bearer_token: String::new(),
            },
            host_generation: self.host.inner.opts.host_generation,
            process_generation: pgen,
            // Composed once the provider instance and driver are resolved below so `<runtime_info>`,
            // capability-gated built-in skills, and `SessionSkills` reflect the real session.
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: Some(native_subagent_limit(
                &card.kind,
                self.host.inner.opts.max_children,
            )),
            skills: crate::engine::SessionSkills::default(),
        };
        // The process start waits for a start slot when every one is in use: then the input
        // is waiting, not starting.
        let held_slot = self.host.inner.sched.try_start_slot();
        let start_admitted = admitted && held_slot.is_some();
        self.phase = ActorPhase::StartingProcess(StartingProcessState {
            permit,
            workspace_hold,
            admitted: start_admitted,
            pgen,
        });
        if held_slot.is_none() {
            self.withdraw_starts();
        }
        self.session.pending_starts += 1;
        let host = self.host.clone();
        let tx = self.tx.clone();
        let instance = card.engine.provider_instance_id.to_string();
        let task = tokio::spawn(async move {
            let _slot = match held_slot {
                Some(slot) => slot,
                None => host.inner.sched.start_slot().await,
            };
            if host.is_shutting_down() {
                // Waited for a slot past the fence: the engine is never launched.
                host.settle_start(start);
                let _ = tx.send(Msg::Started {
                    usage_epoch: 0,
                    pgen,
                    start,
                    result: Err("the host is shutting down".to_owned()),
                    approval_guards: Vec::new(),
                });
                return;
            }
            // Read before the settings: a write in between makes this session's rate limits stale
            // (dropped), never the other way round.
            let usage_epoch = host.inner.providers.usage_epoch(&instance);
            let mut approval_guards: Vec<
                crate::secrets::approval_values::ApprovalValueRegistration,
            > = Vec::new();
            // The thread's provider instance picks the driver (the factory registry).
            let result = match host.inner.providers.factory_for_start(&instance) {
                Ok((factory, target, driver)) => {
                    let mut spec = spec;
                    let has_goat_tools = !spec.mcp.url.is_empty();
                    let screen_capable =
                        screen_capable_driver(&driver) || factory.screen_approval_identity();
                    spec.mcp.bearer_token = host.issue_token(&spec.thread_id, pgen, screen_capable);
                    spec.instance = Some(target);
                    let settings = host.inner.settings.get();
                    let browser_available = has_goat_tools
                        && screen_capable
                        && host.inner.screen_relay.serves()
                        && host.inner.screen_relay.is_attached();
                    let computer_use_available =
                        has_goat_tools && screen_capable && host.inner.opts.app_engine.is_some();
                    let skill_caps = crate::skills::builtin::BuiltInSkillCapabilities {
                        screen_capable: has_goat_tools && screen_capable,
                        browser_available,
                        computer_use_available,
                    };
                    let data_dir = host.inner.opts.data_dir.clone();
                    let home_dir = host.inner.opts.skills_home_dir.clone();
                    let cwd_path = (!spec.engine.cwd.is_empty())
                        .then(|| std::path::PathBuf::from(&spec.engine.cwd));
                    let disabled_built_in = settings.disabled_built_in_skills.clone();
                    let active_source = crate::skills::skill_source_for_driver(&driver);
                    let session_skills = tokio::task::spawn_blocking(move || {
                        let extra_dirs = crate::skills::discover_skill_roots_for_driver(
                            &data_dir,
                            cwd_path.as_deref(),
                            home_dir.as_deref(),
                            active_source,
                            true,
                        )
                        .into_iter()
                        .map(|r| r.path)
                        .collect();
                        crate::skills::builtin::build_session_skills(
                            &data_dir,
                            &skill_caps,
                            &disabled_built_in,
                            extra_dirs,
                            crate::mcp::listed,
                        )
                    })
                    .await
                    .unwrap_or_default();
                    let memory_block = match host.inner.store.card(&spec.thread_id) {
                        Some(card) => {
                            let memory_ceiling = host.inner.memory.thread_ceiling(&spec.thread_id);
                            crate::memory::context::session_memory_block(
                                &host.inner.memory,
                                settings.memory_enabled,
                                &card.kind,
                                memory_ceiling,
                            )
                            .await
                        }
                        // Fail closed when the thread card is missing.
                        None => None,
                    };
                    let provider_code_mode = host
                        .inner
                        .providers
                        .instance(&instance)
                        .map(|i| crate::providers::settings::code_mode_of(&i.config))
                        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
                    let code_mode_listed = has_goat_tools
                        && provider_code_mode != goat2_contracts::ProviderCodeMode::Off
                        && host.inner.sandbox_probe.gate_reason().is_none()
                        && crate::mcp::code_mode::static_native_code_mode(&driver) == Some(false);
                    let instr_ctx = crate::core::instructions::SessionInstructionsContext {
                        has_goat_tools,
                        harness: crate::core::instructions::harness_label(&driver),
                        model: Some(spec.engine.model_selection.model.clone()),
                        model_name: None,
                        reasoning_effort: crate::core::instructions::extract_reasoning_effort(
                            spec.engine.model_selection.options.as_deref(),
                        ),
                        native_subagents: spec.native_subagent_limit != Some(0),
                        screen_code: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "screen-code"),
                        screen_code_skill_path: session_skills.screen_code_skill_path.clone(),
                        browser: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "browser"),
                        computer_use: session_skills
                            .built_in_skills
                            .iter()
                            .any(|s| s == "computer-use"),
                        code_mode_listed,
                        memory_block,
                    };
                    spec.instructions = Some(crate::engine::Instructions {
                        append_system_prompt: Some(
                            crate::core::instructions::compose_session_instructions(
                                &instr_ctx,
                                crate::mcp::listed,
                            ),
                        ),
                        first_message_preamble: None,
                    });
                    spec.skills = session_skills;
                    if let Ok(store) = &host.inner.mcp_servers {
                        let resolved = store
                            .resolve_for_driver_kind(
                                &driver,
                                &settings,
                                Some(host.inner.secret_reader.as_ref()),
                                &host.inner.approval_values,
                            )
                            .await;
                        for skipped in &resolved.skipped {
                            match skipped.reason {
                                crate::mcp_servers::SkipReason::Disabled => {}
                                crate::mcp_servers::SkipReason::UnsupportedTransport => {
                                    tracing::debug!(
                                        thread = %spec.thread_id,
                                        server = %skipped.name,
                                        reason = ?skipped.reason,
                                        "skipping external MCP server with unsupported transport"
                                    );
                                }
                                _ => {
                                    tracing::warn!(
                                        thread = %spec.thread_id,
                                        server = %skipped.name,
                                        reason = ?skipped.reason,
                                        "skipping external MCP server for engine session"
                                    );
                                }
                            }
                        }
                        spec.external_mcp_servers = resolved.servers;
                        approval_guards = resolved.approval_guards;
                    }
                    if host.is_shutting_down() {
                        approval_guards.clear();
                        Err("the host is shutting down".to_owned())
                    } else {
                        let started = factory.start(spec).await.map_err(|e| start_failure(&e));
                        if started.is_err() {
                            approval_guards.clear();
                        }
                        started
                    }
                }
                Err(reason) => Err(format!("engine start failed: {reason}")),
            };
            if let Ok(handle) = &result
                && host.start_produced(start, handle.session.process_group_id())
            {
                // Shutdown began while it launched: stop it here, inside the shutdown budget
                // (past it, the host kills this group).
                if let Ok(handle) = result {
                    handle.session.shutdown().await;
                }
                drop(approval_guards);
                host.settle_start(start);
                let _ = tx.send(Msg::Started {
                    usage_epoch,
                    pgen,
                    start,
                    result: Err("the host is shutting down".to_owned()),
                    approval_guards: Vec::new(),
                });
                return;
            }
            let _ = tx.send(Msg::Started {
                usage_epoch,
                pgen,
                start,
                result,
                approval_guards,
            });
        });
        self.host.start_task(start, task.abort_handle());
    }

    pub(super) async fn on_started(
        &mut self,
        pgen: u64,
        start: u64,
        result: Result<EngineHandle, String>,
        usage_epoch: u64,
        approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    ) {
        // Every way out settles the start, after any engine shutdown below has finished.
        let _settle = SettleStart(self.host.clone(), start);
        if pgen != self.session.pgen
            || !matches!(&self.phase, ActorPhase::StartingProcess(s) if s.pgen == pgen)
        {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        }
        let ActorPhase::StartingProcess(StartingProcessState {
            permit,
            workspace_hold,
            ..
        }) = std::mem::replace(&mut self.phase, ActorPhase::Idle)
        else {
            unreachable!("matched StartingProcess");
        };
        match result {
            Ok(handle) => {
                // Durable: a brief whose turn never ran is sent again, also after a restart.
                if self
                    .host
                    .inner
                    .store
                    .card(&self.id)
                    .is_some_and(|c| crate::bot::brief_needed(&self.host, &c, &handle.engine_ref))
                {
                    self.session.brief_due = Some(handle.engine_ref.clone());
                }
                let session: Arc<dyn EngineSession> = Arc::from(handle.session);
                if !self
                    .host
                    .register_session(&self.id, start, pgen, session.clone())
                {
                    // The host is shutting down: this engine is not registered, it stops.
                    session.shutdown().await;
                    drop(workspace_hold);
                    drop(permit);
                    return;
                }
                self.host.engine_groups_changed();
                self.session.live = Some(Session {
                    pgen,
                    session,
                    driver: handle.engine_ref.driver.clone(),
                    usage_epoch,
                    _secret_guards: approval_guards,
                });
                let mut events = handle.events;
                let tx = self.tx.clone();
                let (host, thread) = (self.host.clone(), self.id.clone());
                tokio::spawn(async move {
                    let mut exited = false;
                    while let Some(event) = events.recv().await {
                        exited |= matches!(event, EngineEvent::Exited { .. });
                        if let EngineEvent::TurnStarted { run_id, turn } = &event {
                            host.bind_start_gate(&thread, pgen, run_id, &turn.id);
                        }
                        if tx.send(Msg::Engine { pgen, event }).is_err() {
                            return;
                        }
                    }
                    if !exited {
                        let _ = tx.send(Msg::Engine {
                            pgen,
                            event: EngineEvent::Exited {
                                reason: "engine event stream closed".to_owned(),
                            },
                        });
                    }
                });
                self.begin_run(permit, workspace_hold, Some(handle.engine_ref))
                    .await;
            }
            Err(reason) => {
                drop(workspace_hold);
                self.host.revoke_tokens(&self.id);
                self.fail_before_send(permit, &reason).await;
            }
        }
    }

    /// The engine never got the inputs: record a failed run whose inputs wait behind a resend
    /// request (resend or drop), visible and kept across a restart, so they are not retried in a
    /// loop. Resend is safe: nothing reached the engine.
    pub(super) async fn fail_before_send(&mut self, permit: RunPermit, reason: &str) {
        let batch = self.batch_from(&self.pending());
        let selected = self.queue.start_only.take().is_some();
        // Nothing left to run (the person cancelled the inputs while the engine was starting):
        // no run is written, as in begin_run. A resend request would have nothing to hold.
        if batch.is_empty() {
            drop(permit);
            return;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        // Held behind a resend request the person answers: no guard line for them.
        crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
        // Clear any live running items so no pending handoff card ever dangles, while preserving
        // `fold.pending_handoff` so Resend (or a follow-up switch) still delivers the conversation
        // context on a fresh session (GOAT 1 ProviderHandoffPending.ts:17-27).
        self.host.running_items_clear(&self.id);
        let written = self.append(vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids,
                generation: self.host.inner.opts.host_generation,
                engine_ref: None,
            }),
            start_failed_hold(&run_id),
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                token_usage: None,
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                reason: Some(reason.to_owned()),
            }),
        ]);
        if selected
            && written.is_some()
            && let Some(reply) = self.queue.start_reply.take()
        {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        drop(permit);
        self.host.runtime_update(&self.id, |rt| {
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
        });
        self.settle_after_run_ended(&run_id, &RunOutcome::Failed, &RunSteers::default());
        self.settle.last_run_end = Some((run_id.clone(), RunOutcome::Failed, RunSteers::default()));
        self.after_run(Some(run_id), ChildResultStatus::Failed, Some(reason))
            .await;
    }
}
