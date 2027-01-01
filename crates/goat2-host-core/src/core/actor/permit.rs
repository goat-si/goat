//! Actor methods: Scheduler permits: the checked permit path that opens or resumes a session.

use super::*;
use crate::core::commands;
use goat2_host_ports::core::bot_reset_fence;

#[path = "permit/session_start.rs"]
mod session_start;

/// Why a session is retired before a turn when an interrupt sent to it out of band was never
/// answered within the stop grace and it holds no work ([Actor::session_holds_work]).
const STALE_INTERRUPT_RESTART: &str =
    "an interrupt sent to the engine was never answered: starting a fresh engine session";

/// Longest wait of a new session for the sandbox test of this host start.
const MAX_SANDBOX_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Whether this session's tools depend on a sandbox test that still runs. An agent keeps the list and the
/// instructions it starts with.
fn needs_sandbox_result(host: &Host, instance: &str) -> bool {
    use crate::mcp::code_mode::static_native_code_mode;
    host.inner.screen.sandbox_probe().is_pending()
        && (host.inner.providers.instance(instance)).is_some_and(|account| {
            // Codex has a code mode of its own too, unless its settings say otherwise.
            account.driver != "codex"
                && static_native_code_mode(&account.driver) != Some(true)
                && !crate::skills::builtin::code_mode_off(
                    crate::providers::settings::code_mode_of(&account.config),
                    &host.inner.settings.get().disabled_built_in_skills,
                )
        })
}

