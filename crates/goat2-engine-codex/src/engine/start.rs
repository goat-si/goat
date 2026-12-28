//! Session start: launch, initialize, external MCP and skill roots, and thread start or resume.

use super::fence::{Purpose, is_refusal, serves_session, session_did_not_open};
use super::*;

/// GOAT's instructions go into Codex's developer instructions (its system slot) on thread/start
/// and thread/resume. Codex has a system slot, so a first-message preamble goes there too.
/// GOAT's instruction text for this session (the host's appended system prompt and first-message
/// preamble), sent as turn/start additionalContext (crate::context).
pub(super) fn goat_instructions(spec: &SessionSpec) -> Option<String> {
    let parts: Vec<&str> = spec
        .instructions
        .iter()
        .flat_map(|i| {
            [
                i.append_system_prompt.as_deref(),
                i.first_message_preamble.as_deref(),
            ]
        })
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// How a Codex thread is opened. Strict MCP keeps one allow-listed GOAT server and is
/// ephemeral. Bot API confinement has zero tools and zero MCP servers, and stays resumable.
#[derive(Clone, Debug)]
pub(super) enum CodexOpenMode {
    Normal,
    StrictMcp(Vec<String>),
    BotApiConfined,
}

impl CodexOpenMode {
    fn parts(&self) -> (Option<Vec<String>>, bool) {
        match self {
            Self::Normal => (None, false),
            Self::StrictMcp(tools) => (Some(tools.clone()), false),
            Self::BotApiConfined => (None, true),
        }
    }
}

pub(super) async fn start_codex_session(
    options: CodexEngineOptions,
    spec: SessionSpec,
    rejected: Arc<crate::auth::Rejections>,
    mode: CodexOpenMode,
    hooks_generations: Arc<crate::hooks::HooksGenerations>,
    async_compaction_latch: Arc<crate::compaction::AsyncCompactionLatch>,
    warm: Option<Arc<prewarm::Reservation>>,
) -> Result<
    (
        CodexSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    let config_home = crate::hooks::resolved_config_home(&options, spec.instance.as_ref());
    let hooks_gen = hooks_generations.counter(&config_home);
    let spawn_hooks_gen = hooks_gen.load(std::sync::atomic::Ordering::Acquire);
    let hook_trust = super::hook_trust::HookTrust::new(hooks_generations, &config_home);
    let (mut launch, redact) = launch_for(&options, &spec, Purpose::Session)?;
    let compaction_home = crate::compaction::resolved_codex_home(&launch, &config_home);
    // B-14: a narrowed skill scope starts its own app-server with the other skills off (a warm
    // one was started without them).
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
        warm,
    )
    .await
    .map_err(|e| redact_error(&redact, e))
}

