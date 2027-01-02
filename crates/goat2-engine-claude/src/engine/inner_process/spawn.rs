//! Claude CLI process launch: preflight, blocking argument construction, gated spawn,
//! boot `initialize`, and MCP server registration.

use super::super::*;

struct SpawnInputs<'a> {
    selected: &'a Arc<LaunchOptions>,
    prepared_cwd: Option<&'a std::path::Path>,
    identity: &'a SessionIdentity,
    model: &'a CompiledModel,
    permission_mode: PermissionMode,
    subagents: SubagentPolicy,
    version: Option<&'a str>,
}

type BuiltLaunch = (
    crate::process::Launch,
    crate::launch::LaunchFolds,
    PermissionMode,
    CompiledModel,
);

impl Inner {
    /// Start (or restart) the CLI, initialize it and attach the GOAT MCP server.
    pub(in crate::engine) async fn spawn(
        self: &Arc<Self>,
        identity: &SessionIdentity,
        model: &CompiledModel,
        permission_mode: PermissionMode,
    ) -> Result<(), String> {
        if self.state.lock().map(|s| s.shutting_down).unwrap_or(true) {
            return Err("Claude is shutting down".into());
        }
        // Only the read-only version check may try another executable. Once
        // selected, this process owns initialize and its frozen instructions.
        let mut selected = self.launch.clone();
        let mut version = crate::probe::preflight(&mut selected).await?;
        // Older or unreadable CLIs ignore the subagent cap, so open without Agent instead
        // (v1 ClaudeAdapterV2.ts:2213-2223, 8970-8974).
        let mut subagents = SubagentPolicy::for_limit(self.subagent_limit);
        if let SubagentPolicy::Cap(_) = subagents {
            if version.is_none() {
                version = crate::probe::session_version(&selected).await;
            }
            if crate::launch::ignores_subagent_cap(version.as_deref()) {
                subagents = SubagentPolicy::Off;
            }
        }
        let selected = Arc::new(selected);
        let prepared_cwd = crate::windows_cwd::prepare(
            self.options.windows_cwd_link_root.as_deref(),
            &self.launch,
            &self.cwd,
        );
        let inputs = SpawnInputs {
            selected: &selected,
            prepared_cwd: prepared_cwd.as_deref(),
            identity,
            model,
            permission_mode,
            subagents,
            version: version.as_deref(),
        };
        for allow_pre_compaction in [true, false] {
            match self.spawn_once(&inputs, allow_pre_compaction).await {
                Ok(()) => return Ok(()),
                Err(SpawnAttemptError::PreCompactionRejected) if allow_pre_compaction => {
                    self.pre_compaction_latch
                        .latch_off(&self.provider_instance_id);
                    tracing::warn!(
                        target: "goat2_engine_claude::engine",
                        thread_id = ?self.thread_id,
                        provider_instance_id = %self.provider_instance_id,
                        "claude-precompaction-flag-rejected-latched-off"
                    );
                    self.kill_process().await;
                    self.bump_generation();
                }
                Err(err) => return Err(err.into_message()),
            }
        }
        Err("Claude rejected precomputeCompactionEnabled".into())
    }

    async fn build_launch_spec(
        self: &Arc<Self>,
        inputs: &SpawnInputs<'_>,
    ) -> Result<BuiltLaunch, SpawnAttemptError> {
        let inner = Arc::clone(self);
        let selected = Arc::clone(inputs.selected);
        let model = inputs.model.clone();
        let identity = inputs.identity.clone();
        let permission_mode = inputs.permission_mode;
        let subagents = inputs.subagents;
        // Run on a blocking worker: project MCP gating can invoke synchronous `git ls-files`.
        tokio::task::spawn_blocking(move || {
            let req = LaunchRequest {
                cwd: &inner.cwd,
                model: &model,
                permission_mode,
                identity: &identity,
                mcp_url: Some(&inner.mcp_url),
                subagents,
            };
            let built = if inner.bot_api_confined {
                crate::launch::build_bot_api_confined_launch(&selected, &req)
            } else if let Some(allowed_tools) = &inner.strict_mcp_only_tools {
                crate::launch::build_strict_mcp_launch(&selected, &req, allowed_tools)
            } else {
                build_launch(&selected, &req)
            };
            built.map(|(launch, folds, effective_mode)| (launch, folds, effective_mode, model))
        })
        .await
        .map_err(|e| SpawnAttemptError::Fatal(format!("launch build task failed: {e}")))?
        .map_err(SpawnAttemptError::Fatal)
    }

