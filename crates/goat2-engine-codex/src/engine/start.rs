//! Session start: launch, initialize, external MCP and skill roots, and thread start or resume.

mod config;
mod open_thread;

use super::fence::{Purpose, is_refusal, serves_session, session_did_not_open};
use super::*;

pub use config::extract_codex_native_code_mode;
#[cfg(test)]
pub(super) use config::filter_external_mcp_servers;
pub(super) use config::{
    CodexOpenMode, SKILLS_EXTRA_ROOTS_SET, SKILLS_EXTRA_ROOTS_TIMEOUT,
    collect_codex_skill_extra_roots, goat_instructions,
};
use open_thread::CompactionContext;
pub(super) use open_thread::initialize;
#[cfg(test)]
pub(super) use open_thread::{open_thread, open_thread_bot_api};

#[allow(clippy::too_many_arguments)] // reason: internal session starter threading shared factory caches and latches
pub(super) async fn start_codex_session(
    options: CodexEngineOptions,
    mut spec: SessionSpec,
    rejected: Arc<crate::auth::Rejections>,
    mode: CodexOpenMode,
    hooks_generations: Arc<crate::hooks::HooksGenerations>,
    async_compaction_latch: Arc<crate::compaction::AsyncCompactionLatch>,
    model_catalog_cache: Arc<crate::catalog_cache::ModelCatalogCache>,
    grants: crate::auth_hygiene::SharedGrantCoordinator,
    warm: Option<Arc<prewarm::Reservation>>,
) -> Result<
    (
        CodexSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    if spec.resume.is_some() {
        goat2_engine_api::service_tier_policy::normalize_saved_model_selection(
            &mut spec.engine.model_selection,
            false,
        );
    } else if let Err(err) = runtime::validate_model_selection(&spec.engine.model_selection) {
        return Err(EngineError::NotAllowed(err.to_string()));
    }
    let config_home = crate::hooks::resolved_config_home(&options, spec.instance.as_ref());
    let hooks_gen = hooks_generations.counter(&config_home);
    let spawn_hooks_gen = hooks_gen.load(std::sync::atomic::Ordering::Acquire);
    let hook_trust = super::hook_trust::HookTrust::new(hooks_generations, &config_home);
    let (mut launch, redact) = launch_for(&options, &spec, Purpose::Session)?;
    let compaction_home = crate::compaction::resolved_codex_home(&launch, &config_home);
    // A warm server lacks the startup flags that disable out-of-scope skills.
    let mut warm = warm;
    if !matches!(mode, CodexOpenMode::StrictMcp(_)) && !spec.skills.skill_scope.is_all() {
        let off = super::skill_scope::disallowed_paths(&options, &spec, &launch)
            .await
            .map_err(|e| redact_error(&redact, e))?;
        launch.args.extend(super::skill_scope::config_args(&off));
        warm = None;
    }
    start_launched_codex(
        options,
        spec,
        launch,
        redact.clone(),
        rejected,
        mode,
        hooks_gen,
        spawn_hooks_gen,
        hook_trust,
        compaction_home,
        async_compaction_latch,
        model_catalog_cache,
        grants,
        warm,
    )
    .await
    .map_err(|e| redact_error(&redact, e))
}

#[allow(clippy::too_many_arguments)] // reason: internal session starter threading shared factory caches and latches
pub(super) async fn start_session(
    options: CodexEngineOptions,
    spec: SessionSpec,
    rejected: Arc<crate::auth::Rejections>,
    mode: CodexOpenMode,
    hooks_generations: Arc<crate::hooks::HooksGenerations>,
    async_compaction_latch: Arc<crate::compaction::AsyncCompactionLatch>,
    model_catalog_cache: Arc<crate::catalog_cache::ModelCatalogCache>,
    grants: crate::auth_hygiene::SharedGrantCoordinator,
    warm: Option<Arc<prewarm::Reservation>>,
) -> Result<EngineHandle, EngineError> {
    let (session, events, engine_ref) = start_codex_session(
        options,
        spec,
        rejected,
        mode,
        hooks_generations,
        async_compaction_latch,
        model_catalog_cache,
        grants,
        warm,
    )
    .await?;
    Ok(EngineHandle {
        session: Box::new(session),
        events,
        engine_ref,
    })
}