pub(super) async fn start_session(
    options: CodexEngineOptions,
    spec: SessionSpec,
    rejected: Arc<crate::auth::Rejections>,
    mode: CodexOpenMode,
    hooks_generations: Arc<crate::hooks::HooksGenerations>,
    async_compaction_latch: Arc<crate::compaction::AsyncCompactionLatch>,
    warm: Option<Arc<prewarm::Reservation>>,
) -> Result<EngineHandle, EngineError> {
    let (session, events, engine_ref) = start_codex_session(
        options,
        spec,
        rejected,
        mode,
        hooks_generations,
        async_compaction_latch,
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
    // PERF-P1-07: the session's app-server gets its own memory-limited scope.
    launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
    // The zone this Codex process prints its reset times in: from the launch it really gets
    // (instance environment included), not the factory's options.
    let codex_zone = crate::reset_text::codex_time_zone(&launch.env_set);
    let route_env = launch_openai_base_url(&launch);
    let instance_key = spec
        .instance
        .as_ref()
        .map(|t| t.instance_id.as_str().to_string())
        .unwrap_or_else(|| spec.engine.provider_instance_id.as_str().to_string());
    let launch_generation = launch_generation(&instance_key);
    let spawned_generation = launch_generation.load(std::sync::atomic::Ordering::Acquire);
    let instance = instance_options(&options, spec.launch());
    let cwd = Path::new(&spec.engine.cwd);
    let (_, settings) = crate::launch_control::split(&instance.extra_args, cwd);
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let mut warm = warm;
    // The same program once more, after its damaged database was repaired.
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
        };
        let opened = match init {
            Ok(initialized) => {
                attempts.started();
                match serves_session(&child, &conn, &spec, &candidate).await {
                    Ok(()) => {
                        open_initialized_thread(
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
    // The provider instance the session runs as (its target, else the thread's instance).
    let instance = spec
        .instance
        .as_ref()
        .map(|t| t.instance_id.as_str().to_string())
        .unwrap_or_else(|| spec.engine.provider_instance_id.as_str().to_string());
    let output_redaction =
        crate::output::OutputRedaction::new(&spec.mcp.bearer_token, redact.needles())
            .with_extra_secrets(
                spec.external_mcp_servers.iter().flat_map(
                    goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values,
                ),
            );
    let mut subagents = crate::subagents::Subagents::default();
    subagents.set_default_model(&spec.engine.model_selection.model);
    // Part 4 P4-D: the driver's own busy state ([Actor::is_quiet]), read by the host's idle reclaim.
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
    let actor = Actor {
        audio: Default::default(),
        busy: busy.clone(),
        codex_zone,
        rejected,
        instance,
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
        exited: false,
    };
    let mut actor = actor;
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

/// Extracts `/config/mcp_servers` from a Codex `config/read` response (v1
/// `goatCodexMcpServers.ts:74-81` @ `916b5ccc1b2`).
///
/// - `Ok(Some(map))`: user's `config.mcp_servers` object.
/// - `Ok(None)`: `config` is an object and `mcp_servers` is absent (empty user map).
/// - `Err(())`: `config` is missing/non-object or `mcp_servers` is not an object (fail-safe:
///   skip all external MCP servers).
pub(super) fn extract_codex_user_mcp_servers(
    response: &Value,
) -> Result<Option<&Map<String, Value>>, ()> {
    let Some(config) = response.get("config").and_then(Value::as_object) else {
        return Err(());
    };
    match config.get("mcp_servers") {
        None => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(()),
    }
}

/// Extracts Codex's native Code Mode feature flag from a `config/read` response
/// (`D-2026-12-01-R` §9.5 #4 Layer-1 capability probe).
///
/// Checks, in priority order:
/// - `/config/features/code_mode` (boolean)
/// - `/config/features/codeMode` (boolean)
/// - `/features/code_mode` (boolean)
pub fn extract_codex_native_code_mode(config_read_reply: &Value) -> Option<bool> {
    for pointer in [
        "/config/features/code_mode",
        "/config/features/codeMode",
        "/features/code_mode",
    ] {
        if let Some(flag) = config_read_reply.pointer(pointer).and_then(Value::as_bool) {
            return Some(flag);
        }
    }
    None
}

/// Filters resolved external MCP servers against Codex's user-configured `config.mcp_servers`
/// (v1 `goatCodexMcpServers.ts:82-95` @ `916b5ccc1b2`).
///
/// - `configured == None`: `config/read` failed or returned an unusable shape; fail-safe skips all.
/// - `configured == Some(None)`: user has no `mcp_servers`; keep all non-`"goat"` servers.
/// - `configured == Some(Some(map))`: skip any server whose `provider_name` already exists in `map`
///   (matched case-insensitively).
/// - Always skips blank/dotted names, built-in `"goat"` / `"goat-direct"` (case-insensitive), and
///   duplicate external entries colliding case-insensitively.
pub(super) fn filter_external_mcp_servers(
    servers: &[goat2_engine_api::ResolvedExternalMcpServer],
    configured: Option<Option<&Map<String, Value>>>,
) -> (
    Vec<goat2_engine_api::ResolvedExternalMcpServer>,
    Vec<String>,
) {
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    let mut seen_lower = HashSet::new();
    for server in servers {
        if server.provider_name.trim().is_empty()
            || server.provider_name.contains('.')
            || server
                .provider_name
                .eq_ignore_ascii_case(crate::protocol::client::GOAT_MCP_SERVER)
            || server
                .provider_name
                .eq_ignore_ascii_case(crate::protocol::client::GOAT_DIRECT_MCP_SERVER)
        {
            skipped.push(server.provider_name.clone());
            continue;
        }
        let available = match configured {
            None => false,
            Some(None) => true,
            Some(Some(map)) => !map
                .keys()
                .any(|key| key.eq_ignore_ascii_case(&server.provider_name)),
        };
        if available && seen_lower.insert(server.provider_name.to_ascii_lowercase()) {
            kept.push(server.clone());
        } else {
            skipped.push(server.provider_name.clone());
        }
    }
    (kept, skipped)
}

/// Codex app-server v2 method that registers additional read-only skill root directories
/// (`schema/codex-0.180.0/v2/SkillsExtraRootsSetParams.json`).
pub(super) const SKILLS_EXTRA_ROOTS_SET: &str = "skills/extraRoots/set";

/// Bounded wait for `skills/extraRoots/set` during thread open so an older or stalled server can
/// never block startup indefinitely.
pub(super) const SKILLS_EXTRA_ROOTS_TIMEOUT: Duration = Duration::from_secs(10);

/// Collect deduplicated, existing, absolute skill root directories from `SessionSkills` for
/// Codex's `skills/extraRoots/set` (`SkillsExtraRootsSetParams.extraRoots: AbsolutePathBuf[]`).
///
/// Codex's `readOnly` and `workspaceWrite` sandboxes already allow reading these paths; we
/// deliberately never add skill directories to `writableRoots` so built-in and global skills stay
/// read-only.
pub(super) fn collect_codex_skill_extra_roots(
    skills: &goat2_engine_api::SessionSkills,
) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let mut canonical_roots: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let Ok(absolute) = std::path::absolute(dir) else {
            return;
        };
        let canonical = std::fs::canonicalize(&absolute).unwrap_or_else(|_| absolute.clone());
        let duplicate = if skip_if_covered {
            canonical_roots
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_roots.contains(&canonical)
        };
        if !duplicate {
            roots.push(absolute.to_string_lossy().into_owned());
            canonical_roots.push(canonical);
        }
    };
    for dir in &skills.skill_dirs {
        push_dir(dir, false);
    }
    for path in [
        skills.screen_code_skill_path.as_deref(),
        skills.browser_skill_path.as_deref(),
        skills.computer_use_skill_path.as_deref(),
        skills.phone_use_skill_path.as_deref(),
        skills.code_mode_skill_path.as_deref(),
        skills.artifacts_skill_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(parent) = path.parent() {
            push_dir(parent, true);
        }
    }
    roots
}

pub(super) struct CompactionContext<'a> {
    pub(super) config_home: &'a Path,
    pub(super) launch_args: &'a [OsString],
    pub(super) env_opt_out: bool,
    pub(super) instance_key: &'a str,
    pub(super) latch: &'a crate::compaction::AsyncCompactionLatch,
}

/// initialize, initialized, config/read (when external MCP servers are present),
/// skills/extraRoots/set (when host skill directories are present), thread/start or thread/resume.
#[cfg(test)]
pub(super) async fn open_thread(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized = initialize(conn, options)
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    open_initialized_thread(conn, initialized, options, spec, None, false, None).await
}

#[cfg(test)]
pub(super) async fn open_thread_with_compaction(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    compaction: &CompactionContext<'_>,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized = initialize(conn, options)
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    open_initialized_thread(
        conn,
        initialized,
        options,
        spec,
        None,
        false,
        Some(compaction),
    )
    .await
}

#[cfg(test)]
pub(super) async fn open_thread_bot_api(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized = initialize(conn, options)
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    open_initialized_thread(conn, initialized, options, spec, None, true, None).await
}

pub(super) async fn initialize(
    conn: &Connection,
    options: &CodexEngineOptions,
) -> Result<Value, CallError> {
    conn.request(
        methods::INITIALIZE,
        &InitializeParams::goat(&options.client_version),
    )
    .await
}

async fn open_initialized_thread(
    conn: &Connection,
    initialized: Value,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    strict_mcp_only_tools: Option<&[String]>,
    bot_api_confined: bool,
    compaction: Option<&CompactionContext<'_>>,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    // The Codex version decides which subagent keys it accepts (v1 CodexAdapterV2.ts:951).
    let codex_version = initialized
        .get("userAgent")
        .and_then(Value::as_str)
        .and_then(crate::probe::version_from_user_agent);
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| ("initialized", e.to_string()))?;
    let mut native_code_mode = None;
    let mut config_read_reply: Option<Value> = None;
    let mut disabled_user_mcp_servers = Vec::new();
    let isolate = strict_mcp_only_tools.is_some() || bot_api_confined;
    let external_mcp = if isolate {
        let configured_result = conn
            .request_value(
                methods::CONFIG_READ,
                &json!({ "cwd": spec.engine.cwd, "includeLayers": false }),
            )
            .await
            .map_err(|e| {
                (
                    "config/read",
                    format!("strict MCP sandbox requires reading Codex config: {e}"),
                )
            })?;
        let configured_map = extract_codex_user_mcp_servers(&configured_result).map_err(|()| {
            (
                "config/read",
                "strict MCP sandbox could not inspect user MCP servers".to_owned(),
            )
        })?;
        if let Some(map) = configured_map {
            for key in map.keys() {
                if !key.eq_ignore_ascii_case(crate::protocol::client::GOAT_MCP_SERVER)
                    && !key.eq_ignore_ascii_case(crate::protocol::client::GOAT_DIRECT_MCP_SERVER)
                    && (key.is_empty() || key.contains('.') || key.chars().any(char::is_whitespace))
                {
                    return Err((
                        "config/read",
                        "strict MCP sandbox cannot safely disable user MCP server with dotted/invalid key"
                            .to_owned(),
                    ));
                }
                disabled_user_mcp_servers.push(key.clone());
            }
        }
        Vec::new()
    } else if spec.external_mcp_servers.is_empty() {
        Vec::new()
    } else {
        let configured_result = conn
            .request_value(
                methods::CONFIG_READ,
                &json!({ "cwd": spec.engine.cwd, "includeLayers": false }),
            )
            .await;
        if let Ok(response) = &configured_result {
            native_code_mode = extract_codex_native_code_mode(response);
            config_read_reply = Some(response.clone());
        }
        let configured_map = match &configured_result {
            Ok(response) => extract_codex_user_mcp_servers(response).ok(),
            Err(_) => None,
        };
        let (kept, skipped) =
            filter_external_mcp_servers(&spec.external_mcp_servers, configured_map);
        if !skipped.is_empty()
            && let Some(sink) = &options.diagnostics
        {
            // Log skipped provider names only — never log secret values or raw config bodies.
            let _ = sink(CodexDiagnostic {
                id: diagnostic_id(),
                thread_id: spec.thread_id.to_string(),
                what: "mcp_config",
                text: format!(
                    "GOAT MCP servers skipped (Codex configuration unavailable or name conflict): {}",
                    skipped.join(", ")
                ),
            });
        }
        kept
    };
    let extra_skill_roots = if isolate {
        Vec::new()
    } else {
        collect_codex_skill_extra_roots(&spec.skills)
    };
    if !extra_skill_roots.is_empty() {
        match tokio::time::timeout(
            SKILLS_EXTRA_ROOTS_TIMEOUT,
            conn.request_value(
                SKILLS_EXTRA_ROOTS_SET,
                &json!({ "extraRoots": extra_skill_roots }),
            ),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(CallError::Rpc(_))) => {
                // Older Codex versions may not implement `skills/extraRoots/set`; log a fixed
                // non-path diagnostic and proceed with thread open.
                if let Some(sink) = &options.diagnostics {
                    let _ = sink(CodexDiagnostic {
                        id: diagnostic_id(),
                        thread_id: spec.thread_id.to_string(),
                        what: "skills_config",
                        text: "Codex skills/extraRoots/set skipped (not supported by this Codex version)"
                            .to_string(),
                    });
                }
            }
            Err(_) => {
                if let Some(sink) = &options.diagnostics {
                    let _ = sink(CodexDiagnostic {
                        id: diagnostic_id(),
                        thread_id: spec.thread_id.to_string(),
                        what: "skills_config",
                        text: "Codex skills/extraRoots/set timed out; continuing thread open"
                            .to_string(),
                    });
                }
            }
            Ok(Err(err)) => return Err((SKILLS_EXTRA_ROOTS_SET, err.to_string())),
        }
    }
    if strict_mcp_only_tools.is_none() && !spec.skills.skill_scope.is_all() {
        super::skill_scope::check_scope(conn, spec).await?;
    }
    let async_compaction_config = if !isolate && let Some(ctx) = compaction {
        let overrides = crate::compaction::resolve_user_overrides(
            ctx.config_home,
            Path::new(&spec.engine.cwd),
            ctx.launch_args,
            ctx.env_opt_out,
            config_read_reply.as_ref(),
        );
        crate::compaction::async_compaction_config(
            codex_version.as_deref(),
            &overrides,
            ctx.latch.is_latched_off(ctx.instance_key),
        )
        .config
    } else {
        Map::new()
    };
    let mut thread = ThreadOptions {
        runtime_workspace_roots: spec.engine.additional_workspace_roots.as_ref().map(
            |additional| {
                std::iter::once(spec.engine.cwd.clone())
                    .chain(additional.iter().cloned())
                    .collect()
            },
        ),
        model: Some(spec.engine.model_selection.model.clone()),
        cwd: spec.engine.cwd.clone(),
        approval_policy: bot_api_confined.then(|| "untrusted".to_string()),
        sandbox: bot_api_confined.then(|| "read-only".to_string()),
        // v1 never sets developerInstructions (model-catalog mode text overrides it): GOAT's
        // instructions go with every turn as additionalContext (crate::context).
        developer_instructions: None,
        goat_mcp: (!bot_api_confined)
            .then(|| (spec.mcp.url.clone(), spec.mcp.bearer_token.clone())),
        thread_id: Some(spec.thread_id.to_string()),
        external_mcp,
        native_subagent_limit: if strict_mcp_only_tools.is_some() || bot_api_confined {
            Some(0)
        } else {
            spec.native_subagent_limit
        },
        codex_version,
        async_compaction_config,
        strict_mcp_only_tools: strict_mcp_only_tools.map(<[String]>::to_vec),
        bot_api_confined,
        disabled_user_mcp_servers,
    };
    let opened = match open_thread_rpc(conn, options, spec, &thread).await {
        Ok(opened) => opened,
        Err((_, OpenRpcError::Call(CallError::Rpc(rpc))))
        | Err((
            _,
            OpenRpcError::ActiveWriterForkFailed {
                cause: CallError::Rpc(rpc),
                ..
            },
        )) if !thread.async_compaction_config.is_empty()
            && crate::compaction::is_rejection_error(&rpc.message) =>
        {
            if let Some(ctx) = compaction {
                ctx.latch.latch_off(ctx.instance_key);
            }
            thread.async_compaction_config.clear();
            open_thread_rpc(conn, options, spec, &thread)
                .await
                .map_err(|(stage, e)| format_open_error(stage, e))?
        }
        Err((stage, e)) => return Err(format_open_error(stage, e)),
    };
    if spec
        .external_mcp_servers
        .iter()
        .any(|server| goat2_contracts::google_workspace_connector(&server.name).is_some())
    {
        // Codex can write memories from its threads, and nothing could take a Google Workspace
        // connector's data out of those again. A Codex without this method, or with memories off,
        // changes nothing here, so an error is not one of the session.
        let _ = conn
            .request_value(
                methods::THREAD_MEMORY_MODE_SET,
                &json!({"threadId": opened.thread.id, "mode": "disabled"}),
            )
            .await;
    }
    let active = opened
        .thread
        .status
        .as_ref()
        .is_some_and(ThreadStatusWire::is_active);
    Ok((opened.thread.id, active, native_code_mode))
}

enum OpenRpcError {
    Call(CallError),
    ActiveWriterForkFailed {
        message: &'static str,
        cause: CallError,
    },
    Message(String),
}

async fn open_thread_rpc(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    thread: &ThreadOptions,
) -> Result<ThreadOpenResponse, (&'static str, OpenRpcError)> {
    match &spec.resume {
        Some(engine_ref) => match conn
            .request::<_, ThreadOpenResponse>(
                methods::THREAD_RESUME,
                &thread.resume_params(&engine_ref.id),
            )
            .await
        {
            Ok(resumed) => Ok(resumed),
            Err(CallError::Rpc(rpc))
                if crate::retry::is_model_provider_mismatch(&rpc)
                    || crate::retry::is_active_writer_conflict(&rpc) =>
            {
                let active_writer_msg = crate::retry::active_writer_message(&rpc);
                if let Some(sink) = &options.diagnostics {
                    let text = if active_writer_msg.is_some() {
                        "Codex thread/resume returned an active writer conflict (-32600); falling back to thread/fork to preserve conversation history in a separate writer"
                    } else {
                        "Codex thread/resume returned modelProviderMismatch; falling back to thread/fork to preserve conversation history on the requested model/provider"
                    };
                    let _ = sink(CodexDiagnostic {
                        id: diagnostic_id(),
                        thread_id: spec.thread_id.to_string(),
                        what: "resume_fallback",
                        text: text.to_string(),
                    });
                }
                let forked: ThreadOpenResponse = conn
                    .request(methods::THREAD_FORK, &thread.fork_params(&engine_ref.id))
                    .await
                    .map_err(|e| match active_writer_msg {
                        Some(message) => (
                            "thread/fork",
                            OpenRpcError::ActiveWriterForkFailed { message, cause: e },
                        ),
                        None => ("thread/fork", OpenRpcError::Call(e)),
                    })?;
                if forked.thread.id.trim().is_empty() {
                    let msg = match active_writer_msg {
                        Some(message) => format!(
                            "{message} (automatic fork fallback failed: Codex answered thread/fork without a thread id)"
                        ),
                        None => "Codex answered thread/fork without a thread id".to_string(),
                    };
                    return Err(("thread/fork", OpenRpcError::Message(msg)));
                }
                Ok(forked)
            }
            Err(e) => Err(("thread/resume", OpenRpcError::Call(e))),
        },
        None => conn
            .request::<_, ThreadOpenResponse>(methods::THREAD_START, &thread.start_params())
            .await
            .map_err(|e| ("thread/start", OpenRpcError::Call(e))),
    }
}

fn format_open_error(stage: &'static str, error: OpenRpcError) -> (&'static str, String) {
    match error {
        OpenRpcError::Message(msg) => (stage, msg),
        OpenRpcError::ActiveWriterForkFailed { message, cause } => {
            let text = match &cause {
                CallError::Rpc(rpc) if crate::retry::is_active_writer_conflict(rpc) => {
                    message.to_owned()
                }
                _ => format!("{message} (automatic fork fallback failed: {cause})"),
            };
            (stage, text)
        }
        OpenRpcError::Call(err) if stage == "thread/resume" || stage == "thread/fork" => {
            let msg = match &err {
                CallError::Rpc(rpc) => crate::retry::active_writer_message(rpc)
                    .or_else(|| crate::retry::put_away_message(rpc))
                    .map(str::to_owned)
                    .unwrap_or_else(|| err.to_string()),
                _ => err.to_string(),
            };
            (stage, msg)
        }
        OpenRpcError::Call(err) => (stage, err.to_string()),
    }
}