impl Actor {
    #[inline(never)]
    pub(super) fn on_permit(&mut self, permit: RunPermit) -> BoxFuture<'_, ()> {
        Box::pin(self.on_permit_inner(permit))
    }

    fn thread_card_or_fail_goal(&mut self, clear_hold: bool) -> Option<ThreadCard> {
        let card = self.card();
        if card.is_none() {
            self.phase = Phase::Idle;
            if clear_hold {
                self.workspace_hold = None;
            }
            self.fail_pending_goal_control(
                Reason::ThreadNotFound,
                format!("thread {} not found", self.id),
            );
        }
        card
    }

    fn pending_batch_ids(&self) -> Vec<InputId> {
        self.batch_from(&self.pending())
            .iter()
            .map(|input| input.input_id.clone())
            .collect()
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
            let Some(card) = self.thread_card_or_fail_goal(true) else {
                return;
            };
            let cwd = crate::worktree::wiring::engine_in_workspace(&card).cwd;
            let inputs = self.pending_batch_ids();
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

    fn defer_permit_start(&mut self, permit: RunPermit, for_goal: bool, goal_reason: &str) {
        drop(permit);
        self.phase = Phase::Idle;
        let retry_at = Instant::now() + std::time::Duration::from_secs(1);
        if for_goal {
            self.fail_pending_goal_control(Reason::NotAllowed, goal_reason);
            if !self.pending().is_empty() {
                self.not_before = Some(retry_at);
                self.arm_tick();
            }
            return;
        }
        self.withdraw_starts();
        self.not_before = Some(retry_at);
        self.arm_tick();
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
        let Some(card) = self.thread_card_or_fail_goal(false) else {
            return;
        };
        let start_refusal = if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            Some((Reason::NotAvailable, reason, None))
        } else if self.restore_failure.is_some() {
            // The worktree could not be restored: the start fails here, the engine never starts
            // (GOAT 1 prepareTurnWorkspace.ts:78-83 returns Failed on a restore error). Whatever is
            // at that path now (a folder with other files, a symlink) is never worked in, and the
            // person's Retry or drop says why ([Actor::fail_before_send]).
            Some((
                Reason::Internal,
                "the engine was not started".to_owned(),
                None,
            ))
        } else if let Some(reason) = crate::bot::tools::refusal(&self.host, &card) {
            // v1 channelSessionProfileFence.ts:37-48: a bot whose tools are narrower than all
            // does not run, on its own thread or a worker's (crate::bot::tools).
            Some((Reason::NotAllowed, reason, None))
        } else if let Err((reason, unavailable)) = self.turn_model(&card).await {
            // Bot model policy: a reply whose model cannot run fails before an engine starts for
            // it (begin_run checks again right before the send).
            Some((Reason::NotAvailable, reason, unavailable))
        } else {
            None
        };
        if let Some((code, reason, unavailable)) = start_refusal {
            self.refuse_start(permit, code, &reason, unavailable).await;
            return;
        }
        // The run holds its folder shared until it ends (lane E, claim ordering of the worktree
        // removal): a cleanup removing it holds it exclusively, and then the start waits, with
        // its inputs queued, and tries again shortly.
        let engine = crate::worktree::wiring::engine_in_workspace(&card);
        let owning_bot = resolve_owning_bot(&self.host, &card);
        // A bot whose memory reset is in progress starts no engine: a session started now is shut
        // down when it comes up (started.rs), and retrying at once spawned provider sessions in a
        // loop. The start waits, its inputs queued, and tries again shortly.
        if let Some(bot) = owning_bot.as_ref()
            && bot_reset_fence::is_in_progress(&self.host.options().data_dir, bot.bot_id.as_str())
        {
            if !for_goal {
                tracing::info!(thread = %self.id, bot = %bot.bot_id, "the start waits: the bot's memory reset is in progress");
            }
            self.defer_permit_start(
                permit,
                for_goal,
                "the bot's memory is being reset; try again in a moment",
            );
            return;
        }
        match crate::worktree::lease::try_share(std::path::Path::new(&engine.cwd)) {
            Ok(hold) => self.workspace_hold = Some(hold),
            Err(reason) => {
                if !for_goal {
                    tracing::info!(thread = %self.id, reason, "the start waits: its worktree is being cleaned up");
                }
                self.defer_permit_start(permit, for_goal, reason);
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
            owning_bot.as_ref().is_some_and(|bot| {
                bot_reset_fence::invalidates_ref(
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
                    } else {
                        self.withdraw_starts();
                    }
                    if !for_goal || !self.pending().is_empty() {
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
        // Skills that were taken away go at once. Any other change waits for work that only this session can finish. A thread
        // whose bot is gone keeps the limits it has.
        let before = self.session.as_ref().and_then(|s| s.bot_tools.as_ref());
        let skills_changed = (owning_bot.as_ref())
            .and_then(|bot| crate::engine::SkillScope::changed(before, bot.tools.as_ref()))
            .is_some_and(|narrowed| narrowed || !self.session_holds_work());
        if (rotate.is_some()
            || pending_handoff_fresh
            || fence_changed
            || mode_changed
            || skills_changed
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
                None if skills_changed => "the bot's skills changed".to_owned(),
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
                self.run_or_finish_goal(permit, pending_ref).await;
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
        let slot_inputs = self.pending_batch_ids();
        if held_slot.is_none() {
            self.start_admitted = false;
            self.withdraw_starts();
        }
        self.pending_starts += 1;
        let (start_wait, withdrawn) = tokio::sync::oneshot::channel::<()>();
        self.start_wait = Some(start_wait);
        let host = self.host.clone();
        let tx = self.tx.clone();
        let instance = card.engine.provider_instance_id.to_string();
        let plan = self.host.supplied_card_in_plan_mode(&card);
        let modes = Some((card.engine.runtime_mode, plan));
        let task = tokio::spawn(async move {
            let mut held_slot = held_slot;
            if needs_sandbox_result(&host, &instance) {
                // Other sessions start meanwhile.
                held_slot = None;
                let ended = async {
                    tokio::select! {
                        () = host.inner.screen.sandbox_probe().wait_settled() => {}
                        _ = withdrawn => {}
                    }
                };
                let _ = tokio::time::timeout(MAX_SANDBOX_WAIT, ended).await;
            }
            let waited_for_slot = held_slot.is_none();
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
                session_start::send_started_err(
                    &tx,
                    pgen,
                    start,
                    0,
                    spec_cwd,
                    StartedSessionCapabilities {
                        provider_instance_id: instance,
                        ..Default::default()
                    },
                    "the host is shutting down".to_owned(),
                );
                return;
            }
            // Read before the settings: a write in between makes this session's rate limits stale
            // (dropped), never the other way round.
            let usage_epoch = host.inner.providers.usage_epoch(&instance);
            let provider_catalog_epoch = host.inner.providers.workspace_epoch(&instance);
            // Capture before reading/resolving the settings snapshot. A write after this
            // point makes the captured epoch stale, so the session is not reused or admitted.
            let mcp_servers_epoch = host
                .inner
                .mcp
                .mcp_servers()
                .as_ref()
                .ok()
                .map(|s| s.mutation_epoch());
            let started_caps = StartedSessionCapabilities {
                transfer_fingerprint: host.transfer_fingerprint(&instance),
                provider_instance_id: instance.clone(),
                mcp_servers_epoch,
                modes,
                ..Default::default()
            };
            // The thread's provider instance picks the driver (the factory registry).
            let fenced = host.inner.store.card(&spec.thread_id);
            let start_err = match host.inner.providers.start_factory(&instance, fenced) {
                Ok((_, _, driver))
                    if spec
                        .engine
                        .additional_workspace_roots
                        .as_ref()
                        .is_some_and(|roots| !roots.is_empty())
                        && !commands::takes_additional_workspace_roots(&driver) =>
                {
                    commands::ADDITIONAL_FOLDERS_UNSUPPORTED.to_owned()
                }
                Ok((factory, mut target, driver)) => {
                    let mut spec = spec;
                    spec.provider_catalog_epoch = provider_catalog_epoch;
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
                    session_start::finish_and_send_started(session_start::SessionStartInput {
                        host,
                        tx,
                        spec,
                        factory,
                        driver,
                        started_caps,
                        spec_cwd,
                        new_user_thread,
                        start,
                        usage_epoch,
                    })
                    .await;
                    return;
                }
                Err(reason) => format!("engine start failed: {reason}"),
            };
            session_start::send_started_err(
                &tx,
                pgen,
                start,
                usage_epoch,
                spec_cwd,
                started_caps,
                start_err,
            );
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
