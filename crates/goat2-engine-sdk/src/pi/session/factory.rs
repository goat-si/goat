//! Pi launch arguments (skills, plan mode) and the engine factory that starts sessions.
use super::*;

/// Collect repeatable `--skill <dir>` launch arguments for Pi / OmO from host-resolved
/// `SessionSkills`, deduplicating against both `skills.skill_dirs` and any `--skill` flags
/// already present in `existing_args` (already normalized by [resolve_launch_args]) while
/// preserving order.
pub(super) fn collect_pi_skill_args(
    skills: &goat2_engine_api::SessionSkills,
    existing_args: &[String],
) -> Vec<std::ffi::OsString> {
    if existing_args.iter().any(|arg| arg == "--no-skills") {
        return Vec::new();
    }
    let mut canonical_seen: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < existing_args.len() {
        if existing_args[i] == "--skill"
            && let Some(val) = existing_args.get(i + 1)
        {
            if !val.is_empty() {
                let path = PathBuf::from(val);
                let canonical = std::fs::canonicalize(&path).unwrap_or(path);
                if !canonical_seen.iter().any(|existing| existing == &canonical) {
                    canonical_seen.push(canonical);
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }

    let mut out: Vec<std::ffi::OsString> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let duplicate = if skip_if_covered {
            canonical_seen
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_seen.contains(&canonical)
        };
        if !duplicate {
            out.push("--skill".into());
            out.push(dir.as_os_str().to_os_string());
            canonical_seen.push(canonical);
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
    ]
    .into_iter()
    .flatten()
    {
        if let Some(parent) = path.parent() {
            push_dir(parent, true);
        }
    }
    out
}

pub(super) fn mode_key_is_plan(text: &str) -> bool {
    let key: String = text
        .trim()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key == "plan" || key.starts_with("plan") || key.ends_with("plan") || key.contains("planmode")
}

pub(super) fn is_plan_mode_option_id(id: &str) -> bool {
    let key: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        key.as_str(),
        "mode" | "interactionmode" | "permissionmode" | "collaborationmode"
    )
}

pub(super) fn is_plan_engine_config(engine: &goat2_contracts::EngineConfig) -> bool {
    if let Some(mode) = &engine.interaction_mode {
        return !matches!(mode, goat2_contracts::ProviderInteractionMode::Default);
    }
    if matches!(&engine.runtime_mode, RuntimeMode::Unknown(m) if mode_key_is_plan(m)) {
        return true;
    }
    engine.model_selection.options.as_ref().is_some_and(|opts| {
        opts.iter().any(|opt| {
            is_plan_mode_option_id(&opt.id)
                && matches!(
                    &opt.value,
                    ProviderOptionSelectionValue::Text(v) if mode_key_is_plan(v)
                )
        })
    })
}

pub(in crate::pi) fn base_launch(binary: PathBuf) -> Launch {
    Launch::new(binary).without_host_identity()
}

/// Make a one-shot process (probe, text generation, fork) leave as soon as it is idle, whatever
/// the instance's environment says. A session keeps the engine's own limits: cut to 1 ms, its
/// settle hooks and graceful shutdown would not finish.
pub(in crate::pi) fn exit_when_idle(launch: &mut Launch, profile: PiProfile) {
    const LIMITS: [&str; 2] = [
        "SENPI_RPC_HOST_IDLE_EXIT_MS",
        "SENPI_RPC_HOST_EMPTY_EXIT_MS",
    ];
    if matches!(profile, PiProfile::Omo | PiProfile::Mhc) {
        launch
            .env_set
            .retain(|(name, _)| !LIMITS.iter().any(|limit| name == limit));
        launch
            .env_set
            .extend(LIMITS.map(|limit| (limit.into(), "1".into())));
    }
}
#[async_trait]
impl EngineFactory for PiFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// Fork a whole Pi session via a short-lived `--mode rpc --fork <sessionFile>` process in
    /// `target_engine.cwd`, returning the newly created `sessionFile` without starting a turn or
    /// sending any prompt. Any refusal before spawning (foreign driver, turn-level fork request,
    /// invalid args, preflight/spawn failure) or a response pointing back at the source session
    /// returns `EngineError::Unsupported` so portable fork fallback remains safe.
    async fn fork(&self, spec: goat2_engine_api::NativeForkSpec) -> Result<EngineRef, EngineError> {
        if spec.source.driver != self.profile.driver() || spec.source.id.trim().is_empty() {
            return Err(EngineError::Unsupported(format!(
                "fork: the source is not a session of {}",
                self.profile.name()
            )));
        }
        if spec.source_turn.is_some() {
            return Err(EngineError::Unsupported(format!(
                "fork: {} native fork supports whole sessions only",
                self.profile.name()
            )));
        }
        let raw_args = spec
            .target_instance
            .launch
            .as_ref()
            .map(|l| l.args.as_slice())
            .unwrap_or(&[]);
        let args = resolve_launch_args(raw_args, self.profile.name())
            .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?;
        if self.profile == PiProfile::Mhc {
            crate::pi::mhc::reject_reserved_launch_args(&args)
                .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?;
        }
        let binary = spec
            .target_instance
            .launch
            .as_ref()
            .and_then(|l| l.binary.clone())
            .unwrap_or_else(|| self.binary.clone());
        let mut launch = base_launch(binary);
        launch.cwd = Some(PathBuf::from(&spec.target_engine.cwd));
        if let Some(config) = spec.target_instance.launch.as_ref() {
            launch
                .env_set
                .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
        }
        exit_when_idle(&mut launch, self.profile);
        launch.env_set.retain(|(k, _)| {
            let name = k.to_string_lossy();
            !name.starts_with("GOAT_")
                && !name.starts_with("T3CODE_")
                && !goat2_engine_api::process::is_host_runtime_env_key(&name)
                && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        });
        launch
            .env_remove
            .push("GOAT_EXTERNAL_MCP_SERVERS_FILE".into());
        launch.env_remove.push("GOAT_PI_INTERACTION_MODE".into());
        launch.args.extend([
            "--mode".into(),
            "rpc".into(),
            "--fork".into(),
            spec.source.id.clone().into(),
        ]);
        crate::pi::probe::preflight(
            &mut launch,
            self.profile,
            spec.target_instance.launch.as_ref(),
            None,
        )
        .await
        .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?;
        launch.args.extend(args.into_iter().map(Into::into));
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;

        let (mut process, client, inbound) =
            spawn(&launch).map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?;
        let state = client.call(json!({"type": "get_state"})).await;
        client.close_input().await;
        process.shutdown().await;
        drop(inbound);

        let state = state.map_err(|e| {
            EngineError::Transport(format!("fork: {}", call_reason(self.profile.name(), &e)))
        })?;
        let forked_file = state
            .get("sessionFile")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                EngineError::Transport("fork: get_state returned no persisted sessionFile".into())
            })?;
        if forked_file == spec.source.id.trim() {
            return Err(EngineError::Unsupported(format!(
                "fork: {} did not create a distinct forked session file",
                self.profile.name()
            )));
        }
        Ok(EngineRef {
            driver: self.profile.driver(),
            id: forked_file.to_owned(),
        })
    }

    /// P0-01.8: the session's instructions reach Pi only as `--append-system-prompt` in its
    /// launch arguments (and the first prompt's preamble, [PiSession::start_turn_gated]). The
    /// session spawn takes a permit right before it and drops it right after. When PATH has
    /// alternatives a separate, instruction-free check runs first, also checking the gate.
    /// No respawn or restart inside a session. The session keeps the gate.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let args = resolve_launch_args(
            spec.launch().map(|l| l.args.as_slice()).unwrap_or(&[]),
            self.profile.name(),
        )
        .map_err(EngineError::StartFailed)?;
        // Derive pre-compaction policy BEFORE stripping GOAT_* from the child environment.
        let empty_env = std::collections::BTreeMap::new();
        let pre_compaction_policy = PreCompactionPolicy::from_launch(
            &args,
            spec.launch().map(|l| &l.env).unwrap_or(&empty_env),
        );
        let (args, mhc_excluded_tools) = if self.profile == PiProfile::Mhc {
            crate::pi::mhc::reject_reserved_launch_args(&args).map_err(EngineError::StartFailed)?;
            let (args, excluded) =
                crate::pi::mhc::merge_exclude_tools(args, spec.native_subagent_limit);
            (args, Some(excluded))
        } else if self.profile == PiProfile::Omo {
            (omo::launch_args(args), None)
        } else {
            (args, None)
        };
        let binary = spec
            .launch()
            .and_then(|l| l.binary.clone())
            .unwrap_or_else(|| self.binary.clone());
        let mut launch = base_launch(binary);
        launch.cwd = Some(PathBuf::from(&spec.engine.cwd));
        if let Some(config) = spec.launch() {
            launch
                .env_set
                .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
        }
        // A caller-provided environment cannot replace this thread's MCP credentials or its
        // turn gates (v1 mcpInjection.ts:30-44 deletes inherited GOAT_* names, the subagent gate
        // included, and sets its own).
        launch.env_set.retain(|(k, _)| {
            let name = k.to_string_lossy();
            !name.starts_with("GOAT_")
                && !name.starts_with("T3CODE_")
                && !goat2_engine_api::process::is_host_runtime_env_key(&name)
                && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        });
        let cache_dir = match &self.cache_dir {
            Some(path) => path.clone(),
            None => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| {
                EngineError::StartFailed(
                    "HOME is not set; cannot locate the extension cache".into(),
                )
            })?)
            .join(".goat2/cache/pi"),
        };
        let instance_env = spec.launch().map(|l| l.env.clone()).unwrap_or_default();
        // Where the engine expands "~".
        let home = instance_env.get("HOME").map(PathBuf::from);
        let home = home.or_else(goat2_engine_api::home::home_dir);
        let lookup = SpawnedProgram::lookup(&launch);
        // mhc gets GOAT's MCP server and the external ones in its own `--mcp-config` file and
        // enforces GOAT's modes with its permission flags; Pi and OmO load GOAT's extension.
        let mut goat_args: Vec<std::ffi::OsString> = Vec::new();
        let (ext, subagent_gate, mcp_config_file) = if let Some(excluded) = mhc_excluded_tools {
            let config = crate::pi::mhc::mcp_config(&spec.mcp, &spec.external_mcp_servers);
            let file = extension::ExternalMcpConfigFile::create_mhc(&cache_dir, &config)
                .map_err(|e| EngineError::StartFailed(format!("mhc MCP config: {e}")))?;
            goat_args.extend(["--mcp-config".into(), file.path().as_os_str().to_owned()]);
            goat_args.extend(
                crate::pi::mhc::permission_args(
                    &spec.engine.runtime_mode,
                    is_plan_engine_config(&spec.engine),
                )
                .into_iter()
                .map(Into::into),
            );
            goat_args.extend(["--exclude-tools".into(), excluded.into()]);
            (None, None, Some(file))
        } else {
            let ext = extension::materialize_pi_goat_mcp_extension(&cache_dir).map_err(|e| {
                EngineError::StartFailed(format!("{} extension: {e}", self.profile.name()))
            })?;
            let subagent_gate =
                extension::SubagentGate::create(&cache_dir, spec.native_subagent_limit != Some(0))
                    .map_err(|e| {
                        EngineError::StartFailed(format!(
                            "{} subagent gate: {e}",
                            self.profile.name()
                        ))
                    })?;
            let external_mcp_config =
                extension::ExternalMcpConfigFile::create(&cache_dir, &spec.external_mcp_servers)
                    .map_err(|e| {
                        EngineError::StartFailed(format!(
                            "{} external MCP config: {e}",
                            self.profile.name()
                        ))
                    })?;
            goat_args.extend(["--extension".into(), ext.as_os_str().into()]);
            (Some(ext), Some(subagent_gate), external_mcp_config)
        };
        let private_config = mcp_config_file
            .as_ref()
            .filter(|_| self.profile == PiProfile::Mhc);
        let redaction_secrets =
            collect_pi_redaction_secrets(&spec, private_config.map(|file| file.path()));
        // With the private home of the instance and the shared rules.
        let redaction =
            crate::event_redaction::EngineRedaction::from_spec_with(&spec, &redaction_secrets);
        launch
            .env_remove
            .push("GOAT_EXTERNAL_MCP_SERVERS_FILE".into());
        launch.env_remove.push("GOAT_PI_INTERACTION_MODE".into());
        launch.args.extend(["--mode".into(), "rpc".into()]);
        if let Some(reference) = &spec.resume {
            if reference.driver != self.profile.driver() {
                return Err(EngineError::StartFailed(format!(
                    "resume driver does not match {}",
                    self.profile.name()
                )));
            }
            launch
                .args
                .extend(["--session".into(), reference.id.clone().into()]);
        }
        let version =
            crate::pi::probe::preflight(&mut launch, self.profile, spec.launch(), gate.as_deref())
                .await?;
        let skill_args = collect_pi_skill_args(&spec.skills, &args);
        launch.args.extend(args.into_iter().map(Into::into));
        let host_instructions = spec
            .instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref())
            .filter(|p| !p.is_empty());
        let has_host_instructions = host_instructions.is_some();
        // GOAT's instructions name its tools as GOAT serves them and mhc lists them prefixed, so
        // every mhc session gets the note naming them, alone when the host sent no instructions.
        let append_prompt = if self.profile == PiProfile::Mhc {
            Some(crate::pi::mhc::append_system_prompt(host_instructions))
        } else {
            host_instructions.map(str::to_owned)
        };
        if let Some(prompt) = append_prompt {
            launch
                .args
                .extend(["--append-system-prompt".into(), prompt.into()]);
        }
        launch.args.extend(goat_args);
        launch.args.extend(skill_args);
        launch.env_set.extend(
            spec.skills
                .safe_env()
                .into_iter()
                .map(|(k, v)| (k.into(), v.into())),
        );
        if let (Some(ext), Some(subagent_gate)) = (ext, subagent_gate.as_ref()) {
            let mode = match spec.engine.runtime_mode {
                RuntimeMode::Auto if self.profile == PiProfile::Omo => "auto",
                RuntimeMode::ApprovalRequired | RuntimeMode::Auto | RuntimeMode::Unknown(_) => {
                    "approval-required"
                }
                RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
                RuntimeMode::FullAccess => "full-access",
            };
            if has_host_instructions {
                launch
                    .env_set
                    .push(("GOAT_PI_HOST_INSTRUCTIONS".into(), "1".into()));
            }
            launch.env_set.extend([
                ("GOAT_MCP_URL".into(), spec.mcp.url.into()),
                ("GOAT_MCP_BEARER_TOKEN".into(), spec.mcp.bearer_token.into()),
                ("GOAT_PI_PROFILE".into(), self.profile.binary().into()),
                ("GOAT_PI_RUNTIME_MODE".into(), mode.into()),
                ("GOAT_PI_MCP_EXTENSION_PATH".into(), ext.into_os_string()),
                (
                    "GOAT_SUBAGENT_GATE".into(),
                    subagent_gate.path().as_os_str().to_owned(),
                ),
            ]);
            if is_plan_engine_config(&spec.engine) {
                launch
                    .env_set
                    .push(("GOAT_PI_INTERACTION_MODE".into(), "plan".into()));
            }
            if let Some(ref external_mcp) = mcp_config_file {
                launch.env_set.push((
                    "GOAT_EXTERNAL_MCP_SERVERS_FILE".into(),
                    external_mcp.path().as_os_str().to_owned(),
                ));
            }
        }
        let permit = match &gate {
            Some(gate) => Some(gate.acquire().await.map_err(|SendRefused| {
                EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
            })?),
            None => None,
        };
        // PERF-P1-07: a Pi session gets its own memory-limited scope (probes and text generation
        // share spawn() and stay where the host is).
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        let program = SpawnedProgram::new(lookup, launch.program.clone(), version);
        let spawned = spawn(&launch);
        drop(permit);
        let (mut process, client, mut inbound) = spawned?;
        let version_read = program.read_version(instance_env);
        let mut host_capabilities = HashSet::new();
        if self.profile == PiProfile::Omo {
            let plan = is_plan_engine_config(&spec.engine);
            match omo::handshake(&client, &spec.engine.runtime_mode, plan).await {
                Ok(capabilities) => host_capabilities = capabilities,
                Err(error) => {
                    process.shutdown().await;
                    return Err(EngineError::StartFailed(call_reason(
                        self.profile.name(),
                        &error,
                    )));
                }
            }
        }
        let state = match client.call(json!({"type":"get_state"})).await {
            Ok(v) => v,
            Err(e) => {
                process.shutdown().await;
                return Err(EngineError::StartFailed(call_reason(
                    self.profile.name(),
                    &e,
                )));
            }
        };
        let engine_ref = match state.get("sessionFile").and_then(Value::as_str) {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => {
                process.shutdown().await;
                return Err(EngineError::StartFailed(
                    "get_state returned no persisted sessionFile".into(),
                ));
            }
        };
        if let Some(reference) = &spec.resume
            && reference.id != engine_ref
        {
            process.shutdown().await;
            return Err(EngineError::StartFailed(format!(
                "{} resumed a different session file",
                self.profile.name()
            )));
        }
        let mut startup = VecDeque::new();
        while let Ok(event) = inbound.try_recv() {
            match event {
                Inbound::Closed(reason) => {
                    process.shutdown().await;
                    return Err(EngineError::StartFailed(reason));
                }
                event => startup.push_back(event),
            }
        }
        if state.get("isStreaming").and_then(Value::as_bool) == Some(true)
            && !startup.iter().any(|event| matches!(event, Inbound::Record(record) if record.get("type").and_then(Value::as_str) == Some("agent_start")))
        {
            startup.push_front(Inbound::Record(json!({"type":"agent_start"})));
        }
        let baseline_model = state.get("model").and_then(|m| {
            Some((
                m.get("provider")?.as_str()?.to_owned(),
                m.get("id")?.as_str()?.to_owned(),
            ))
        });
        let baseline_thinking = state
            .get("thinkingLevel")
            .and_then(Value::as_str)
            .map(str::to_owned);
        version_read.wait().await;
        let cwd = if std::path::Path::new(&spec.engine.cwd).is_absolute() {
            PathBuf::from(&spec.engine.cwd)
        } else {
            std::env::current_dir()
                .map_err(|e| EngineError::StartFailed(e.to_string()))?
                .join(&spec.engine.cwd)
        };
        let flags = SessionFlags::default();
        let pgid = process.pid();
        let process = Arc::new(Mutex::new(process));
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(StateLock::new(Shared {
            session_file: engine_ref.clone(),
            turn: None,
            last_turn: None,
            unowned: false,
            wake: None,
            requests: HashMap::new(),
            approvals: HashSet::new(),
            custom: CustomAnswers::default(),
            pending_prompts: HashMap::new(),
            steer_inputs: HashMap::new(),
            unread_steers: VecDeque::new(),
            idle_probe: None,
            probe_attempt: 0,
            exited: false,
            process: process.clone(),
            settled: None,
            saw_activity: false,
            agent_running: false,
            command_candidate: false,
            start_user_pending: false,
            compacting: false,
            deferred_failure: None,
            abort_pending: false,
            abort_generation: 0,
            barriers: HashMap::new(),
            goat_gate: false,
            approved_calls: HashSet::new(),
            denied: HashSet::new(),
            background_items: 0,
            owed: EngineState(&state).owed().unwrap_or_default(),
            flags: flags.clone(),
            translator: Translator::new(
                spec.thread_id.clone(),
                engine_ref.clone(),
                self.profile.binary(),
                spec.engine.provider_instance_id.to_string(),
            )
            .with_secrets(redaction_secrets)
            .with_redaction(redaction.clone())
            .with_folders(cwd.clone(), home),
        }));
        tokio::spawn(pump(
            inbound,
            startup,
            Arc::clone(&shared),
            tx.clone(),
            Arc::clone(&client),
        ));
        omo::read_limits(
            &host_capabilities,
            Arc::clone(&shared),
            Arc::clone(&client),
            tx.clone(),
        );
        let provider_instance_id = spec.engine.provider_instance_id.to_string();
        let session = PiSession {
            client,
            process,
            pgid,
            shared,
            flags,
            forced: Default::default(),
            unanswered_reads: AtomicU64::new(0),
            told_dropped_work: Default::default(),
            program,
            redaction,
            events: tx,
            next_turn: AtomicU64::new(1),
            turn_prefix: format!("pi-{}-{}", spec.host_generation, spec.process_generation),
            runtime_mode: spec.engine.runtime_mode,
            interaction_mode: spec
                .engine
                .interaction_mode
                .unwrap_or(goat2_contracts::ProviderInteractionMode::Default),
            preamble: Mutex::new(if spec.resume.is_none() {
                spec.instructions.and_then(|i| i.first_message_preamble)
            } else {
                None
            }),
            gate,
            command_lock: Mutex::new(()),
            baseline_model,
            baseline_thinking,
            service_tier: Mutex::default(),
            profile: self.profile,
            host_capabilities,
            thread_id: spec.thread_id,
            provider_instance_id,
            pre_compaction: Arc::clone(&self.pre_compaction),
            pre_compaction_policy,
            cwd,
            attachments: self.attachments.clone(),
            _subagent_gate: subagent_gate,
            _external_mcp_config: mcp_config_file,
        };
        Ok(EngineHandle {
            session: Box::new(session),
            events: rx,
            engine_ref: EngineRef {
                driver: self.profile.driver(),
                id: engine_ref,
            },
        })
    }
    /// `pi --session <file>` or `omo --session <file>`, on full access only (crate::terminal):
    /// the terminal UI runs without GOAT's approval gate.
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        let unsupported = || EngineError::Unsupported("terminal_resume".into());
        if self.profile == PiProfile::Pi {
            return crate::terminal::pi_launch(&self.binary, target, session, engine);
        }
        if self.profile != PiProfile::Omo
            || session.driver != EngineDriver::Omo
            || engine.runtime_mode != RuntimeMode::FullAccess
        {
            return Err(unsupported());
        }
        let args = target.launch.as_ref().map(|launch| launch.args.as_slice());
        resolve_launch_args(args.unwrap_or(&[]), self.profile.name())
            .map_err(EngineError::StartFailed)?;
        // OmO reopens a session file with the same command line as Pi.
        let session = EngineRef {
            driver: EngineDriver::Pi,
            id: session.id.clone(),
        };
        crate::terminal::pi_launch(&self.binary, target, &session, engine)
    }
    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::for_driver(&self.profile.driver()).expect("Pi capabilities")
    }
    fn screen_approval_identity(&self) -> bool {
        true
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        crate::pi::probe::probe(&self.binary, self.profile, &Default::default())
            .await
            .map(|(probe, ..)| probe)
    }

    async fn checked_program(&self, target: &ProviderTarget) -> Option<PathBuf> {
        let (binary, env) = self.probe_launch(target);
        crate::pi::probe::first_program(&binary, self.profile, &env)
    }

    /// Probe one provider instance with its own binary and environment (the host probes every
    /// instance this way), so a non-default instance's install and sign-in are what it reports.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let (binary, env) = self.probe_launch(target);
        crate::pi::probe::probe(&binary, self.profile, &env)
            .await
            .map(|(probe, ..)| probe)
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        crate::pi::text_generation::generate(self, target, request).await
    }
}
