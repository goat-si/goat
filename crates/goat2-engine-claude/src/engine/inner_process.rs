//! The Claude CLI process: launch environment, redaction, stdin frames, control requests, spawn, stdout and exit.

use super::*;

impl Inner {
    /// An environment variable as the CLI sees it: the instance env over the inherited one.
    pub(super) fn launch_env(&self, name: &str) -> Option<String> {
        self.launch
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(name).ok())
    }

    /// Where Claude compacts for the current model (v1 resolveAutoCompactWindow, per turn).
    pub(super) fn auto_compact_window(&self) -> Option<u64> {
        let (model, launch_settings) = {
            let state = self.state.lock().ok()?;
            (
                state.model.api_model_id.clone(),
                state.launch_settings.clone(),
            )
        };
        let config_dir = crate::launch::parse::resolve_claude_config_dir(
            &self.launch.env,
            (!self.cwd.is_empty()).then_some(std::path::Path::new(&self.cwd)),
        )?;
        let files = usage::settings_files(&self.cwd, &config_dir);
        usage::resolve_auto_compact_window(&model, &launch_settings, &files, &|name| {
            self.launch_env(name)
        })
    }

    pub(super) fn redact_secrets(&self, text: &str) -> String {
        util::redact_secrets_with_extra(text, &self.mcp_token, &self.extra_secret_needles)
    }

    /// Scrubs session secrets and shared credential rules over every string and object key of a
    /// JSON value (including credential-named JSON keys).
    pub(super) fn redact_value(&self, mut value: Value) -> Value {
        self.tool_redaction.scrub_output_value(&mut value);
        value
    }

    /// Redacts a control-channel JSON response while preserving numeric/boolean metrics whose
    /// keys happen to contain `"token"` (e.g. `rawMaxTokens`, `totalTokens` in `get_context_usage`),
    /// while scrubbing secret-named strings/objects/arrays (`credentials`, `authToken`, `token`,
    /// `apiKey`, etc.), secret-bearing map keys (kept apart via `insert_apart`), and every nested
    /// string value through both session secrets and shared redaction rules.
    pub(super) fn redact_control_response(&self, value: Value) -> Value {
        match value {
            Value::String(text) => {
                let scrubbed = self.tool_redaction.scrub_output_text(&text);
                Value::String(self.redact_secrets(&scrubbed))
            }
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.redact_control_response(item))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (key, val) in map {
                    let next = if goat2_secret_redaction::is_secret_name(&key)
                        && !val.is_null()
                        && !val.is_number()
                        && !val.is_boolean()
                    {
                        Value::from(goat2_secret_redaction::replacement())
                    } else {
                        self.redact_control_response(val)
                    };
                    let clean_key =
                        self.redact_secrets(&self.tool_redaction.scrub_output_text(&key));
                    goat2_secret_redaction::insert_apart(&mut out, clean_key, next);
                }
                Value::Object(out)
            }
            scalar => scalar,
        }
    }

    /// Latest future `resets_at` among exhausted windows cached for this instance.
    pub(super) fn cached_usage_limit_reset_at(&self) -> Option<String> {
        let now_ms = util::now_ms();
        let cache = self.usage_cache.lock().ok()?;
        let entry = cache.get(&self.provider_instance_id)?;
        entry
            .windows
            .iter()
            .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
            .filter_map(|w| {
                let at = w.resets_at.as_ref()?;
                let ms = util::parse_rfc3339_ms(at)?;
                (ms > now_ms).then(|| (ms, at.clone()))
            })
            .max_by_key(|(ms, _)| *ms)
            .map(|(_, at)| at)
    }

    /// Every reason that leaves the driver is redacted: Claude's errors can echo request headers.
    pub(super) fn emit(&self, mut event: EngineEvent) {
        let redact = |text: &mut String| *text = self.redact_secrets(text);
        match &mut event {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            }
            | EngineEvent::Exited { reason }
            | EngineEvent::SteerUpdated {
                status: SteerStatus::Cancelled { reason },
                ..
            } => redact(reason),
            EngineEvent::AuthRequired { message, .. }
            | EngineEvent::UsageLimited { message, .. } => redact(message),
            EngineEvent::ProviderRetry { failure, .. } => {
                redact(&mut failure.message);
                if let Some(code) = failure.code.as_mut() {
                    redact(code);
                }
            }
            _ => {}
        }
        let _ = self.events.send(event);
    }

    pub(super) fn write(&self, frame: &Value) -> bool {
        match self.input() {
            Some(tx) => tx.send(Outgoing::new(frame, None, None)).is_ok(),
            None => false,
        }
    }

    /// Write a frame and wait until it is on Claude's stdin (or the write failed).
    pub(super) async fn deliver(&self, frame: &Value) -> Delivery {
        self.deliver_gated(frame, None).await
    }

    /// The input of the process that runs now.
    pub(super) fn input(&self) -> Option<mpsc::UnboundedSender<Outgoing>> {
        self.writer.lock().map(|w| w.clone()).ok().flatten()
    }

    /// [Self::deliver]; with a gate (P0-01.8) the writer writes the frame only under a permit of
    /// it, and a refusal writes nothing ([Delivery::Refused]).
    pub(super) async fn deliver_gated(
        &self,
        frame: &Value,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Delivery {
        Self::deliver_to(self.input(), frame, gate).await
    }

    /// [Self::deliver_gated] to the process that `input` belongs to, even when another one runs by now.
    pub(super) async fn deliver_to(
        input: Option<mpsc::UnboundedSender<Outgoing>>,
        frame: &Value,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Delivery {
        let Some(tx) = input else {
            return Delivery::NotRunning;
        };
        let (ack, written) = oneshot::channel();
        let queued = tx.send(Outgoing::new(frame, Some(ack), gate)).is_ok();
        // Only the session holds the writer from here: a stop or a reopen that takes it ends the
        // writer task even while this line waits for its permit (it is then never written and
        // answers Closed), instead of keeping the old CLI's input open until the permit comes.
        drop(tx);
        if !queued {
            return Delivery::NotRunning;
        }
        match written.await {
            Ok(Ok(())) => Delivery::Written,
            Ok(Err(WriteError::Refused)) => Delivery::Refused,
            Ok(Err(WriteError::Closed)) => Delivery::NotRunning,
            Ok(Err(WriteError::Failed(error))) => Delivery::Failed(error),
            Err(_) => Delivery::Failed("Claude's input closed before the write".into()),
        }
    }

    pub(super) fn request_id(&self) -> String {
        let n = self.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        let tag = &util::uuid()[..8];
        format!("req_{n}_{tag}")
    }

    /// Send a control request and wait for its answer (R9-R11). A request that timed out or whose
    /// caller stopped waiting is withdrawn with `control_cancel_request` (R13).
    pub(super) async fn control(&self, request: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.request_id();
        self.control_with_id(id, request, timeout).await
    }

    pub(super) async fn control_with_id(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.control_on(id, request, timeout, None).await
    }

    /// [Self::control] whose request carries GOAT memory (P0-01.8): with a gate it is written only
    /// under a permit, and a refusal (nothing written) is [SEND_REFUSED_MEMORY_WITHDRAWN].
    pub(super) async fn control_gated(
        &self,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let id = self.request_id();
        self.control_on(id, request, timeout, gate).await
    }

    pub(super) async fn control_on(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let subtype = request
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or("control")
            .to_string();
        let (tx, rx) = oneshot::channel();
        if let Ok(mut controls) = self.controls.lock() {
            controls.insert(id.clone(), tx);
        }
        let mut withdrawn = WithdrawnControl {
            inner: self,
            id: &id,
            sent: false,
        };
        let frame = protocol::control_request(&id, request);
        let sent = match gate {
            None if self.write(&frame) => Ok(()),
            None => Err("Claude is not running".to_string()),
            // The deadline below starts once the request is written: a gate wait is bounded by
            // the host (the memory pause bound).
            Some(gate) => match self.deliver_gated(&frame, Some(gate)).await {
                Delivery::Written => Ok(()),
                Delivery::Refused => Err(SEND_REFUSED_MEMORY_WITHDRAWN.to_string()),
                Delivery::NotRunning => Err("Claude is not running".to_string()),
                Delivery::Failed(reason) => Err(reason),
            },
        };
        sent?;
        withdrawn.sent = true;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result.map_err(|error| self.redact_secrets(&error)),
            Ok(Err(_)) => Err("Claude exited before answering".to_string()),
            Err(_) => Err(format!("Control request timeout: {subtype}")),
        }
    }

    /// Start (or restart) the CLI, initialize it and attach the GOAT MCP server.
    pub(super) async fn spawn(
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
        // v1 reads the CLI version as each capped process opens (the binary can change); an older
        // or unreadable one ignores the cap, so the process opens without Agent instead
        // (ClaudeAdapterV2.ts:2213-2223, 8970-8974).
        let mut subagents = SubagentPolicy::for_limit(self.subagent_limit);
        if let SubagentPolicy::Cap(_) = subagents {
            if version.is_none() {
                version = crate::probe::session_version(&selected).await;
            }
            if crate::launch::ignores_subagent_cap(version.as_deref()) {
                subagents = SubagentPolicy::Off;
            }
        }
        let prepared_cwd = crate::windows_cwd::prepare(
            self.options.windows_cwd_link_root.as_deref(),
            &self.launch,
            &self.cwd,
        );
        for allow_pre_compaction in [true, false] {
            match self
                .spawn_once(
                    &selected,
                    prepared_cwd.as_deref(),
                    identity,
                    model,
                    permission_mode,
                    subagents,
                    version.as_deref(),
                    allow_pre_compaction,
                )
                .await
            {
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

    #[allow(clippy::too_many_arguments)] // reason: internal spawn helper sharing preflighted launch inputs across single pre-compaction fallback retry
    async fn spawn_once(
        self: &Arc<Self>,
        selected: &LaunchOptions,
        prepared_cwd: Option<&std::path::Path>,
        identity: &SessionIdentity,
        model: &CompiledModel,
        permission_mode: PermissionMode,
        subagents: SubagentPolicy,
        version: Option<&str>,
        allow_pre_compaction: bool,
    ) -> Result<(), SpawnAttemptError> {
        // `#49350` parity: tag each spawned Claude CLI with a unique marker so detached
        // background jobs (`nohup`/`setsid`) are still swept if the CLI exits or stops. With a process
        // registry the launch is recorded before the CLI starts (#5694: the host's reaper or the next host
        // sweeps it after a crash), and its tool commands run through the record's shell prefix (#5684).
        let marker = util::uuid();
        let record = match &self.launch.processes {
            Some(registry) => {
                Some(RecordGuard::new(registry, &marker).map_err(SpawnAttemptError::Fatal)?)
            }
            None => None,
        };
        // Project-relative launch files (`--settings ../settings.json`, MCP trust and tool-search
        // config) keep the project cwd as their base. Only the child process working directory moves
        // to the junction: resolving those files through the alias would make `..` the links folder.
        // Build launch args on a blocking worker because `project_mcp::gate_for_launch` may invoke
        // synchronous `git ls-files` with a bounded wait loop; never stall Tokio async workers.
        let (mut launch, folds, effective_mode) = {
            let selected_owned = selected.clone();
            let cwd_owned = self.cwd.clone();
            let model_owned = model.clone();
            let identity_owned = identity.clone();
            let mcp_url_owned = self.mcp_url.clone();
            let bot_api_confined = self.bot_api_confined;
            let strict_tools = self.strict_mcp_only_tools.clone();
            tokio::task::spawn_blocking(move || {
                let req = LaunchRequest {
                    cwd: &cwd_owned,
                    model: &model_owned,
                    permission_mode,
                    identity: &identity_owned,
                    mcp_url: Some(&mcp_url_owned),
                    subagents,
                };
                if bot_api_confined {
                    crate::launch::build_bot_api_confined_launch(&selected_owned, &req)
                } else if let Some(allowed_tools) = &strict_tools {
                    crate::launch::build_strict_mcp_launch(&selected_owned, &req, allowed_tools)
                } else {
                    build_launch(&selected_owned, &req)
                }
            })
            .await
            .map_err(|e| SpawnAttemptError::Fatal(format!("launch build task failed: {e}")))?
            .map_err(SpawnAttemptError::Fatal)?
        };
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
        let initialize_first = crate::launch::await_initialize(&mut launch, version);
        if self.same_turn_resumption_enabled(&folds.settings) {
            resumption::apply_beta_header(&mut launch);
        }
        crate::windows_cwd::use_process_cwd(&mut launch, prepared_cwd);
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
        // PERF-P1-07: the session's CLI gets its own memory-limited scope.
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        // After both functions above, which look for `--settings` at the end.
        crate::fence::finish_args(&mut launch.args);
        let not_started = |error: std::io::Error| {
            SpawnAttemptError::Fatal(format!(
                "could not start {}: {error}",
                self.launch.binary.display()
            ))
        };
        launch.fence = crate::fence::kind(selected).await.map_err(not_started)?;
        // The host's answer can take a while, so it comes before the permit.
        let prepared = (ChildProcess::prepare(&launch).await).map_err(not_started)?;
        // P0-01.8: the session's instructions go out in `initialize` below, under the session's
        // gate; argv carries none of them. This check right before the spawn means a start or
        // reopen refused here starts no CLI at all. The permit is held across the spawn only and
        // dropped before anything awaits (a second permit is never asked for while one is held).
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
                    state.launch_settings = folds.settings.clone();
                    state.model = model.clone();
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

        let mut append: Vec<String> = Vec::new();
        append.extend(self.append_system_prompt.clone());
        append.extend(folds.append_system_prompt.iter().cloned());
        let mut initialize = Map::new();
        initialize.insert("subtype".into(), json!("initialize"));
        if !append.is_empty() {
            initialize.insert("appendSystemPrompt".into(), json!(append.join("\n\n")));
        }
        // The SDK's switch for `prompt_suggestion` messages after each turn (the CLI's
        // `--prompt-suggestions` in print mode); off by default, so only a session that asked.
        if self.prompt_suggestions {
            initialize.insert("promptSuggestions".into(), json!(true));
        }
        // P0-01.8: the request that carries the session's instructions (frozen memory included),
        // written only under a permit of the session's gate.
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
                    &startup_stderr,
                    &mut startup_stderr_closed,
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
        initialized.store(true, Ordering::Release);
        if boot_exit.release_after_init() {
            self.finish_eof(generation, true).await;
        }
        if self.bot_api_confined {
            return Ok(());
        }
        let (servers, requested) = build_mcp_set_servers_payload(
            &self.mcp_url,
            &self.mcp_token,
            self.options.mcp_tool_timeout_ms,
            &self.external_mcp_servers,
        );
        if !servers.is_empty() {
            // v1 (ClaudeAgentSdkQueryRunner.ts:609-625): servers Claude could not attach are
            // logged by name only, as errors can echo headers, and the session carries on; the
            // deadline fails the open. A Claude that is gone fails it too.
            // Only names GOAT registered are logged; any other key Claude reports (it could hold
            // header text) is counted, never printed.
            let mut unknown = 0usize;
            let failed: Vec<String> = match self
                .control(
                    json!({"subtype": "mcp_set_servers", "servers": servers}),
                    self.options.mcp_registration_timeout,
                )
                .await
            {
                Ok(response) => {
                    let keys: Vec<String> = response
                        .get("errors")
                        .and_then(Value::as_object)
                        .map(|errors| errors.keys().cloned().collect())
                        .unwrap_or_default();
                    let named: Vec<String> = keys
                        .iter()
                        .filter(|key| requested.iter().any(|r| r == key.as_str()))
                        .cloned()
                        .collect();
                    unknown = keys.len() - named.len();
                    named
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
                Err(_) => requested.clone(),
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
        }
        Ok(())
    }

    pub(super) async fn kill_process(&self) {
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Some(mut process) = self.process.lock().await.take() {
            process.child.shutdown().await;
        }
    }

    pub(super) fn on_line(self: &Arc<Self>, generation: u64, line: &str) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        if let Some(hook) = &self.options.frame_hook {
            hook(generation, line);
        }
        let _gate = self.frame_gate.lock();
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let Ok(frame) = protocol::parse_line(line) else {
            return;
        };
        match frame {
            Inbound::ControlResponse { request_id, result } => {
                // A refused interrupt is undone before any later frame is read, so the turn's own
                // result decides its outcome; a result held for this answer is applied now.
                if let Ok(mut state) = self.state.lock()
                    && let Some((id, turn_id)) = state.interrupt_request.take()
                {
                    if id != request_id {
                        state.interrupt_request = Some((id, turn_id));
                    } else if let Some(turn) = state.turn.as_mut()
                        && turn.id == turn_id
                    {
                        if result.is_err() {
                            turn.interrupted = false;
                        }
                        if let Some(held) = turn.held_for_interrupt.take() {
                            self.on_result(&mut state, &held);
                        }
                    }
                }
                let waiter = self
                    .controls
                    .lock()
                    .ok()
                    .and_then(|mut controls| controls.remove(&request_id));
                if let Some(waiter) = waiter {
                    let _ = waiter.send(result);
                }
            }
            Inbound::ControlRequest {
                request_id,
                request,
            } => self.on_control_request(&request_id, &request),
            Inbound::ControlCancel { request_id } => {
                let removed = self
                    .state
                    .lock()
                    .map(|mut state| state.take_pending(&request_id).is_some())
                    .unwrap_or(false);
                if removed {
                    self.emit(EngineEvent::RequestClosed { key: request_id });
                }
            }
            Inbound::KeepAlive => {}
            Inbound::Message(message) => {
                let mut end = false;
                if let Ok(mut state) = self.state.lock() {
                    self.on_message(&mut state, &message);
                    self.watch_workflow_reports(&mut state);
                    end = self.stop_empty_thinking(&mut state);
                }
                if end {
                    let inner = Arc::clone(self);
                    tokio::spawn(async move { inner.end_process(generation).await });
                }
            }
        }
    }

    pub(super) async fn on_eof(
        &self,
        generation: u64,
        initialized: bool,
        boot_exit: &crate::pre_compaction::BootExitPolicy,
    ) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        if boot_exit.try_hold_eof() {
            if let Ok(mut controls) = self.controls.lock() {
                controls.clear();
            }
            self.reap(generation).await;
            return;
        }
        self.finish_eof(generation, initialized).await;
    }

    async fn finish_eof(&self, generation: u64, initialized: bool) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let source = self.stderr.lock().ok().and_then(|s| {
            s.as_ref()
                .filter(|(g, _, _)| *g == generation)
                .map(|(_, tail, closed)| (Arc::clone(tail), closed.clone()))
        });
        let stderr = match source {
            Some((tail, mut closed)) => {
                // stdout and stderr close together; read the reason only once stderr is drained.
                let _ = tokio::time::timeout(STDERR_DRAIN, closed.wait_for(|done| *done)).await;
                tail.lock().map(|t| t.text()).unwrap_or_default()
            }
            None => String::new(),
        };
        let last = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_string();
        let reason = if !initialized {
            goat2_engine_api::cli::node_startup_cause(&stderr)
                .map(|cause| format!("Claude exited: {cause}"))
                .unwrap_or_else(|| "Claude exited".into())
        } else if last.is_empty() {
            "Claude exited".to_string()
        } else {
            format!(
                "Claude exited: {}",
                items::truncate(&self.redact_secrets(&last), 500)
            )
        };
        let exited = self.settle_exit(Some(generation), &reason);
        // Reap the leader and end its group before saying nothing more follows. A shutdown or
        // close holding the process finishes its own stop first.
        self.reap(generation).await;
        if let Some(reason) = exited {
            self.emit(EngineEvent::Exited { reason });
        }
    }

    /// The one exit settlement (idempotent): stop writing, fail waiting controls and steers,
    /// close open requests, settle the active turn and end retained background subagents.
    /// Returns the `Exited` reason when this call settled, None when the session had already.
    /// `generation` names the process whose exit this is; an older one never touches the
    /// session that replaced it. The check and every change happen under the state lock, which
    /// also guards each generation bump.
    pub(super) fn settle_exit(&self, generation: Option<u64>, observed: &str) -> Option<String> {
        let mut state = self.state.lock().ok()?;
        if generation.is_some_and(|g| g != self.generation.load(Ordering::SeqCst)) {
            return None;
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Ok(mut controls) = self.controls.lock() {
            controls.clear();
        }
        if state.exited {
            return None;
        }
        state.exited = true;
        let reason = if state.shutting_down {
            "shutdown".to_string()
        } else {
            state
                .exit_hint
                .clone()
                .unwrap_or_else(|| observed.to_string())
        };
        state.session_requests.clear();
        for (key, _) in state.pending.drain() {
            self.emit(EngineEvent::RequestClosed { key });
        }
        // A waiting steer has no verdict, and the exit does not show Claude left it unread: its
        // `steer` call answers Unknown. One whose write never landed answers from its failed
        // delivery (Declined when Claude was not running).
        state.steer_waiters.clear();
        // A wake the host has not run is gone with the process.
        if let Some(wake) = state.wake.take() {
            self.emit(EngineEvent::ContinuationWithdrawn { key: wake.key });
        }
        let stopping = state.stopping || state.shutting_down;
        if !stopping {
            self.end_unstarted_resumption(&mut state);
            self.end_unstarted_follow_up(&mut state);
        }
        if let Some(turn) = state.turn.as_mut() {
            turn.resumption.restore_stitch(&mut turn.held_text);
        }
        self.flush_text(&mut state, AssistantMessagePhase::Commentary);
        if let Some(mut turn) = state.turn.take() {
            let tools_status = if turn.interrupted || stopping {
                TurnItemStatus::Interrupted
            } else {
                TurnItemStatus::Failed
            };
            self.end_open_tools(&mut state, &mut turn, tools_status);
            let steers = std::mem::take(&mut turn.steers);
            self.end_steers(&turn.id, steers, &mut state.steer_waiters, &reason);
            if turn.confirmed {
                let outcome = if turn.interrupted || stopping {
                    TurnOutcome::Interrupted
                } else if turn.billing_failure {
                    let code = if turn.billing_spend_limit {
                        goat2_engine_api::AccountErrorCode::SpendLimit
                    } else {
                        goat2_engine_api::AccountErrorCode::BillingRequired
                    };
                    self.emit(EngineEvent::AccountSignal {
                        signal: goat2_engine_api::AccountSignal::of(code),
                    });
                    TurnOutcome::Failed {
                        reason: results::billing_guidance().to_owned(),
                    }
                } else {
                    if turn.usage_limit && !turn.usage_limit_emitted {
                        let reset_at = turn
                            .usage_limit_reset_at
                            .clone()
                            .or_else(|| self.cached_usage_limit_reset_at());
                        let signal = self.with_account_window(
                            goat2_engine_api::AccountSignal::usage_limit(reset_at.as_deref()),
                        );
                        self.emit(EngineEvent::UsageLimited {
                            turn_id: Some(turn.id.clone()),
                            message: "Claude API rate limit reached. Try again later.".to_owned(),
                            reset_at,
                        });
                        self.emit(EngineEvent::AccountSignal { signal });
                    }
                    TurnOutcome::Failed {
                        reason: reason.clone(),
                    }
                };
                self.emit(EngineEvent::TurnFinished {
                    turn_id: turn.id,
                    outcome,
                });
            }
        }
        let status = if stopping {
            TurnItemStatus::Interrupted
        } else {
            TurnItemStatus::Failed
        };
        let mut background: Vec<(String, BackgroundSubagent)> =
            state.async_subagents.drain().collect();
        background.sort_by(|a, b| a.0.cmp(&b.0));
        for (tool_use_id, subagent) in background {
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: Some(subagent.turn_id.clone()),
                subagent_id: tool_use_id.clone(),
                status: status.clone(),
                title: None,
                progress: None,
                detail: None,
            });
            let body = self.subagent_body(&mut state, &tool_use_id, &subagent.call, None);
            let mut item = self.item(
                &mut state,
                &subagent.turn_id,
                &tool_use_id,
                Some(&tool_use_id),
                status.clone(),
                body,
            );
            subagent.call.keep_start(&mut item);
            self.complete(&mut state, &subagent.turn_id, item, Some(&tool_use_id));
        }
        self.interrupt_workflows(&mut state, stopping, &reason);
        // Background commands and subagents die with the process.
        state.forget_process_work();
        drop(state);
        self.settled.notify_waiters();
        self.lifecycle_known.notify_waiters();
        Some(reason)
    }

    /// Whether this CLI reports `command_lifecycle`, waiting (up to the steer deadline) for the
    /// first frame after the turn's prompt if it has not shown it yet. Unknown when the turn
    /// ends or the deadline passes first.
    pub(super) async fn known_lifecycle(&self, turn_id: &str) -> Lifecycle {
        let decided = tokio::time::timeout(self.options.steer_ack_timeout, async {
            loop {
                let known = self.lifecycle_known.notified();
                tokio::pin!(known);
                known.as_mut().enable();
                let (lifecycle, active) = match self.state.lock() {
                    Ok(state) => (
                        state.lifecycle,
                        state.turn.as_ref().is_some_and(|t| t.id == turn_id),
                    ),
                    Err(_) => return Lifecycle::Unknown,
                };
                if lifecycle != Lifecycle::Unknown || !active {
                    return lifecycle;
                }
                known.await;
            }
        })
        .await;
        decided.unwrap_or(Lifecycle::Unknown)
    }

    /// Whether this live session still has process-bound background work running (`#49438` parity).
    pub(super) fn has_pending_background_work(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.exited {
            return false;
        }
        self.settle_overdue_workflows(&mut state);
        state.holds_background_work()
    }

    /// [Self::bump_generation], unless background work runs (then None, nothing changes).
    pub(super) fn bump_generation_unless_background(&self) -> Option<u64> {
        let _gate = self.frame_gate.lock();
        let mut state = self.state.lock().ok()?;
        self.settle_overdue_workflows(&mut state);
        if state.holds_background_work() {
            return None;
        }
        self.settle_replaced(&mut state);
        Some(self.generation.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// The next process generation, taken under the state lock so an exit settlement sees either
    /// the old generation with the old session or the new one. The replaced process settles nothing
    /// when it exits, so what it leaves is settled here.
    pub(super) fn bump_generation(&self) -> u64 {
        let _gate = self.frame_gate.lock();
        let mut state = self.state.lock();
        if let Ok(state) = state.as_mut() {
            self.settle_replaced(state);
        }
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Wait for and end the process of `generation` (leader and group), if it is still held.
    pub(super) async fn reap(&self, generation: u64) {
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.shutdown().await;
        }
    }

    /// Stop the process of `generation` now (TERM, then KILL after the grace): a broken stdin, or
    /// the close after an interrupt (v1 `interruptUnlessClosed` closes the query). The reader's
    /// EOF then settles the session.
    pub(super) async fn close_process(&self, generation: u64, reason: String) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if generation != self.generation.load(Ordering::SeqCst) {
                return;
            }
            self.begin_close(&mut state, reason);
        }
        self.end_process(generation).await;
    }

    /// Settles that this process ends, and why: from here nothing is written to it.
    pub(super) fn begin_close(&self, state: &mut State, reason: String) {
        if state.exit_hint.is_none() {
            state.exit_hint = Some(reason);
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
    }

    pub(super) async fn end_process(&self, generation: u64) {
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.terminate_group().await;
        }
    }
}