    async fn spawn_once(
        self: &Arc<Self>,
        inputs: &SpawnInputs<'_>,
        allow_pre_compaction: bool,
    ) -> Result<(), SpawnAttemptError> {
        // Tag each CLI with a unique marker (and pre-register it when a registry is configured)
        // so detached background jobs can still be swept after exit or a host crash.
        let marker = util::uuid();
        let record = match &self.launch.processes {
            Some(registry) => {
                Some(RecordGuard::new(registry, &marker).map_err(SpawnAttemptError::Fatal)?)
            }
            None => None,
        };
        let (mut launch, folds, effective_mode, model_owned) =
            self.build_launch_spec(inputs).await?;
        let injected_pre_compaction = allow_pre_compaction
            && !self.bot_api_confined
            && self.strict_mcp_only_tools.is_none()
            && crate::pre_compaction::apply_for_session(
                &mut launch,
                &folds.settings,
                &self.cwd,
                &self.provider_instance_id,
                &self.pre_compaction_latch,
                &|n| self.launch_env(n),
            );
        let initialize_first = crate::launch::await_initialize(&mut launch, inputs.version);
        if self.same_turn_resumption_enabled(&folds.settings) {
            resumption::apply_beta_header(&mut launch);
        }
        // Only the child process cwd moves to the Windows junction; project-relative launch
        // files resolved above keep the real project cwd as their base.
        crate::windows_cwd::use_process_cwd(&mut launch, inputs.prepared_cwd);
        if let Some(record) = &record {
            crate::launch::route_tool_commands(
                &mut launch,
                &record.prefix,
                &record.marker,
                &self.launch,
            );
        }
        launch.detached_marker = Some(marker);
        launch.registry = self.launch.processes.clone();
        // The session's CLI runs inside its own memory-limited scope.
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        // Must run after pre-compaction and resumption helpers, which inspect `--settings`.
        crate::fence::finish_args(&mut launch.args);
        let not_started = |error: std::io::Error| {
            SpawnAttemptError::Fatal(format!(
                "could not start {}: {error}",
                self.launch.binary.display()
            ))
        };
        launch.fence = crate::fence::kind(inputs.selected)
            .await
            .map_err(not_started)?;
        // Host preparation can block, so run it before acquiring the send-gate permit.
        let prepared = ChildProcess::prepare(&launch).await.map_err(not_started)?;
        // Hold the send-gate permit across spawn only, then drop it before awaiting anything:
        // a refusal here starts no CLI at all, and instructions go out later in `initialize`.
        let permit = match &self.session_gate {
            Some(gate) => Some(gate.acquire().await.map_err(|SendRefused| {
                SpawnAttemptError::Fatal(SEND_REFUSED_MEMORY_WITHDRAWN.to_string())
            })?),
            None => None,
        };
        let spawned = ChildProcess::spawn_prepared(prepared, &launch);
        drop(permit);
        let mut child = spawned.map_err(not_started)?;
        // From here the child's own sweeps remove the record.
        if let Some(record) = record {
            record.keep();
        }
        let stdin = child
            .take_stdin()
            .ok_or_else(|| SpawnAttemptError::Fatal("claude stdin unavailable".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| SpawnAttemptError::Fatal("claude stdout unavailable".into()))?;
        let generation = self.bump_generation();
        self.pgid.store(child.pid(), Ordering::SeqCst);
        let startup_stderr = child.stderr_handle();
        let mut startup_stderr_closed = child.stderr_closed();
        if let Ok(mut stderr) = self.stderr.lock() {
            *stderr = Some((generation, child.stderr_handle(), child.stderr_closed()));
        }
        let (tx, rx) = mpsc::unbounded_channel::<Outgoing>();
        if let Ok(mut writer) = self.writer.lock() {
            *writer = Some(tx);
        }
        let owner: Weak<Self> = Arc::downgrade(self);
        let hook = self.options.write_hook.clone();
        tokio::spawn(async move {
            if let Some(reason) = write_lines(stdin, rx, hook, initialize_first).await
                && let Some(inner) = owner.upgrade()
            {
                inner.close_process(generation, reason).await;
            }
        });
        {
            // Checked under the process lock: either shutdown sees this process and ends it, or
            // this sees the shutdown and starts nothing.
            let mut slot = self.process.lock().await;
            let admitted = match self.state.lock() {
                Ok(mut state) if !state.shutting_down => {
                    state.permission_mode = effective_mode;
                    state.pinned_mode = folds.permission_mode;
                    state.launch_settings = folds.settings;
                    state.model = model_owned;
                    state.exited = false;
                    state.forget_process_work();
                    state.cli_facts = ClaudeCliFacts::default();
                    state.controls_unconfirmed = false;
                    state.flags_unconfirmed = false;
                    state.stopping = false;
                    state.exit_hint = None;
                    true
                }
                _ => false,
            };
            if !admitted {
                if let Ok(mut writer) = self.writer.lock() {
                    writer.take();
                }
                child.shutdown().await;
                return Err(SpawnAttemptError::Fatal("Claude is shutting down".into()));
            }
            *slot = Some(Process { child, generation });
        }
        let initialized = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let opened = Arc::clone(&initialized);
        let boot_exit = Arc::new(crate::pre_compaction::BootExitPolicy::new(
            injected_pre_compaction,
        ));
        let reader_boot_exit = Arc::clone(&boot_exit);
        let reader = Arc::clone(self);
        tokio::spawn(async move {
            let result = read_bounded_lines(
                stdout,
                MAX_RECORD_BYTES,
                |line| {
                    if !line.trim().is_empty() {
                        reader.on_line(generation, line);
                    }
                },
                |dropped_bytes| {
                    tracing::warn!(
                        target: "goat2_engine_claude::engine",
                        thread_id = ?reader.thread_id,
                        generation,
                        dropped_bytes,
                        max_bytes = MAX_RECORD_BYTES,
                        "discarded oversized Claude stdout line"
                    );
                },
            )
            .await;
            if let Err(error) = result {
                tracing::warn!(
                    target: "goat2_engine_claude::engine",
                    thread_id = ?reader.thread_id,
                    generation,
                    error = %error,
                    "reading Claude stdout failed"
                );
            }
            reader
                .on_eof(
                    generation,
                    opened.load(Ordering::Acquire),
                    &reader_boot_exit,
                )
                .await;
        });

        self.initialize_process(
            &folds.append_system_prompt,
            injected_pre_compaction,
            &startup_stderr,
            &mut startup_stderr_closed,
        )
        .await?;
        initialized.store(true, Ordering::Release);
        if boot_exit.release_after_init() {
            self.finish_eof(generation, true).await;
        }
        if self.bot_api_confined {
            return Ok(());
        }
        self.register_mcp_servers().await
    }

    async fn initialize_process(
        &self,
        folded_append: &[String],
        injected_pre_compaction: bool,
        startup_stderr: &Arc<Mutex<StderrTail>>,
        startup_stderr_closed: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), SpawnAttemptError> {
        let append: Vec<&str> = self
            .append_system_prompt
            .as_deref()
            .into_iter()
            .chain(folded_append.iter().map(String::as_str))
            .collect();
        let mut initialize = Map::new();
        initialize.insert("subtype".into(), json!("initialize"));
        if !append.is_empty() {
            initialize.insert("appendSystemPrompt".into(), json!(append.join("\n\n")));
        }
        // Prompt suggestions are opt-in per session (`initialize.promptSuggestions`).
        if self.prompt_suggestions {
            initialize.insert("promptSuggestions".into(), json!(true));
        }
        // The initialize request carries frozen session instructions under the session send gate.
        if let Err(error) = self
            .control_gated(
                Value::Object(initialize),
                self.options.boot_timeout,
                self.session_gate.clone(),
            )
            .await
        {
            if is_send_refused(&error) {
                return Err(SpawnAttemptError::Fatal(error));
            }
            if injected_pre_compaction
                && crate::pre_compaction::startup_rejected_flag(
                    &error,
                    startup_stderr,
                    startup_stderr_closed,
                    STDERR_DRAIN,
                )
                .await
            {
                return Err(SpawnAttemptError::PreCompactionRejected);
            }
            let cause = startup_stderr
                .lock()
                .ok()
                .and_then(|tail| goat2_engine_api::cli::node_startup_cause(&tail.text()))
                .unwrap_or(error);
            return Err(SpawnAttemptError::Fatal(format!(
                "Claude did not initialize: {cause}"
            )));
        }
        Ok(())
    }

    async fn register_mcp_servers(&self) -> Result<(), SpawnAttemptError> {
        let (servers, requested) = build_mcp_set_servers_payload(
            &self.mcp_url,
            &self.mcp_token,
            self.options.mcp_tool_timeout_ms,
            &self.external_mcp_servers,
        );
        if servers.is_empty() {
            return Ok(());
        }
        // v1 (ClaudeAgentSdkQueryRunner.ts:609-625): log unattached servers by registered name
        // only (errors may echo headers) and count unrecognized keys without printing them; a
        // timeout or process exit fails the session open.
        let mut unknown = 0usize;
        let failed: Vec<String> = match self
            .control(
                json!({"subtype": "mcp_set_servers", "servers": servers}),
                self.options.mcp_registration_timeout,
            )
            .await
        {
            Ok(mut response) => {
                if let Some(Value::Object(errors)) = response.get_mut("errors") {
                    let total = errors.len();
                    let named: Vec<String> = std::mem::take(errors)
                        .into_iter()
                        .map(|(key, _)| key)
                        .filter(|key| requested.iter().any(|r| r == key))
                        .collect();
                    unknown = total - named.len();
                    named
                } else {
                    Vec::new()
                }
            }
            Err(error) if error.starts_with("Control request timeout") => {
                return Err(SpawnAttemptError::Fatal(format!(
                    "Claude did not register the GOAT MCP server: {error}"
                )));
            }
            Err(_)
                if self.state.lock().map(|s| s.exited).unwrap_or(true)
                    || self.writer.lock().map(|w| w.is_none()).unwrap_or(true) =>
            {
                return Err(SpawnAttemptError::Fatal(
                    "Claude exited while registering the GOAT MCP server".into(),
                ));
            }
            // Claude refused the request: every server counts as unavailable.
            Err(_) => requested,
        };
        if !failed.is_empty() || unknown > 0 {
            tracing::warn!(
                target: "goat2_engine_claude::engine",
                thread_id = ?self.thread_id,
                servers = ?failed,
                unknown_servers = unknown,
                "claude-mcp-servers-unavailable"
            );
        }
        Ok(())
    }
}
