//! Helper logic for building, fencing, and launching an engine session.

use super::*;
use crate::core::instructions::{self, SessionInstructionsContext};
use crate::secrets::approval_values::ApprovalValueRegistration;

pub(super) fn send_started_err(
    tx: &mpsc::UnboundedSender<Msg>,
    pgen: u64,
    start: u64,
    usage_epoch: u64,
    cwd: String,
    capabilities: StartedSessionCapabilities,
    err: String,
) {
    let _ = tx.send(Msg::Started {
        usage_epoch,
        pgen,
        start,
        cwd,
        result: Err(err),
        capabilities,
        approval_guards: Vec::new(),
        frozen_l1: None,
        resumed_memory_state: None,
        memory_policy: None,
        memory_free_instructions: None,
    });
}

fn pressure_overflow(tx: &mpsc::UnboundedSender<Msg>, pgen: u64) -> String {
    let _ = tx.send(Msg::OverflowDuringStart { pgen });
    "resource pressure held this start".to_owned()
}

fn compose_instructions(ctx: &SessionInstructionsContext) -> crate::engine::Instructions {
    crate::engine::Instructions {
        append_system_prompt: Some(instructions::compose_session_instructions(
            ctx,
            crate::mcp::listed,
        )),
        first_message_preamble: None,
    }
}

fn strip_memory_from_spec(
    frozen_l1: &mut Option<crate::memory::context::FrozenL1Context>,
    resumed_memory_state: &mut Option<crate::memory::context::PersistedSessionMemoryState>,
    instr_ctx: &mut SessionInstructionsContext,
    spec: &mut SessionSpec,
) {
    *frozen_l1 = None;
    *resumed_memory_state = None;
    instr_ctx.memory_block = None;
    spec.instructions = Some(compose_instructions(instr_ctx));
}

fn refresh_session_policy(
    host: &Host,
    thread_id: &ThreadId,
    started_caps: &mut StartedSessionCapabilities,
) -> goat2_contracts::bot::BotSessionCapabilities {
    let generation = host.inner.secrets.memory().policy_generation_for(thread_id);
    let caps = crate::bot::capabilities::effective_thread_capabilities(host, thread_id);
    started_caps.policy = Some((generation, caps));
    caps
}

fn build_memory_send_gate(
    host: &Host,
    thread: &ThreadId,
    policies: Vec<MemoryPolicy>,
    capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
) -> Arc<dyn crate::engine::SendGate> {
    Arc::new(MemorySendGate {
        host: Arc::downgrade(&host.inner),
        thread: thread.clone(),
        policies,
        capability_policy,
        // Thread content goes with a turn, which has its own check.
        transfer_to: None,
    })
}

async fn resolve_external_mcp_servers(
    host: &Host,
    driver: &str,
    settings: &goat2_contracts::HostSettings,
    spec: &mut SessionSpec,
    log_skipped: bool,
) -> Vec<ApprovalValueRegistration> {
    let Ok(store) = host.inner.mcp.mcp_servers() else {
        return Vec::new();
    };
    let resolved = host
        .resolve_session_mcp_servers(store, driver, settings, spec)
        .await;
    if log_skipped {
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
    }
    spec.external_mcp_servers = resolved.servers;
    resolved.approval_guards
}

pub(super) struct SessionStartInput {
    pub(super) host: Host,
    pub(super) tx: mpsc::UnboundedSender<Msg>,
    pub(super) spec: SessionSpec,
    pub(super) factory: Arc<dyn crate::engine::EngineFactory>,
    pub(super) driver: String,
    pub(super) started_caps: StartedSessionCapabilities,
    pub(super) spec_cwd: String,
    pub(super) new_user_thread: bool,
    pub(super) start: u64,
    pub(super) usage_epoch: u64,
}