#[allow(clippy::too_many_arguments)] // reason: internal launcher helper passing session launch inputs and shared hooks generation counter
pub(super) async fn start_launched_codex(
    options: CodexEngineOptions,
    spec: SessionSpec,
    mut launch: Launch,
    redact: Redactor,
    rejected: Arc<crate::auth::Rejections>,
    mode: CodexOpenMode,
    hooks_gen: Arc<std::sync::atomic::AtomicU64>,
    spawn_hooks_gen: u64,
    hook_trust: super::hook_trust::HookTrust,
    compaction_home: PathBuf,
    async_compaction_latch: Arc<crate::compaction::AsyncCompactionLatch>,
    model_catalog_cache: Arc<crate::catalog_cache::ModelCatalogCache>,
    grants: crate::auth_hygiene::SharedGrantCoordinator,
    warm: Option<Arc<prewarm::Reservation>>,
) -> Result<
    (
        CodexSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    let (strict_mcp_only_tools, bot_api_confined) = mode.parts();
    launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
    // Use the actual launch environment for reset times, including instance overrides.
    let codex_zone = crate::reset_text::codex_time_zone(&launch.env_set);
    let route_env = launch_openai_base_url(&launch);
    let instance_key = spec
        .instance
        .as_ref()
        .map(|t| t.instance_id.as_str().to_string())
        .unwrap_or_else(|| spec.engine.provider_instance_id.as_str().to_string());
    // Invalidate any cached `model_catalog_json` and models whenever a client connects/reconnects.
    let catalog_reconnect_epoch = model_catalog_cache.invalidate_on_reconnect(&instance_key);
    let codex_config = crate::config_merge::read_codex_config_env(
        &launch.env_set,
        &launch.env_remove,
        &launch.env_remove_prefixes,
    )
    .unwrap_or_default();
    let launch_generation = launch_generation(&instance_key);
    let spawned_generation = launch_generation.load(std::sync::atomic::Ordering::Acquire);
    let instance = instance_options(&options, spec.launch());
    let cwd = Path::new(&spec.engine.cwd);
    let (_, settings) = crate::launch_control::split(&instance.extra_args, cwd);
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let mut warm = warm;
    let mut again: Option<Launch> = None;
    let mut repaired = false;
    let (child, conn, inbound, (codex_thread_id, opened_active, native_code_mode), program) = loop {
        let candidate = match again.take() {
            Some(candidate) => candidate,
            None => {
                let Some(mut candidate) = attempts.next() else {
                    unreachable!("first attempt always exists")
                };
                if !settings.is_empty() {
                    let program = &candidate.program;
                    let version = crate::probe::cli_version(&instance, program, cwd, None).await;
                    if crate::launch_control::takes_dedicated_flags(
                        version.ok().flatten().as_deref(),
                    ) {
                        crate::launch_control::dedicated_form(&mut candidate.args, &settings);
                    }
                }
                candidate
            }
        };
        let spawned = std::time::SystemTime::now();
        let spawned_program = SpawnedProgram::read(&launch, &candidate);
        let mut child = if let Some(warm) = warm.take()
            && let Some(child) = warm.take(&spec, &candidate, spawn_hooks_gen).await
        {
            child
        } else {
            match ChildProcess::start(&candidate).await {
                Ok(child) => child,
                Err(error) => {
                    attempts.failed("could not start");
                    // Another program would get the same answer.
                    let is_refused = is_refusal(&error);
                    if !is_refused && attempts.has_more() {
                        continue;
                    }
                    return Err(EngineError::StartFailed(format!(
                        "spawn {}: {}{}",
                        launch.program.display(),
                        launch.spawn_error_detail(&error),
                        attempts.tried_suffix()
                    )));
                }
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.kill_group();
            return Err(EngineError::StartFailed("codex stdio unavailable".into()));
        };
        let (conn, inbound) = Connection::start_with(
            stdin,
            stdout,
            options.tap.clone(),
            options.transport.clone(),
        );
        let init = initialize(&conn, &options).await;
        // Codex opens its logs before it answers.
        child.close_new_logs().await;
        let version = init
            .as_ref()
            .ok()
            .and_then(|answer| answer.get("userAgent")?.as_str())
            .and_then(crate::probe::version_from_user_agent);
        let closed = matches!(init, Err(CallError::Closed));
        let compaction = CompactionContext {
            config_home: &compaction_home,
            launch_args: &candidate.args,
            env_opt_out: crate::compaction::env_async_compaction_opt_out(&candidate),
            instance_key: &instance_key,
            latch: &async_compaction_latch,
            codex_config: &codex_config,
        };
        let opened = match init {
            Ok(initialized) => {
                attempts.started();
                match serves_session(&child, &conn, &spec, &candidate).await {
                    Ok(()) => {
                        open_thread::open_initialized_thread(
                            &conn,
                            initialized,
                            &options,
                            &spec,
                            strict_mcp_only_tools.as_deref(),
                            bot_api_confined,
                            Some(&compaction),
                        )
                        .await
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(("initialize", error.to_string())),
        };
        match opened {
            Ok(opened) => {
                crate::state_volume::clear_volume_issue(&instance_key);
                let generation = (launch_generation, spawned_generation);
                let program = SessionProgram::new(spawned_program, version, &redact, generation);
                break (child, conn, inbound, opened, program);
            }
            Err((stage, error)) => {
                conn.close_input();
                let summary = child.terminate_group().await;
                let mut stderr = child.stderr_tail();
                if closed
                    && !repaired
                    && crate::state_rebuild::after_failed_start(
                        &options, &spec, &candidate, &stderr, spawned,
                    )
                    .await
                {
                    repaired = true;
                    stderr.push_str(crate::state_rebuild::REPAIRED);
                    let thread = spec.thread_id.as_str();
                    let _ = diagnostic_ref(&options, &redact, thread, "start", &stderr);
                    again = Some(candidate);
                    continue;
                }
                session_did_not_open(&spec, closed);
                let brief = crate::state_volume::brief_stderr_cause(&redact, &stderr);
                if closed {
                    attempts.closed(brief.as_ref().map(|(cause, _)| cause.as_str()));
                    if !matches!(brief, Some((_, Some(_)))) && attempts.has_more() {
                        continue;
                    }
                }
                let details =
                    diagnostic_ref(&options, &redact, spec.thread_id.as_str(), "start", &stderr);
                if let Some((_, Some(issue))) = &brief {
                    crate::state_volume::record_volume_issue(&instance_key, issue);
                }
                let exited_nonzero = summary.status.is_some_and(|s| !s.success());
                let stage_error = if closed && exited_nonzero {
                    "exited during startup"
                } else {
                    error.as_str()
                };
                let cause_suffix = match brief {
                    Some((cause, _)) => format!(": {cause}"),
                    None => String::new(),
                };
                let repair = if repaired {
                    format!(" {}", crate::state_rebuild::REPAIRED)
                } else {
                    String::new()
                };
                return Err(EngineError::StartFailed(format!(
                    "Codex could not start ({}): {stage}: {stage_error}{cause_suffix}{details}{repair}{}",
                    status_text(&summary),
                    attempts.tried_suffix()
                )));
            }
        }
    };

    let pgid = child.pid();
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, event_rx) = mpsc::unbounded_channel();
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let goal_delivery = Arc::new(std::sync::Mutex::new(GoalDelivery::default()));
    if let Some(has_native_code_mode) = native_code_mode {
        let _ = events.send(EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source: "codex_config_read".into(),
        });
    }
    let output_redaction =
        crate::output::OutputRedaction::new(&spec.mcp.bearer_token, redact.needles())
            .with_extra_secrets(
                spec.external_mcp_servers.iter().flat_map(
                    goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values,
                ),
            );
    let mut subagents = crate::subagents::Subagents::default();
    subagents.set_default_model(&spec.engine.model_selection.model);
    // Host reclaim reads the driver's [Actor::is_quiet] state.
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let child: SharedChild = Arc::new(tokio::sync::Mutex::new(Some(child)));
    let (force_stop, force_stop_rx) = tokio::sync::watch::channel(None);
    let answered_secrets = AnsweredSecrets::default();
    let (settings_answers, settings_answers_rx) = mpsc::unbounded_channel();
    let terminal_recheck = options.terminal_recheck;
    let native_skills = (strict_mcp_only_tools.is_none() && !bot_api_confined)
        .then(|| native_skills::NativeSkills::new(&options, &spec));
    let (goal_knowledge, goal_ready) = tokio::sync::watch::channel(GoalKnowledge::Pending);
    let grant_binding = grants.bind(&instance_key);
    let mut actor = Actor {
        audio: Default::default(),
        busy: busy.clone(),
        codex_zone,
        rejected,
        instance: instance_key,
        redact: redact.clone(),
        output_redaction: output_redaction.clone(),
        options,
        spec_thread: spec.thread_id.clone(),
        cwd: spec.engine.cwd.clone(),
        additional_workspace_roots: spec
            .engine
            .additional_workspace_roots
            .clone()
            .unwrap_or_default(),
        context: goat_instructions(&spec)
            .and_then(|text| crate::context::additional_context(&text)),
        process_generation: spec.process_generation,
        codex_thread: codex_thread_id.clone(),
        runtime_mode: if bot_api_confined {
            RuntimeMode::ApprovalRequired
        } else {
            spec.engine.runtime_mode.clone()
        },
        child: Arc::clone(&child),
        conn: conn.clone(),
        inbound,
        commands: command_rx,
        internal,
        internal_rx,
        events,
        owned: None,
        settled: VecDeque::new(),
        dispatch: None,
        next_attempt: 0,
        interrupt_pending: false,
        native_running: None,
        // A resumed thread can already be running a turn GOAT does not own; the start guard
        // lists turns before sending (v1 CodexTurnStartGuard.ts:58-73,113-116).
        thread_active: opened_active,
        goal_active: false,
        goal_knowledge,
        goal_revision: 0,
        goal_delivery: Arc::clone(&goal_delivery),
        held_goal: None,
        goal_activating: false,
        goal_activation_stopped: false,
        goal_activation_generation: 0,
        stopped_goal_activations: HashSet::new(),
        goal_pausing: 0,
        next_direct_goal: 0,
        direct_goals: HashMap::new(),
        last_finished_host_turn: None,
        turn_aliases: VecDeque::new(),
        allowance_epoch: 0,
        resume_busy: opened_active,
        status_gen: 0,
        stopped_turns: HashSet::new(),
        usage: Default::default(),
        usage_route: UsageRouteState::Pending,
        subagents,
        early: Vec::new(),
        pending: HashMap::new(),
        allowance: SessionAllowance::default(),
        subagent_allowances: HashMap::new(),
        file_change_kinds: HashMap::new(),
        steers: HashMap::new(),
        next_steer: 0,
        stop_deadline: None,
        late_stops: HashMap::new(),
        late_deferred: HashSet::new(),
        idle_deadline: None,
        // A resumed thread that is still busy is asked once it is quiet.
        terminals: terminal_watch::TerminalWatch::new(terminal_recheck, !opened_active),
        native_code_mode_reported: native_code_mode,
        start_hold: None,
        strict_mcp_only_tools,
        bot_api_confined,
        hook_trust,
        configured_settings: None,
        last_turn_settings: None,
        thread_settings: None,
        settings_answers,
        settings_answers_rx,
        turn_settings_in_flight: 0,
        turn_settings_unsupported: false,
        thread_settings_unsupported: false,
        session_notices: Default::default(),
        answered_secrets: answered_secrets.clone(),
        ended: Arc::clone(&ended),
        force_stop: force_stop_rx,
        catalog_refresh: Default::default(),
        model_catalog_cache,
        catalog_reconnect_epoch,
        rollout_usage: crate::rollout_usage::RolloutUsageTracker::new(
            Some(compaction_home),
            codex_thread_id.clone(),
            spec.resume.is_some(),
        ),
        grant_binding,
        grants,
        exited: false,
    };
    actor.arm_idle();
    actor.publish_busy();
    read_usage(
        actor.conn.clone(),
        actor.internal.clone(),
        actor.usage.generation(),
        actor.cwd.clone(),
        route_env,
    )
    .await;
    read_goal(
        actor.conn.clone(),
        actor.internal.clone(),
        actor.codex_thread.clone(),
        actor.goal_revision,
    )
    .await;
    tokio::spawn(actor.run());
    Ok((
        CodexSession {
            commands,
            busy,
            goal_delivery,
            goal_ready,
            pgid,
            redact,
            output_redaction,
            conn,
            cwd: spec.engine.cwd.clone(),
            thread_id: spec.thread_id.clone(),
            codex_thread_id: codex_thread_id.clone(),
            hooks_gen,
            spawn_hooks_gen,
            program: Some(program),
            ended,
            force_stop,
            child,
            answered_secrets,
            native_skills,
        },
        event_rx,
        EngineRef {
            driver: EngineDriver::Codex,
            id: codex_thread_id,
        },
    ))
}
