//! Actor methods: Session started handling and admission fences.

use super::*;
use goat2_host_ports::core::bot_reset_fence;

#[path = "started/goal_control.rs"]
mod goal_control;
#[path = "started/turn_model.rs"]
mod turn_model;

pub(super) use turn_model::discover_personal_skill_roots;

/// After so many starts in a row the person hears about it.
const MOST_FENCE_RESTARTS: u8 = 4;
const ACCESS_CHANGED: &str =
    "What this session may access changed while it started. Ask for the goal again.";
const FENCE_DOES_NOT_HOLD: &str = "This session was started several times, and its Vault fence did not hold each time. Send the message again, or turn the Vault fence off.";

impl Actor {
    #[inline(never)]
    pub(super) fn on_started(&mut self, started: StartedPayload) -> BoxFuture<'_, ()> {
        Box::pin(self.on_started_inner(started))
    }

    pub(super) async fn on_started_inner(&mut self, started: StartedPayload) {
        let StartedPayload {
            pgen,
            start,
            cwd,
            result,
            usage_epoch,
            mut capabilities,
            approval_guards,
            frozen_l1,
            resumed_memory_state,
            memory_policy,
            memory_free_instructions,
        } = started;
        // Every way out settles the start, after any engine shutdown below has finished.
        let _settle = SettleStart(self.host.clone(), start);
        if pgen != self.pgen {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        }
        let Phase::Starting(permit) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            return;
        };
        if self.is_fenced() {
            // Started after the fence tripped: shut it down, start no run.
            if let Ok(handle) = result {
                handle.session.shutdown().await;
            }
            drop(permit);
            self.workspace_hold = None;
            self.fail_pending_goal_control(Reason::RestartRequired, FENCED);
            return;
        }
        match result {
            Ok(handle) => {
                // A provider can return a fresh thread even when given a resume id.
                // Reject that handle before registering it or replacing session memory.
                if self.pending_goal_control.is_none()
                    && let Some(card) = self.card()
                    && !self.valid_resume_batch(
                        &card,
                        &self.batch_after_continuation_rule(&self.pending()),
                        Some(&handle.engine_ref),
                    )
                {
                    handle.session.shutdown().await;
                    self.host.revoke_tokens(&self.id);
                    self.fail_before_send(permit, "The paused session could not be restored.")
                        .await;
                    return;
                }
                // External MCP servers and the bot's skills are given once when the provider process starts. If a
                // write raced that start, never admit a process built from the older state.
                if self.skills_outdated(&capabilities.skill_scope)
                    || !mcp_server_snapshot_is_current(
                        &self.host,
                        capabilities.mcp_servers_epoch,
                        capabilities.mcp_servers_fingerprint,
                    )
                {
                    handle.session.shutdown().await;
                    drop(permit);
                    // Only messages start a session again by themselves.
                    self.fail_pending_goal_control(Reason::NotAvailable, ACCESS_CHANGED);
                    self.maybe_start();
                    return;
                }
                // The same for the Vault fence. The access mode can have changed during the start, and the next turn takes
                // the one that is saved now.
                let fence = capabilities.vault_fence.as_deref();
                if let Some(card) = self.card()
                    && (self.host)
                        .is_fence_outdated(&self.id, fence, &card.engine.runtime_mode)
                        .await
                {
                    handle.session.shutdown().await;
                    // Only messages start a session again by themselves.
                    if self.pending_goal_control.is_some() {
                        self.workspace_hold = None;
                        self.fail_pending_goal_control(Reason::NotAvailable, ACCESS_CHANGED);
                    }
                    self.fence_restarts += 1;
                    if self.fence_restarts >= MOST_FENCE_RESTARTS {
                        self.fence_restarts = 0;
                        self.fail_before_send(permit, FENCE_DOES_NOT_HOLD).await;
                        return;
                    }
                    drop(permit);
                    self.not_before = Some(Instant::now() + std::time::Duration::from_secs(1));
                    self.arm_tick();
                    return;
                }
                self.fence_restarts = 0;
                // Provider start may finish after the policy changed, even if it had no L1
                // memory. Do not admit a session built for an earlier capability generation.
                let memory = self.host.inner.secrets.memory();
                let policy_fence = memory.send_fence_read().await;
                let data_dir = &self.host.options().data_dir;
                let reset_blocks = |bot_id: &str| {
                    bot_reset_fence::is_in_progress(data_dir, bot_id)
                        || bot_reset_fence::invalidates_ref(data_dir, bot_id, &handle.engine_ref.id)
                };
                let bot_reset_fenced = capabilities.bot_reset_epoch.as_ref().is_some_and(
                    |(bot_id, captured_epoch)| {
                        bot_reset_fence::current_epoch(data_dir, bot_id) != *captured_epoch
                            || reset_blocks(bot_id)
                    },
                ) || self
                    .card()
                    .and_then(|c| resolve_owning_bot(&self.host, &c))
                    .is_some_and(|bot| reset_blocks(bot.bot_id.as_str()));
                // So can the access mode, which an engine that fixes it at launch cannot follow.
                let instance = &capabilities.provider_instance_id;
                let mode_changed = !self.switches_of(handle.session.as_ref(), instance).1
                    && self.wanted_modes() != capabilities.modes;
                if self.memory_reset_pending
                    || bot_reset_fenced
                    || mode_changed
                    || !capability_policy_current(&self.host, &self.id, capabilities.policy)
                {
                    self.memory_reset_pending = false;
                    // Nothing of it is admitted: a policy change never waits on its engine's stop.
                    drop(policy_fence);
                    handle.session.shutdown().await;
                    drop(permit);
                    self.fail_pending_goal_control(Reason::NotAvailable, ACCESS_CHANGED);
                    self.maybe_start();
                    return;
                }
                // Durable: a brief whose turn never ran is sent again, also after a restart.
                if self.card().is_some_and(|c| {
                    crate::bot::brief_needed(&self.host, &c, &handle.engine_ref)
                        || (!crate::bot::capabilities::personal_memory_access(&self.host, &c.id)
                            && resolve_owning_bot(&self.host, &c).is_some())
                }) {
                    self.brief_due = Some(handle.engine_ref.clone());
                }
                let session: Arc<dyn EngineSession> = Arc::from(handle.session);
                if !self
                    .host
                    .register_session(&self.id, start, pgen, session.clone())
                {
                    // The host is shutting down: this engine is not registered, it stops.
                    drop(policy_fence);
                    session.shutdown().await;
                    drop(permit);
                    self.workspace_hold = None;
                    self.fail_pending_goal_control(
                        Reason::NotAvailable,
                        "the host is shutting down",
                    );
                    return;
                }
                if let Some(config) = capabilities.mcp_config.clone() {
                    self.host.inner.mcp.mcp_telemetry().session_registered(
                        self.id.as_str(),
                        pgen,
                        config,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
                self.host.engine_groups_changed();
                let vault_fence = capabilities.vault_fence.take();
                (self.host).runtime_update(&self.id, |rt| rt.vault_fence = vault_fence);
                let (
                    provided_receipt_recorded,
                    recalled_chunks,
                    recalled_turns_count,
                    last_user_message,
                ) = match resumed_memory_state {
                    Some(restored) if restored.engine_ref == handle.engine_ref => (
                        restored.provided_receipt_recorded,
                        restored.recalled_chunks.into_iter().collect(),
                        restored.recalled_turns_count,
                        restored.last_user_message,
                    ),
                    _ => (false, std::collections::HashSet::new(), 0, None),
                };
                crate::memory::context::persist_session_memory_state(
                    memory.memory_root().to_path_buf(),
                    self.id.clone(),
                    crate::memory::context::PersistedSessionMemoryState {
                        engine_ref: handle.engine_ref.clone(),
                        frozen_l1: frozen_l1.clone(),
                        provided_receipt_recorded,
                        recalled_chunks: recalled_chunks.iter().cloned().collect(),
                        recalled_turns_count,
                        last_user_message: last_user_message.clone(),
                    },
                );
                if self
                    .session
                    .replace(Session {
                        pgen,
                        session,
                        cwd,
                        modes: capabilities.modes,
                        engine_ref: handle.engine_ref.clone(),
                        driver: handle.engine_ref.driver.clone(),
                        usage_epoch,
                        has_goat_tools: capabilities.has_goat_tools,
                        screen_capable: capabilities.screen_capable,
                        transfer_fingerprint: self
                            .host
                            .transfer_fingerprint(&capabilities.provider_instance_id)
                            // Replaced during the start, nobody knows which one the engine read.
                            .filter(|now| capabilities.transfer_fingerprint.as_ref() == Some(now)),
                        provider_instance_id: capabilities.provider_instance_id,
                        mcp_servers_epoch: capabilities.mcp_servers_epoch,
                        mcp_servers_fingerprint: capabilities.mcp_servers_fingerprint,
                        injected_caps: capabilities.initial_caps,
                        skill_scope: capabilities.skill_scope,
                        _secret_guards: approval_guards,
                        capability_policy: capabilities.policy,
                        memory_policy: memory_policy.filter(|_| frozen_l1.is_some()),
                        memory_free_instructions: memory_free_instructions
                            .filter(|_| frozen_l1.is_some()),
                        memory_withdrawal: None,
                        memory_forced_withdrawn: false,
                        frozen_l1,
                        provided_receipt_recorded,
                        recalled_chunks,
                        recalled_turns_count,
                        last_user_message,
                    })
                    .is_none()
                {
                    memory.on_session_started();
                }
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
                        if let EngineEvent::StartHoldChanged { run_id, hold } = &event {
                            host.publish_start_hold(&thread, pgen, run_id, hold.clone());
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
                self.host
                    .inner
                    .secrets
                    .memory_withdrawals()
                    .session_started(&self.id, pgen);
                drop(policy_fence);
                self.run_or_finish_goal(permit, Some(handle.engine_ref))
                    .await;
                // P0-01.8: a memory-off or ceiling change that committed while this session was
                // starting found no session here to withdraw from. A run on a withdrawn session
                // stops it above; one still live withdraws now.
                if self.session.as_ref().is_some_and(|s| s.pgen == pgen) {
                    self.withdraw_session_memory();
                }
            }
            Err(reason) => {
                self.fence_restarts = 0;
                self.host.revoke_tokens(&self.id);
                if let Some(pending) = self.pending_goal_control.take() {
                    drop(permit);
                    self.workspace_hold = None;
                    let _ = pending
                        .reply
                        .send(Err(Refusal::new(Reason::Internal, reason)));
                    self.maybe_start();
                } else {
                    self.fail_before_send(permit, &reason).await;
                }
            }
        }
    }
}