pub(super) async fn finish_and_send_started(
    SessionStartInput {
        host,
        tx,
        mut spec,
        factory,
        driver,
        mut started_caps,
        spec_cwd,
        new_user_thread,
        start,
        usage_epoch,
    }: SessionStartInput,
) {
    let cwd_path = (!spec_cwd.is_empty()).then(|| std::path::PathBuf::from(&spec_cwd));
    let screen_capable = factory.screen_approval_identity();
    let pgen = spec.process_generation;
    let instance = spec.engine.provider_instance_id.to_string();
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
    let fence_refusal = match host.fence_session(&mut spec, &factory).await {
        Ok(fence) => {
            started_caps.vault_fence = fence;
            None
        }
        Err(reason) => Some(reason),
    };
    let settings = host.inner.settings.get();
    started_caps.mcp_servers_fingerprint = Some(mcp_server_settings_fingerprint(&settings));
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
        && !settings.disabled_built_in_skills.iter().any(|s| s == "code-mode");
    let skill_caps = crate::skills::builtin::BuiltInSkillCapabilities {
        screen_capable: has_goat_tools && screen_capable,
        browser_available,
        computer_use_available,
        code_mode_available: code_mode_listed,
        artifacts_available: has_goat_tools && host.artifact_store().is_some(),
    };
    let data_dir = host.inner.opts.data_dir.clone();
    let home_dir = host.inner.opts.skills_home_dir.clone();

    let mut approval_guards: Vec<ApprovalValueRegistration> = Vec::new();
    let folder = cwd_path.clone().unwrap_or_default();
    let disabled_built_in = settings.disabled_built_in_skills.clone();
    let active_source = host.inner.providers.harness_of(&instance);
    let capability_fence = host.inner.secrets.memory().send_fence_read().await;
    let session_caps = refresh_session_policy(&host, &spec.thread_id, &mut started_caps);
    started_caps.bot_reset_epoch = host.inner.store.card(&spec.thread_id).and_then(|c| {
        resolve_owning_bot(&host, &c).map(|bot| {
            let epoch = goat2_host_ports::core::bot_reset_fence::current_epoch(
                &data_dir,
                bot.bot_id.as_str(),
            );
            (bot.bot_id.as_str().to_owned(), epoch)
        })
    });
    drop(capability_fence);
    let personal_skills = session_caps.personal_skills;
    let session_skills = tokio::task::spawn_blocking(move || {
        let extra_dirs = super::super::started::discover_personal_skill_roots(
            personal_skills,
            &data_dir,
            cwd_path.as_deref(),
            home_dir.as_deref(),
            active_source,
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
    // B-14: the bot's skill limits go with the session (the driver keeps the
    // other skills off), and GOAT's own built-ins obey them too.
    let mut session_skills = session_skills;
    if let Some(card) = host.inner.store.card(&spec.thread_id) {
        started_caps.bot_tools = crate::bot::tools::owner(&host, &card).and_then(|b| b.tools);
        let skills = started_caps.bot_tools.as_ref().map(|t| &t.skills);
        session_skills.skill_scope = crate::engine::SkillScope::from_bot_skills(skills);
        session_skills.keep_to_scope();
    }
    // P0-01.8: the memory policy this session's memory is gathered under; checked
    // again right before the engine starts.
    let memory = host.inner.secrets.memory();
    let memory_generation = memory.policy_generation_for(&spec.thread_id);
    let memory_ceiling = memory.thread_ceiling(&spec.thread_id);
    let mut is_bot_thread = false;
    let mut final_confirm = settings.final_confirm;
    let mut resumed_memory_state: Option<crate::memory::context::PersistedSessionMemoryState> =
        None;
    let mut frozen_l1 = match host.inner.store.card(&spec.thread_id) {
        Some(card) => {
            is_bot_thread = card.kind == goat2_contracts::ThreadKind::Bot;
            let bot_profile = resolve_owning_bot(&host, &card);
            let personal_memory_allowed =
                crate::bot::capabilities::personal_memory_access(&host, &spec.thread_id);
            let briefed_bot_worker = card.kind == goat2_contracts::ThreadKind::Worker
                && ((!personal_memory_allowed && bot_profile.is_some())
                    || card.parent.as_ref().is_some_and(|p| {
                        crate::bot::registry::bot_of_thread(&host, &p.thread_id).is_some()
                    }));
            if is_bot_thread || briefed_bot_worker {
                final_confirm = false;
            } else if let Some(bot) = bot_profile.as_ref() {
                final_confirm = bot.final_confirm
                    || crate::bot::capabilities::is_external_boundary(&host, &spec.thread_id);
            }
            let exclude_shared_memory =
                !crate::bot::capabilities::effective_thread_capabilities(&host, &spec.thread_id)
                    .personal_memory;
            let memory_allowed = settings.memory_enabled && personal_memory_allowed;
            let effective = memory_ceiling.resolve(memory_allowed, &card.kind);
            // If resuming an existing provider conversation (`spec.resume`), reuse
            // its persisted frozen L1 + dedup state so prompt cache & `l1_hash`
            // stay immutable across idle stops and restarts (Invariant #6, §2 #4).
            if effective != goat2_contracts::MemoryAccessCeiling::None
                && let Some(resume_ref) = &spec.resume
                && let Some(persisted) = crate::memory::context::load_resumed_session_memory_state(
                    memory,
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
                    memory_enabled: memory_allowed,
                    thread_kind: card.kind.clone(),
                    ceiling: memory_ceiling,
                    bot_id: bot_profile.as_ref().map(|b| b.bot_id.as_str().to_owned()),
                    exclude_shared_memory,
                    incognito: false,
                    thread_id: Some(spec.thread_id.clone()),
                };
                crate::memory::context::build_frozen_session_l1(memory, &opts).await
            }
        }
        // Fail closed when the thread card is missing.
        None => None,
    };
    let memory_policy = frozen_l1
        .is_some()
        .then_some((memory_generation, memory_ceiling));
    let has_skill = |name: &str| session_skills.built_in_skills.iter().any(|s| s == name);
    let mut instr_ctx = SessionInstructionsContext {
        has_goat_tools,
        is_bot: is_bot_thread,
        harness: instructions::harness_label(&driver),
        model: Some(spec.engine.model_selection.model.clone()),
        model_name: None,
        reasoning_effort: instructions::extract_reasoning_effort(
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
            && crate::core::actor::phone_device_access(&host, &spec.thread_id).await,
        phone_use_skill_path: session_skills.phone_use_skill_path.clone(),
        code_mode_listed,
        code_mode_skill_path: session_skills.code_mode_skill_path.clone(),
        channel_tools: goat2_host_ports::core::channel_provenance::session_rule(
            &host,
            &spec.thread_id,
        )
        .await,
        artifacts: has_skill("artifacts"),
        artifacts_skill_path: session_skills.artifacts_skill_path.clone(),
        images: match image_tools {
            Some(ready) => ready.await.unwrap_or_else(|error| {
                tracing::warn!(thread = %spec.thread_id, %error, "image readiness check failed; the session gets no image rule");
                None
            }),
            None => None,
        },
        memory_block: frozen_l1.as_ref().map(|f| f.rendered.clone()),
        worktree_block: goat2_host_worktree::agent_rules::session_workspace_instructions(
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
        code_mode_listed: code_run_listed && has_skill("code-mode"),
    };
    spec.instructions = Some(compose_instructions(&instr_ctx));
    spec.skills = session_skills;
    name_mcp_server(&host, &driver, &mut spec);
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
                current.engine.provider_instance_id == spec.engine.provider_instance_id
                    && current.engine_ref.is_none()
            }) {
        factory.prewarm_new_thread(&spec).unwrap_or(factory)
    } else {
        factory
    };
    // User-configured MCP servers may carry stored credentials or reach an
    // already-authenticated account. Do not resolve or attach them to a session
    // whose capability ceiling excludes personal vaults.
    if session_caps.personal_vaults {
        approval_guards =
            resolve_external_mcp_servers(&host, &driver, &settings, &mut spec, true).await;
    }
    if !crate::bot::capabilities::effective_thread_capabilities(&host, &spec.thread_id)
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
    let servers = crate::projects::vault_fence::fence_servers(&mut spec, &folder).await;
    let fence_refusal = fence_refusal.or_else(|| servers.as_ref().err().cloned());
    let fence = started_caps.vault_fence.take();
    started_caps.vault_fence = fence.map(|fence| fence.with_servers(servers.ok().flatten()));
    // PERF-P0-09: after telemetry took the real launches, opted-in stdio servers go
    // through the lazy proxy (started on the first call, stopped when idle).
    crate::core::mcp_lazy::apply(&host.inner.opts.data_dir, &settings, &driver, &mut spec);
    let current = host.inner.store.card(&spec.thread_id);
    let refusal = match current.as_ref() {
        Some(card) if card.engine.provider_instance_id != spec.engine.provider_instance_id => {
            Some("provider changed before engine start; retry the input".to_owned())
        }
        Some(card) => unsupported_plan_reason(&host, card).await,
        None => None,
    };
    let mut memory_free_instructions = None;
    let result = if host.is_shutting_down() {
        Err("the host is shutting down".to_owned())
    } else if let Some(reason) = fence_refusal.or(refusal) {
        Err(reason)
    } else if current.is_none() {
        Err("thread disappeared before engine start".to_owned())
    } else if host.new_run_pressure_held() {
        Err(pressure_overflow(&tx, pgen))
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
            && !memory_send_allowed(&host, &spec.thread_id, memory_generation, memory_ceiling)
        {
            strip_memory_from_spec(
                &mut frozen_l1,
                &mut resumed_memory_state,
                &mut instr_ctx,
                &mut spec,
            );
        }
        // P0-01.8: the same instructions without `<goat_memory>`, built the way the
        // check above builds them: what the engine's own copy is replaced with if
        // this memory is withdrawn while the session lives.
        memory_free_instructions = frozen_l1.is_some().then(|| {
            let block = instr_ctx.memory_block.take();
            let instructions = compose_instructions(&instr_ctx);
            instr_ctx.memory_block = block;
            instructions
        });
        // Still allowed: a driver that supports it passes its write of these
        // instructions through a gate that checks the policy again under the memory
        // send fence; for the others the check above is the last one.
        if host.new_run_pressure_held() {
            Err(crate::engine::EngineError::StartFailed(pressure_overflow(
                &tx, pgen,
            )))
        } else if factory.send_gate_support() {
            let policies = if frozen_l1.is_some() {
                vec![(memory_generation, memory_ceiling)]
            } else {
                vec![]
            };
            let gate =
                build_memory_send_gate(&host, &spec.thread_id, policies, started_caps.policy);
            match factory.start_gated(spec.clone(), Some(gate)).await {
                // P0-01.8: memory was turned off after the check above, before the
                // driver wrote the instructions; nothing was started: start
                // without that memory, as the check above would have.
                Err(crate::engine::EngineError::NotAllowed(reason))
                    if crate::engine::is_send_refused(&reason) =>
                {
                    memory_free_instructions = None;
                    strip_memory_from_spec(
                        &mut frozen_l1,
                        &mut resumed_memory_state,
                        &mut instr_ctx,
                        &mut spec,
                    );
                    // The first process used up its fence.
                    let fenced = host.fence_session(&mut spec, &factory).await;
                    // Rebuild the external-server selection under the current
                    // capability policy; never retry with the refused spec.
                    spec.external_mcp_servers.clear();
                    approval_guards.clear();
                    let caps = refresh_session_policy(&host, &spec.thread_id, &mut started_caps);
                    if !caps.personal_skills {
                        // The bot's skill limits stay (B-14).
                        spec.skills = crate::engine::SessionSkills {
                            skill_scope: spec.skills.skill_scope.clone(),
                            ..Default::default()
                        };
                        name_mcp_server(&host, &driver, &mut spec);
                    }
                    let mut servers = Ok(None);
                    if caps.personal_vaults {
                        let now = host.inner.settings.get();
                        approval_guards =
                            resolve_external_mcp_servers(&host, &driver, &now, &mut spec, false)
                                .await;
                        servers =
                            crate::projects::vault_fence::fence_servers(&mut spec, &folder).await;
                        let latest = host.inner.settings.get();
                        crate::core::mcp_lazy::apply(
                            &host.inner.opts.data_dir,
                            &latest,
                            &driver,
                            &mut spec,
                        );
                    }
                    let fence_refusal = match fenced.and_then(|fence| Ok((fence, servers?))) {
                        Ok((fence, servers)) => {
                            started_caps.vault_fence = fence.map(|f| f.with_servers(servers));
                            None
                        }
                        Err(reason) => Some(reason),
                    };
                    if let Some(reason) = fence_refusal {
                        Err(crate::engine::EngineError::StartFailed(reason))
                    } else if host.new_run_pressure_held() {
                        Err(crate::engine::EngineError::StartFailed(pressure_overflow(
                            &tx, pgen,
                        )))
                    } else {
                        let retry_gate = build_memory_send_gate(
                            &host,
                            &spec.thread_id,
                            vec![],
                            started_caps.policy,
                        );
                        factory.start_gated(spec, Some(retry_gate)).await
                    }
                }
                other => other,
            }
        } else {
            let fence = host.inner.secrets.memory().send_fence_read().await;
            let started = if !capability_policy_current(&host, &spec.thread_id, started_caps.policy)
            {
                Err(crate::engine::EngineError::NotAllowed(
                    "capability policy changed during start".into(),
                ))
            } else {
                factory.start(spec).await
            };
            drop(fence);
            started
        }
        .map_err(|e| start_failure(&e))
    };
    if result.is_err() {
        approval_guards.clear();
    }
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
        send_started_err(
            &tx,
            pgen,
            start,
            usage_epoch,
            spec_cwd,
            started_caps,
            "the host is shutting down".to_owned(),
        );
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
}

/// Aside knows GOAT's MCP server only from its own settings, which name the address for programs outside GOAT. Its
/// bridge looks whether it is there.
fn name_mcp_server(host: &Host, driver: &str, spec: &mut SessionSpec) {
    if let ("aside", Some(url)) = (driver, host.inner.mcp.mcp_url().get()) {
        (spec.skills).set_safe_env(goat2_engine_api::HOST_MCP_URL_ENV, url);
    }
}
