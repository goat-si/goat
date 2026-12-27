//! Actor methods: Scheduler permits: the checked permit path that opens or resumes a session.

use super::*;

/// Why a session is retired before a turn when an interrupt sent to it out of band was never
/// answered within the stop grace and it holds no work ([Actor::session_holds_work]).
const STALE_INTERRUPT_RESTART: &str =
    "an interrupt sent to the engine was never answered: starting a fresh engine session";

impl Actor {
    #[inline(never)]
    pub(super) fn on_permit(&mut self, permit: RunPermit) -> BoxFuture<'_, ()> {
        Box::pin(self.on_permit_inner(permit))
    }

    pub(super) async fn on_permit_inner(&mut self, permit: RunPermit) {
        // A newer wait may be outstanding (stop, then a new input, while this permit was on its
        // way): this permit starts the run, so that request is withdrawn.
        if let Some(wait) = self.permit_wait.take() {
            wait.abort();
            self.host.inner.sched.withdraw(&self.id);
        }
        if !matches!(self.phase, Phase::WaitingPermit) {
            return;
        }
        if self.host.disk_preflight_enabled() {
            let Some(card) = self.host.inner.store.card(&self.id) else {
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(
                    Reason::ThreadNotFound,
                    format!("thread {} not found", self.id),
                );
                return;
            };
            let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
            let inputs = self
                .batch_from(&self.pending())
                .iter()
                .map(|input| input.input_id.clone())
                .collect();
            let generation = self.permit_generation;
            let host = self.host.clone();
            let tx = self.tx.clone();
            let task = tokio::spawn(async move {
                let fresh = host.check_start_disk(std::path::Path::new(&cwd)).await;
                let _ = tx.send(Msg::DiskPermit {
                    generation,
                    permit,
                    inputs,
                    cwd,
                    fresh,
                });
            });
            self.permit_wait = Some(task.abort_handle());
            return;
        }
        self.on_checked_permit(permit).await;
    }

    /// A start that cannot happen: the goal request it was for is refused, or its inputs fail unsent.
    async fn refuse_start(
        &mut self,
        permit: RunPermit,
        code: Reason,
        reason: &str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) {
        if self.pending_goal_control.is_none() {
            let failed = self.fail_before_send_with(permit, reason, unavailable);
            return failed.await;
        }
        drop(permit);
        self.phase = Phase::Idle;
        self.fail_pending_goal_control(code, reason);
        self.maybe_start();
    }

    #[inline(never)]
    pub(super) fn on_checked_permit(&mut self, permit: RunPermit) -> BoxFuture<'_, ()> {
        Box::pin(self.on_checked_permit_inner(permit))
    }

    pub(super) async fn on_checked_permit_inner(&mut self, permit: RunPermit) {
        let for_goal = self.pending_goal_control.is_some();
        // A start in flight never crosses the fence.
        if (!for_goal
            && ((self.held && self.start_only.is_none())
                || self.resend_blocked()
                || self.batch_from(&self.pending()).is_empty()))
            || (for_goal && self.archived())
            || self.is_fenced()
            || self.host.purge_fences(&self.id)
        {
            // A queued start's pick that cannot start now (its input left the queue while it
            // waited, the fence, a resend hold) does not happen: the thread is stopped again.
            self.start_only = None;
            self.phase = Phase::Idle;
            self.fail_pending_goal_control(
                Reason::NotAllowed,
                "goal control cannot start right now",
            );
            return;
        }
        // Internal wakes and replayed inputs can reach the scheduler without a fresh send. Watch
        // for finished terminals before checking, so a TUI that exits right after is not missed.
        let released = self
            .tui_check_needed
            .then(|| self.host.inner.files.terminals().watch_finished());
        if let Err(refusal) = self.check_tui_free().await {
            self.phase = Phase::Idle;
            if for_goal {
                self.fail_pending_goal_control(refusal.code, refusal.message);
                return;
            }
            // The session's terminal UI holds the thread: the start waits, its inputs queue.
            self.withdraw_starts();
            if let Some(released) = released {
                tracing::info!(thread = %self.id, reason = %refusal.message, queued = self.pending().len(), "queued work waits for the session's terminal UI");
                self.arm_tui_wait(released);
            }
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            self.phase = Phase::Idle;
            self.fail_pending_goal_control(
                Reason::ThreadNotFound,
                format!("thread {} not found", self.id),
            );
            return;
        };
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            self.refuse_start(permit, Reason::NotAvailable, &reason, None)
                .await;
            return;
        }
        // The worktree could not be restored: the start fails here, the engine never starts
        // (GOAT 1 prepareTurnWorkspace.ts:78-83 returns Failed on a restore error). Whatever is
        // at that path now (a folder with other files, a symlink) is never worked in, and the
        // person's Retry or drop says why ([Actor::fail_before_send]).
        if self.restore_failure.is_some() {
            self.refuse_start(permit, Reason::Internal, "the engine was not started", None)
                .await;
            return;
        }
        // v1 channelSessionProfileFence.ts:37-48: a bot whose tools are narrower than all does
        // not run, on its own thread or a worker's (crate::bot::tools).
        if let Some(reason) = crate::bot::tools::refusal(&self.host, &card) {
            self.refuse_start(permit, Reason::NotAllowed, &reason, None)
                .await;
            return;
        }
        // Bot model policy: a reply whose model cannot run fails before an engine starts for it
        // (begin_run checks again right before the send).
        if let Err((reason, unavailable)) = self.turn_model(&card).await {
            self.refuse_start(permit, Reason::NotAvailable, &reason, unavailable)
                .await;
            return;
        }
        // The run holds its folder shared until it ends (lane E, claim ordering of the worktree
        // removal): a cleanup removing it holds it exclusively, and then the start waits, with
        // its inputs queued, and tries again shortly.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        // A bot whose memory reset is in progress starts no engine: a session started now is shut
        // down when it comes up (started.rs), and retrying at once spawned provider sessions in a
        // loop. The start waits, its inputs queued, and tries again shortly.
        if let Some(bot) = resolve_owning_bot(&self.host, &card)
            && goat2_host_ports::core::bot_reset_fence::is_in_progress(
                &self.host.options().data_dir,
                bot.bot_id.as_str(),
            )
        {
            drop(permit);
            self.phase = Phase::Idle;
            if for_goal {
                self.fail_pending_goal_control(
                    Reason::NotAllowed,
                    "the bot's memory is being reset; try again in a moment",
                );
                if !self.pending().is_empty() {
                    self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                    self.arm_tick();
                }
                return;
            }
            self.withdraw_starts();
            tracing::info!(thread = %self.id, bot = %bot.bot_id, "the start waits: the bot's memory reset is in progress");
            self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
            self.arm_tick();
            return;
        }
        match crate::worktree::lease::try_share(std::path::Path::new(&engine.cwd)) {
            Ok(hold) => self.workspace_hold = Some(hold),
            Err(reason) => {
                drop(permit);
                self.phase = Phase::Idle;
                if for_goal {
                    self.fail_pending_goal_control(Reason::NotAllowed, reason);
                    if !self.pending().is_empty() {
                        self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                        self.arm_tick();
                    }
                    return;
                }
                self.withdraw_starts();
                tracing::info!(thread = %self.id, reason, "the start waits: its worktree is being cleaned up");
                self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                self.arm_tick();
                return;
            }
        }
        // A bot whose profile or notes changed since its session was briefed starts a fresh
        // engine session (v1 channelBotSessionRotation.ts). A pending provider handoff also
        // always starts a fresh engine session on the target provider (v1 ProviderHandoffPending.ts
        // + ProviderTurnStartService.ts:939-952: retries after Declined/Unknown/crash never reuse
        // an ambiguous native session).
        let rotate = crate::bot::rotation_due(&self.host, &card, card.engine_ref.as_ref());
        let pending_handoff_fresh = card.handoff_pending.is_some();
        let desired_cwd = engine.cwd.clone();
        let session_cwd_changed = self.session.as_ref().is_some_and(|s| s.cwd != desired_cwd);
        // Claude registers external MCP servers once when its process starts. Any successful MCP
        // server write after that makes the live process's snapshot unsafe to reuse, even if the
        // server was only edited and never invoked again.
        let mcp_servers_snapshot_changed = self.session.as_ref().is_some_and(|s| {
            !mcp_server_snapshot_is_current(
                &self.host,
                s.mcp_servers_epoch,
                s.mcp_servers_fingerprint,
            )
        });
        // A continuation is the remainder of the turn this process already holds. Restarting
        // here would cancel it; let it finish on the existing process, then restart before the
        // next fresh prompt. A non-resumable session cannot be replaced without losing its
        // conversation, so it keeps the pre-existing behavior rather than breaking follow-ups.
        let next_batch = self.batch_after_continuation_rule(&self.pending());
        let next_input_is_continuation = matches!(
            next_batch.as_slice(),
            [only] if self
                .continuations
                .iter()
                .any(|(id, _)| *id == only.input_id)
        );
        let mcp_servers_changed = mcp_servers_snapshot_changed
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.session.is_resumable())
            && !next_input_is_continuation;
        // P0-01.8 (v1 #3973; coordinator decision 2026-12-04): the live session carries frozen
        // memory that was turned off (or whose ceiling changed) since it started: a fresh session
        // without it, resuming the same conversation, takes this turn.
        let memory_withdrawn = self.session_memory_withdrawn();
        let bot_memory_ref_invalidated = card.engine_ref.as_ref().is_some_and(|r| {
            resolve_owning_bot(&self.host, &card).is_some_and(|bot| {
                goat2_host_ports::core::bot_reset_fence::invalidates_ref(
                    &self.host.options().data_dir,
                    bot.bot_id.as_str(),
                    &r.id,
                )
            })
        });
        let memory_forced_withdrawn = self.memory_reset_pending
            || bot_memory_ref_invalidated
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.memory_forced_withdrawn);
        if !for_goal
            && next_batch
                .iter()
                .any(|q| goat2_host_ports::core::persistence::is_resume(&q.input_id))
            && (rotate.is_some()
                || pending_handoff_fresh
                || memory_forced_withdrawn
                || !self.valid_resume_batch(&card, &next_batch, card.engine_ref.as_ref()))
        {
            self.fail_before_send(permit, "The paused session is no longer available.")
                .await;
            return;
        }
        self.memory_reset_pending = false;
        // An interrupt sent out of band for a stopped start of this session names no turn, and the
        // engine applies it to whatever it dispatches when it lands: no turn goes to this session
        // while one is outstanding. The turn gives its permit back and waits queued, the actor
        // free meanwhile, until the interrupt settles or the stop grace ends. Past the grace a
        // session that holds no work is retired without waiting on its engine, and the turn
        // starts on a fresh one that interrupt cannot reach; one that holds work keeps it (as the
        // ordinary stale-program restart does) and the turn waits on.
        let mut stale_interrupt = false;
        if let Some(pgen) = self.session.as_ref().map(|s| s.pgen) {
            let grace = self.host.inner.opts.stop_unresponsive_after;
            match self.host.start_interrupts_state(&self.id, pgen, grace) {
                crate::core::StartInterrupts::Clear => {}
                crate::core::StartInterrupts::Overdue { .. } if !self.session_holds_work() => {
                    stale_interrupt = true;
                }
                crate::core::StartInterrupts::Waiting { fence, recheck_at }
                | crate::core::StartInterrupts::Overdue { fence, recheck_at } => {
                    drop(permit);
                    self.phase = Phase::Idle;
                    self.workspace_hold = None;
                    if for_goal {
                        self.fail_pending_goal_control(
                            Reason::NotAvailable,
                            "the engine has not answered an earlier interrupt yet",
                        );
                        if !self.pending().is_empty() {
                            self.host.arm_start_interrupts_waiter(
                                &self.id,
                                pgen,
                                fence,
                                recheck_at,
                                self.tx.downgrade(),
                            );
                        }
                        return;
                    }
                    self.withdraw_starts();
                    self.host.arm_start_interrupts_waiter(
                        &self.id,
                        pgen,
                        fence,
                        recheck_at,
                        self.tx.downgrade(),
                    );
                    return;
                }
            }
        }
        let runtime = self.host.runtime_of(&self.id).unwrap_or_default();
        let fence_changed = self.session.is_some()
            && self
                .host
                .is_fence_outdated(
                    &self.id,
                    runtime.vault_fence.as_deref(),
                    &engine.runtime_mode,
                )
                .await;
        let mode_changed = !next_input_is_continuation && self.modes_outdated();
        if (rotate.is_some()
            || pending_handoff_fresh
            || fence_changed
            || mode_changed
            || session_cwd_changed
            || memory_withdrawn
            || memory_forced_withdrawn
            || mcp_servers_changed
            || stale_interrupt)
            && self.session.is_some()
        {
            let reason = match rotate {
                Some(why) => format!("bot session rotation: {why}"),
                None if pending_handoff_fresh => {
                    "pending provider handoff requires a fresh session".to_owned()
                }
                None if memory_withdrawn || memory_forced_withdrawn => {
                    MEMORY_WITHDRAWN_RESTART.to_owned()
                }
                None if mcp_servers_changed => "MCP server settings changed".to_owned(),
                None if fence_changed => "the Vault fence changed".to_owned(),
                None if mode_changed => "the access mode changed".to_owned(),
                None if stale_interrupt => STALE_INTERRUPT_RESTART.to_owned(),
                None => "workspace changed".to_owned(),
            };
            if stale_interrupt {
                self.retire_unresponsive_session(&reason);
            } else {
                self.stop_session(&reason).await;
            }
        }
        if self.session.is_some()
            && self
                .host
                .inner
                .providers
                .check_model_provider_allowed(card.engine.provider_instance_id.as_str())
                .is_err()
        {
            self.stop_session("model provider disallowed by host policy")
                .await;
        }
        if let Some(session) = &self.session {
            let pending_ref = (card.engine_ref.as_ref() != Some(&session.engine_ref))
                .then(|| session.engine_ref.clone());
            if session.session.is_exited() {
                tracing::info!(
                    thread = %self.id,
                    "the engine session ended: starting a fresh engine session before the next turn"
                );
                self.stop_session("the engine session ended").await;
                if !for_goal && self.batch_from(&self.pending()).is_empty() {
                    self.start_only = None;
                    self.phase = Phase::Idle;
                    return;
                }
            } else if !self.stale_session_restartable() {
                if let Some(pending) = self.pending_goal_control.take() {
                    self.finish_goal_control(
                        pending.action,
                        Some(permit),
                        pending_ref,
                        pending.reply,
                    )
                    .await;
                    return;
                }
                Box::pin(self.begin_run(permit, pending_ref)).await;
                return;
            } else {
                // PRD providers P9: the reused session runs a program that changed since it started
                // (the terminal's program was updated or replaced). Stop it as the idle stop does
                // and start a new process below (resume, new process_generation, current provider
                // settings) before this turn; the permit stays held.
                tracing::info!(thread = %self.id, "the provider program changed: restarting the engine session before the next turn");
                self.stop_session("the provider program changed").await;
            }
        }
        // Nothing starts once the host is shutting down; an admitted start is tracked by the
        // host until it is registered or its engine is shut down.
        let Some(start) = self.host.admit_start() else {
            self.phase = Phase::Idle;
            self.workspace_hold = None;
            self.fail_pending_goal_control(Reason::NotAvailable, "the host is shutting down");
            return;
        };
        self.pgen += 1;
        let pgen = self.pgen;
        let new_user_thread = card.kind == goat2_contracts::ThreadKind::User
            && card.engine_ref.is_none()
            && card.forked_from.is_none()
            && !pending_handoff_fresh;
        let spec_cwd = engine.cwd.clone();
        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: self.id.clone(),
            engine,
            resume: if rotate.is_some() || pending_handoff_fresh || memory_forced_withdrawn {
                None
            } else {
                card.engine_ref.clone()
            },
            mcp: McpEndpoint {
                url: self.host.inner.mcp.agent_mcp_url().to_owned(),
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
            prompt_suggestions: self.host.inner.settings.get().prompt_suggestions,
            vault_fence: None,
            skills: crate::engine::SessionSkills::default(),
        };
        self.phase = Phase::Starting(permit);
        // The process start waits for a start slot when every one is in use: then the input
        // is waiting, not starting.
        let held_slot = self.host.inner.sched.try_start_slot();
        let waited_for_slot = held_slot.is_none();
        let slot_inputs: Vec<_> = self
            .batch_from(&self.pending())
            .iter()
            .map(|input| input.input_id.clone())
            .collect();
        if held_slot.is_none() {
            self.start_admitted = false;
            self.withdraw_starts();
        }
        self.pending_starts += 1;
        let host = self.host.clone();
        let tx = self.tx.clone();
        let instance = card.engine.provider_instance_id.to_string();
        let plan = self.host.supplied_card_in_plan_mode(&card);
        let modes = Some((card.engine.runtime_mode, plan));
        let task = tokio::spawn(async move {
            let _slot = match held_slot {
                Some(slot) => slot,
                None => host.inner.sched.start_slot().await,
            };
            let slot_valid = if waited_for_slot && host.disk_preflight_enabled() {
                let fresh = host.check_start_disk(std::path::Path::new(&spec_cwd)).await;
                let (reply, rx) = tokio::sync::oneshot::channel();
                tx.send(Msg::DiskStartSlot {
                    pgen,
                    inputs: slot_inputs,
                    cwd: spec_cwd.clone(),
                    fresh,
                    reply,
                })
                .is_ok()
                    && rx.await.unwrap_or(false)
            } else {
                true
            };
            if host.is_shutting_down() || !slot_valid {
                // Waited for a slot past the fence: the engine is never launched.
                host.settle_start(start);
                let _ = tx.send(Msg::Started {
                    usage_epoch: 0,
                    pgen,
                    start,
                    cwd: spec_cwd,
                    result: Err("the host is shutting down".to_owned()),
                    capabilities: StartedSessionCapabilities {
                        provider_instance_id: instance,
                        ..Default::default()
                    },
                    approval_guards: Vec::new(),
                    frozen_l1: None,
                    resumed_memory_state: None,
                    memory_policy: None,
                    memory_free_instructions: None,
                });
                return;
            }
            // Read before the settings: a write in between makes this session's rate limits stale
            // (dropped), never the other way round.
            let usage_epoch = host.inner.providers.usage_epoch(&instance);
            let provider_catalog_epoch = host.inner.providers.workspace_epoch(&instance);
            let mut approval_guards: Vec<
                crate::secrets::approval_values::ApprovalValueRegistration,
            > = Vec::new();
            let mut frozen_l1: Option<crate::memory::context::FrozenL1Context> = None;
            let mut resumed_memory_state: Option<
                crate::memory::context::PersistedSessionMemoryState,
            > = None;
            let mut memory_policy: Option<MemoryPolicy> = None;
            let mut memory_free_instructions: Option<crate::engine::Instructions> = None;
            // Capture before reading/resolving the settings snapshot. A write after this
            // point makes the captured epoch stale, so the session is not reused or admitted.
            let mcp_servers_epoch = host
                .inner
                .mcp
                .mcp_servers()
                .as_ref()
                .ok()
                .map(|store| store.mutation_epoch());
            let mut started_caps = StartedSessionCapabilities {
                transfer_fingerprint: host.transfer_fingerprint(&instance),
                provider_instance_id: instance.clone(),
                mcp_servers_epoch,
                modes,
                ..Default::default()
            };
            // The thread's provider instance picks the driver (the factory registry).
            let fenced = host.inner.store.card(&spec.thread_id);
            let result = match host.inner.providers.start_factory(&instance, fenced) {
                Ok((_, _, driver))
                    if spec
                        .engine
                        .additional_workspace_roots
                        .as_ref()
                        .is_some_and(|roots| !roots.is_empty())
                        && !crate::core::commands::takes_additional_workspace_roots(&driver) =>
                {
                    Err(crate::core::commands::ADDITIONAL_FOLDERS_UNSUPPORTED.to_owned())
                }
                Ok((factory, mut target, driver)) => {
                    let mut spec = spec;
                    spec.provider_catalog_epoch = provider_catalog_epoch;
                    let has_goat_tools = !spec.mcp.url.is_empty();
                    // Runs beside the skill and memory work below. A session started in Plan mode is
                    // told too: its instructions stay when it leaves Plan, and a call before that
                    // is refused with the reason.
                    let image_tools = host
                        .inner
                        .opts
                        .image_tools
                        .clone()
                        .filter(|_| has_goat_tools)
                        .map(|ready| {
                            let assets = host.inner.files.assets().clone();
                            let data_dir = host.inner.opts.data_dir.clone();
                            tokio::spawn(async move { ready(assets, data_dir).await })
                        });
                    let screen_capable = factory.screen_approval_identity();
                    spec.mcp.bearer_token = host.issue_token(&spec.thread_id, pgen, screen_capable);
                    let card_workspace = host
                        .inner
                        .store
                        .card(&spec.thread_id)
                        .and_then(|card| card.workspace);
                    let configured = host.inner.opts.skills_home_dir.clone();
                    let scratch_home = configured.or_else(goat2_engine_api::home::home_dir);
                    inject_engine_workspace_env(
                        &mut target,
                        card_workspace.as_ref(),
                        &spec.engine.cwd,
                        scratch_home.as_deref(),
                        &host.inner.opts.data_dir,
                    );
                    spec.instance = Some(target);
                    let fence_refusal = match host.fence_session(&mut spec, &factory).await {
                        Ok(fence) => {
                            started_caps.vault_fence = fence;
                            None
                        }
                        Err(reason) => Some(reason),
                    };
                    let settings = host.inner.settings.get();
                    started_caps.mcp_servers_fingerprint =
                        Some(mcp_server_settings_fingerprint(&settings));
                    let browser_available = browser_skill_available(
                        has_goat_tools && screen_capable,
                        host.inner.screen.tab_port().tabs_ready(),
                        &settings,
                    );
                    let computer_use_available = has_goat_tools
                        && screen_capable
                        && host.inner.opts.app_engine.is_some()
                        && settings.computer_use_enabled;
                    let provider_code_mode = host
                        .inner
                        .providers
                        .instance(&instance)
                        .map(|i| crate::providers::settings::code_mode_of(&i.config))
                        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
                    let code_mode_listed = has_goat_tools
                        && provider_code_mode != goat2_contracts::ProviderCodeMode::Off
                        && host.inner.screen.sandbox_probe().gate_reason().is_none()
                        && crate::mcp::code_mode::static_native_code_mode(&driver) == Some(false)
                        // The code-mode built-in skill turned off in Settings keeps the
                        // <code_mode> block and the code-mode skill out of the session.
                        && !settings
                            .disabled_built_in_skills
                            .iter()
                            .any(|s| s == "code-mode");
                    let skill_caps = crate::skills::builtin::BuiltInSkillCapabilities {
                        screen_capable: has_goat_tools && screen_capable,
                        browser_available,
                        computer_use_available,
                        code_mode_available: code_mode_listed,
                        artifacts_available: has_goat_tools && host.artifact_store().is_some(),
                    };
                    let data_dir = host.inner.opts.data_dir.clone();
                    let home_dir = host.inner.opts.skills_home_dir.clone();
                    let cwd_path = (!spec.engine.cwd.is_empty())
                        .then(|| std::path::PathBuf::from(&spec.engine.cwd));
                    let folder = cwd_path.clone().unwrap_or_default();
                    let disabled_built_in = settings.disabled_built_in_skills.clone();
                    let active_source = crate::skills::skill_source_for_driver(&driver);
                    let capability_fence = host.inner.secrets.memory().send_fence_read().await;
                    let policy_generation = host
                        .inner
                        .secrets
                        .memory()
                        .policy_generation_for(&spec.thread_id);
                    let session_caps = crate::bot::capabilities::effective_thread_capabilities(
                        &host,
                        &spec.thread_id,
                    );
                    started_caps.policy = Some((policy_generation, session_caps));
                    started_caps.bot_reset_epoch =
                        host.inner.store.card(&spec.thread_id).and_then(|c| {
                            resolve_owning_bot(&host, &c).map(|bot| {
                                let epoch = goat2_host_ports::core::bot_reset_fence::current_epoch(
                                    &host.options().data_dir,
                                    bot.bot_id.as_str(),
                                );
                                (bot.bot_id.as_str().to_owned(), epoch)
                            })
                        });
                    drop(capability_fence);
                    let personal_skills = session_caps.personal_skills;
                    let session_skills = tokio::task::spawn_blocking(move || {
                        let extra_dirs = if personal_skills {
                            crate::skills::discover_skill_roots_for_driver(
                                &data_dir,
                                cwd_path.as_deref(),
                                home_dir.as_deref(),
                                active_source,
                                true,
                            )
                            .into_iter()
                            .map(|r| r.path)
                            .collect()
                        } else {
                            Vec::new()
                        };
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
                    // B-14: the bot's skill limits go with the session (the driver keeps the
                    // other skills off), and GOAT's own built-ins obey them too.
                    let mut session_skills = session_skills;
                    if let Some(card) = host.inner.store.card(&spec.thread_id) {
                        session_skills.skill_scope = crate::bot::tools::skill_scope(&host, &card);
                        session_skills.keep_to_scope();
                    }
                    // P0-01.8: the memory policy this session's memory is gathered under; checked
                    // again right before the engine starts.
                    let memory_generation = host
                        .inner
                        .secrets
                        .memory()
                        .policy_generation_for(&spec.thread_id);
                    let memory_ceiling_at_build =
                        host.inner.secrets.memory().thread_ceiling(&spec.thread_id);
                    let mut is_bot_thread = false;
                    let mut final_confirm = settings.final_confirm;
                    frozen_l1 = match host.inner.store.card(&spec.thread_id) {
                        Some(card) => {
                            is_bot_thread = card.kind == goat2_contracts::ThreadKind::Bot;
                            let memory_ceiling =
                                host.inner.secrets.memory().thread_ceiling(&spec.thread_id);
                            let bot_profile = resolve_owning_bot(&host, &card);
                            let personal_memory_allowed =
                                crate::bot::capabilities::personal_memory_access(
                                    &host,
                                    &spec.thread_id,
                                );
                            let briefed_bot_worker = card.kind
                                == goat2_contracts::ThreadKind::Worker
                                && ((!personal_memory_allowed && bot_profile.is_some())
                                    || card.parent.as_ref().is_some_and(|p| {
                                        crate::bot::registry::bot_of_thread(&host, &p.thread_id)
                                            .is_some()
                                    }));
                            if is_bot_thread || briefed_bot_worker {
                                final_confirm = false;
                            } else if let Some(bot) = bot_profile.as_ref() {
                                final_confirm = bot.final_confirm
                                    || crate::bot::capabilities::is_external_boundary(
                                        &host,
                                        &spec.thread_id,
                                    );
                            }
                            let exclude_shared_memory =
                                !crate::bot::capabilities::effective_thread_capabilities(
                                    &host,
                                    &spec.thread_id,
                                )
                                .personal_memory;
                            let no_personal = !crate::bot::capabilities::personal_memory_access(
                                &host,
                                &spec.thread_id,
                            );
                            let effective = memory_ceiling
                                .resolve(settings.memory_enabled && !no_personal, &card.kind);
                            // If resuming an existing provider conversation (`spec.resume`), reuse
                            // its persisted frozen L1 + dedup state so prompt cache & `l1_hash`
                            // stay immutable across idle stops and restarts (Invariant #6, §2 #4).
                            if effective != goat2_contracts::MemoryAccessCeiling::None
                                && let Some(resume_ref) = &spec.resume
                                && let Some(persisted) =
                                    crate::memory::context::load_resumed_session_memory_state(
                                        host.inner.secrets.memory(),
                                        &spec.thread_id,
                                        resume_ref,
                                        exclude_shared_memory,
                                        effective,
                                    )
                                    .await
                            {
                                let reused_l1 = persisted.frozen_l1.clone();
                                resumed_memory_state = Some(persisted);
                                reused_l1
                            } else {
                                let opts = crate::memory::context::SessionMemoryOptions {
                                    memory_enabled: settings.memory_enabled && !no_personal,
                                    thread_kind: card.kind.clone(),
                                    ceiling: memory_ceiling,
                                    bot_id: bot_profile
                                        .as_ref()
                                        .map(|b| b.bot_id.as_str().to_owned()),
                                    exclude_shared_memory,
                                    incognito: false,
                                    thread_id: Some(spec.thread_id.clone()),
                                };
                                crate::memory::context::build_frozen_session_l1(
                                    host.inner.secrets.memory(),
                                    &opts,
                                )
                                .await
                            }
                        }
                        // Fail closed when the thread card is missing.
                        None => None,
                    };
                    memory_policy = frozen_l1
                        .is_some()
                        .then_some((memory_generation, memory_ceiling_at_build));
                    let memory_block = frozen_l1.as_ref().map(|f| f.rendered.clone());
                    let has_skill =
                        |name: &str| session_skills.built_in_skills.iter().any(|s| s == name);
                    let mut instr_ctx = crate::core::instructions::SessionInstructionsContext {
                        has_goat_tools,
                        is_bot: is_bot_thread,
                        harness: crate::core::instructions::harness_label(&driver),
                        model: Some(spec.engine.model_selection.model.clone()),
                        model_name: None,
                        reasoning_effort: crate::core::instructions::extract_reasoning_effort(
                            spec.engine.model_selection.options.as_deref(),
                        ),
                        native_subagents: spec.native_subagent_limit != Some(0),
                        screen_code: has_skill("screen-code"),
                        screen_code_skill_path: session_skills.screen_code_skill_path.clone(),
                        browser: has_skill("browser"),
                        browser_skill_path: session_skills.browser_skill_path.clone(),
                        computer_use: has_skill("computer-use"),
                        computer_use_skill_path: session_skills.computer_use_skill_path.clone(),
                        phone_use: has_skill("phone-use")
                            && crate::core::actor::phone_device_access(&host, &spec.thread_id)
                                .await,
                        phone_use_skill_path: session_skills.phone_use_skill_path.clone(),
                        code_mode_listed,
                        code_mode_skill_path: session_skills.code_mode_skill_path.clone(),
                        channel_tools: goat2_host_channels::agent_rule::session_rule(
                            crate::channels::slack_runtime::runtime(&host)
                                .as_ref()
                                .map(|rt| rt.tools()),
                            host.bot_channels()
                                .as_deref()
                                .filter(|_| host.bot_channels_enabled()),
                            goat2_host_ports::core::slack_origin::resolve(
                                host.store().as_ref(),
                                &spec.thread_id,
                            )
                            .source(),
                        ),
                        artifacts: has_skill("artifacts"),
                        artifacts_skill_path: session_skills.artifacts_skill_path.clone(),
                        images: match image_tools {
                            Some(ready) => ready.await.unwrap_or_else(|error| {
                                tracing::warn!(thread = %spec.thread_id, %error, "image readiness check failed; the session gets no image rule");
                                None
                            }),
                            None => None,
                        },
                        memory_block,
                        worktree_block:
                            goat2_host_worktree::agent_rules::session_workspace_instructions(
                                host.inner.store.card(&spec.thread_id).as_ref(),
                                |id| host.inner.store.card(id),
                            )
                            .await,
                        final_confirm,
                    };
                    let screen_listed = has_goat_tools && crate::mcp::listed("screen.run");
                    let code_run_listed = has_goat_tools && crate::mcp::listed("code.run");
                    started_caps.has_goat_tools = has_goat_tools;
                    started_caps.screen_capable = screen_capable;
                    started_caps.initial_caps = crate::skills::builtin::SessionCapabilityMask {
                        screen_capable: screen_listed && instr_ctx.screen_code,
                        browser_capable: screen_listed && instr_ctx.browser,
                        computer_use_enabled: screen_listed && instr_ctx.computer_use,
                        phone_use_enabled: screen_listed && instr_ctx.phone_use,
                        code_mode_listed: code_run_listed
                            && session_skills
                                .built_in_skills
                                .iter()
                                .any(|s| s == "code-mode"),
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
                    // Only this admitted first input may warm its own process. No host-start,
                    // focus, resume or background refill. All final admission checks still run.
                    let factory = if new_user_thread
                        && !host.is_shutting_down()
                        && !host.new_run_pressure_held()
                        && host
                            .inner
                            .store
                            .card(&spec.thread_id)
                            .is_some_and(|current| {
                                current.engine.provider_instance_id
                                    == spec.engine.provider_instance_id
                                    && current.engine_ref.is_none()
                            }) {
                        factory.prewarm_new_thread(&spec).unwrap_or(factory)
                    } else {
                        factory
                    };
                    // User-configured MCP servers may carry stored credentials or reach an
                    // already-authenticated account. Do not resolve or attach them to a session
                    // whose capability ceiling excludes personal vaults.
                    if session_caps.personal_vaults
                        && let Ok(store) = host.inner.mcp.mcp_servers()
                    {
                        let resolved = host
                            .resolve_session_mcp_servers(store, &driver, &settings, &spec)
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
                    if !crate::bot::capabilities::effective_thread_capabilities(
                        &host,
                        &spec.thread_id,
                    )
                    .personal_vaults
                    {
                        spec.external_mcp_servers.clear();
                        approval_guards.clear();
                    }
                    started_caps.mcp_config = Some(mcp_telemetry_config(
                        host.inner.mcp.mcp_telemetry(),
                        &driver,
                        has_goat_tools,
                        &spec.external_mcp_servers,
                    ));
                    let servers =
                        crate::projects::vault_fence::fence_servers(&mut spec, &folder).await;
                    let fence_refusal = fence_refusal.or_else(|| servers.as_ref().err().cloned());
                    let fence = started_caps.vault_fence.take();
                    started_caps.vault_fence =
                        fence.map(|fence| fence.with_servers(servers.ok().flatten()));
                    // PERF-P0-09: after telemetry took the real launches, opted-in stdio servers go
                    // through the lazy proxy (started on the first call, stopped when idle).
                    crate::core::mcp_lazy::apply(
                        &host.inner.opts.data_dir,
                        &settings,
                        &driver,
                        &mut spec,
                    );
                    let current = host.inner.store.card(&spec.thread_id);
                    let refusal = if let Some(card) = current.as_ref() {
                        if card.engine.provider_instance_id != spec.engine.provider_instance_id {
                            Some("provider changed before engine start; retry the input".to_owned())
                        } else {
                            unsupported_plan_reason(&host, card).await
                        }
                    } else {
                        None
                    };
                    if host.is_shutting_down() {
                        approval_guards.clear();
                        Err("the host is shutting down".to_owned())
                    } else if let Some(reason) = fence_refusal.or(refusal) {
                        approval_guards.clear();
                        Err(reason)
                    } else if current.is_none() {
                        approval_guards.clear();
                        Err("thread disappeared before engine start".to_owned())
                    } else if host.new_run_pressure_held() {
                        approval_guards.clear();
                        let _ = tx.send(Msg::OverflowDuringStart { pgen });
                        Err("resource pressure held this start".to_owned())
                    } else {
                        #[cfg(any(test, feature = "test-support"))]
                        if frozen_l1.is_some() {
                            crate::core::commands::pause_test_memory(&format!(
                                "start-memory-pause:{}",
                                spec.thread_id
                            ))
                            .await;
                        }
                        // P0-01.8 (v1 #3973): memory turned off, or this thread's ceiling changed,
                        // while the session was being prepared (skills, MCP servers: awaits since
                        // the L1 block was built): the session starts without that memory.
                        if frozen_l1.is_some()
                            && !memory_send_allowed(
                                &host,
                                &spec.thread_id,
                                memory_generation,
                                memory_ceiling_at_build,
                            )
                        {
                            frozen_l1 = None;
                            resumed_memory_state = None;
                            instr_ctx.memory_block = None;
                            spec.instructions = Some(crate::engine::Instructions {
                                append_system_prompt: Some(
                                    crate::core::instructions::compose_session_instructions(
                                        &instr_ctx,
                                        crate::mcp::listed,
                                    ),
                                ),
                                first_message_preamble: None,
                            });
                        }
                        // P0-01.8: the same instructions without `<goat_memory>`, built the way the
                        // check above builds them: what the engine's own copy is replaced with if
                        // this memory is withdrawn while the session lives.
                        memory_free_instructions = frozen_l1.is_some().then(|| {
                            let block = instr_ctx.memory_block.take();
                            let text = crate::core::instructions::compose_session_instructions(
                                &instr_ctx,
                                crate::mcp::listed,
                            );
                            instr_ctx.memory_block = block;
                            crate::engine::Instructions {
                                append_system_prompt: Some(text),
                                first_message_preamble: None,
                            }
                        });
                        // Still allowed: a driver that supports it passes its write of these
                        // instructions through a gate that checks the policy again under the memory
                        // send fence; for the others the check above is the last one.
                        let started = if host.new_run_pressure_held() {
                            let _ = tx.send(Msg::OverflowDuringStart { pgen });
                            Err(crate::engine::EngineError::StartFailed(
                                "resource pressure held this start".to_owned(),
                            ))
                        } else if factory.send_gate_support() {
                            let gate: Arc<dyn crate::engine::SendGate> = Arc::new(MemorySendGate {
                                host: Arc::downgrade(&host.inner),
                                thread: spec.thread_id.clone(),
                                policies: if frozen_l1.is_some() {
                                    vec![(memory_generation, memory_ceiling_at_build)]
                                } else {
                                    vec![]
                                },
                                capability_policy: started_caps.policy,
                                // Thread content goes with a turn, which has its own check.
                                transfer_to: None,
                            });
                            match factory.start_gated(spec.clone(), Some(gate)).await {
                                // P0-01.8: memory was turned off after the check above, before the
                                // driver wrote the instructions; nothing was started: start
                                // without that memory, as the check above would have.
                                Err(crate::engine::EngineError::NotAllowed(reason))
                                    if crate::engine::is_send_refused(&reason) =>
                                {
                                    frozen_l1 = None;
                                    resumed_memory_state = None;
                                    memory_free_instructions = None;
                                    instr_ctx.memory_block = None;
                                    spec.instructions = Some(crate::engine::Instructions {
                                        append_system_prompt: Some(
                                            crate::core::instructions::compose_session_instructions(
                                                &instr_ctx,
                                                crate::mcp::listed,
                                            ),
                                        ),
                                        first_message_preamble: None,
                                    });
                                    // The first process used up its fence.
                                    let fenced = host.fence_session(&mut spec, &factory).await;
                                    // Rebuild the external-server selection under the current
                                    // capability policy; never retry with the refused spec.
                                    spec.external_mcp_servers.clear();
                                    approval_guards.clear();
                                    let generation = host
                                        .inner
                                        .secrets
                                        .memory()
                                        .policy_generation_for(&spec.thread_id);
                                    let caps =
                                        crate::bot::capabilities::effective_thread_capabilities(
                                            &host,
                                            &spec.thread_id,
                                        );
                                    started_caps.policy = Some((generation, caps));
                                    if !caps.personal_skills {
                                        // The bot's skill limits stay (B-14).
                                        spec.skills = crate::engine::SessionSkills {
                                            skill_scope: spec.skills.skill_scope.clone(),
                                            ..Default::default()
                                        };
                                    }
                                    let mut servers = Ok(None);
                                    if caps.personal_vaults
                                        && let Ok(store) = host.inner.mcp.mcp_servers()
                                    {
                                        let now = host.inner.settings.get();
                                        let resolved = host
                                            .resolve_session_mcp_servers(
                                                store, &driver, &now, &spec,
                                            )
                                            .await;
                                        spec.external_mcp_servers = resolved.servers;
                                        approval_guards = resolved.approval_guards;
                                        servers = crate::projects::vault_fence::fence_servers(
                                            &mut spec, &folder,
                                        )
                                        .await;
                                        crate::core::mcp_lazy::apply(
                                            &host.inner.opts.data_dir,
                                            &host.inner.settings.get(),
                                            &driver,
                                            &mut spec,
                                        );
                                    }
                                    let fenced = fenced.and_then(|fence| Ok((fence, servers?)));
                                    let fence_refusal = match fenced {
                                        Ok((fence, servers)) => {
                                            started_caps.vault_fence =
                                                fence.map(|fence| fence.with_servers(servers));
                                            None
                                        }
                                        Err(reason) => Some(reason),
                                    };
                                    if let Some(reason) = fence_refusal {
                                        Err(crate::engine::EngineError::StartFailed(reason))
                                    } else if host.new_run_pressure_held() {
                                        let _ = tx.send(Msg::OverflowDuringStart { pgen });
                                        Err(crate::engine::EngineError::StartFailed(
                                            "resource pressure held this start".to_owned(),
                                        ))
                                    } else {
                                        let retry_gate: Arc<dyn crate::engine::SendGate> =
                                            Arc::new(MemorySendGate {
                                                host: Arc::downgrade(&host.inner),
                                                thread: spec.thread_id.clone(),
                                                policies: vec![],
                                                capability_policy: started_caps.policy,
                                                // Thread content goes with a turn, which has its own check.
                                                transfer_to: None,
                                            });
                                        factory.start_gated(spec, Some(retry_gate)).await
                                    }
                                }
                                other => other,
                            }
                        } else {
                            let fence = host.inner.secrets.memory().send_fence_read().await;
                            if !capability_policy_current(
                                &host,
                                &spec.thread_id,
                                started_caps.policy,
                            ) {
                                drop(fence);
                                Err(crate::engine::EngineError::NotAllowed(
                                    "capability policy changed during start".into(),
                                ))
                            } else {
                                let result = factory.start(spec).await;
                                drop(fence);
                                result
                            }
                        }
                        .map_err(|e| start_failure(&e));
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
                    cwd: spec_cwd,
                    result: Err("the host is shutting down".to_owned()),
                    capabilities: started_caps,
                    approval_guards: Vec::new(),
                    frozen_l1: None,
                    resumed_memory_state: None,
                    memory_policy: None,
                    memory_free_instructions: None,
                });
                return;
            }
            let _ = tx.send(Msg::Started {
                usage_epoch,
                pgen,
                start,
                cwd: spec_cwd,
                result,
                capabilities: started_caps,
                approval_guards,
                frozen_l1,
                resumed_memory_state,
                memory_policy,
                memory_free_instructions,
            });
        });
        self.host.start_task(start, task.abort_handle());
    }
}

/// Whether a starting session gets the browser skill: a screen-capable engine, a ready tab
/// backend (desktop relay or headless helper) and a person who allows agents to use the browser
/// ([goat2_contracts::HostSettings::enable_agent_browser_access]; Part 6A-4). The tab gate refuses
/// calls with the same policy, so the instructions never promise a browser the gate would refuse.
pub(crate) fn browser_skill_available(
    screen_capable: bool,
    tabs_ready: bool,
    settings: &goat2_contracts::HostSettings,
) -> bool {
    screen_capable
        && tabs_ready
        && crate::screen::browser_policy::BrowserPolicy::from_settings(settings).allows_agents()
}

#[cfg(test)]
mod browser_skill_tests {
    use super::browser_skill_available;

    #[test]
    fn agent_browser_access_off_drops_the_browser_skill_at_turn_start() {
        let on = goat2_contracts::HostSettings::default();
        assert!(browser_skill_available(true, true, &on));
        assert!(!browser_skill_available(true, false, &on));
        assert!(!browser_skill_available(false, true, &on));

        let off = goat2_contracts::HostSettings {
            enable_agent_browser_access: false,
            ..Default::default()
        };
        assert!(!browser_skill_available(true, true, &off));
    }
}
