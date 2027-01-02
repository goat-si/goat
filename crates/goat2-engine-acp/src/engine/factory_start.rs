//! `AcpEngineFactory` session start: launch, handshake gate and the session wiring.

use std::sync::{MutexGuard, PoisonError};

use super::*;

#[path = "preflight_cache.rs"]
mod preflight_cache;
use self::preflight_cache::{
    capture_candidates, evict_preflight_winner, lookup_preflight_winner, preflight_cache_key,
    store_preflight_winner,
};

/// Locks a value of the starting session that is only ever replaced or taken as a whole (why the
/// agent ended, the shutdown signal), so a panic elsewhere never leaves half of one.
fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The additional workspace folders in which auto-accept edits applies, resolved once at the start:
/// a link the folder was named through can later lead elsewhere without taking the grant along. A
/// folder that cannot be resolved now is left out, so edits in it ask. The agent is told all of them.
async fn writable_extra_roots(
    configured: Option<&Vec<String>>,
    deadline: tokio::time::Instant,
) -> Vec<String> {
    let configured = configured.cloned().unwrap_or_default();
    if configured.is_empty() {
        return Vec::new();
    }
    // Off the runtime: a stalled drive answers late or never.
    let resolved = tokio::task::spawn_blocking(move || {
        configured
            .iter()
            .map(std::path::Path::new)
            .filter(|path| path.is_absolute())
            .filter_map(|path| std::fs::canonicalize(path).ok())
            .filter(|path| path.is_dir())
            .filter_map(|path| path.into_os_string().into_string().ok())
            .collect()
    });
    match tokio::time::timeout_at(deadline, resolved).await {
        Ok(Ok(roots)) => roots,
        _ => Vec::new(),
    }
}

#[derive(serde::Deserialize)]
struct PromptRpcResponseProbe {
    id: Option<Value>,
    method: Option<serde::de::IgnoredAny>,
    result: Option<Value>,
    error: Option<serde::de::IgnoredAny>,
}

/// Inspects a JSON-RPC stdout line for a top-level `session/prompt` response without treating
/// nested `"method"` fields inside `error.data` / `result` as notifications.
/// Returns `Some((serialized_rpc_id, succeeded))` when the line is a JSON-RPC response.
pub(super) fn probe_prompt_rpc_response(line: &str) -> Option<(String, PromptAnswer)> {
    let probe: PromptRpcResponseProbe = serde_json::from_str(line).ok()?;
    if probe.method.is_some() || (probe.result.is_none() && probe.error.is_none()) {
        return None;
    }
    let rpc_id = serde_json::to_string(probe.id.as_ref()?).ok()?;
    let answer = match &probe.result {
        Some(result) if probe.error.is_none() => {
            let stop = result
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or("end_turn");
            if stop != "cancelled" && unfinished_stop_message(stop).is_none() {
                PromptAnswer::Succeeded
            } else {
                PromptAnswer::Unfinished
            }
        }
        _ => PromptAnswer::Refused,
    };
    Some((rpc_id, answer))
}

impl AcpEngineFactory {
    /// [EngineFactory::start] returning the concrete [AcpSession].
    pub async fn start_acp(&self, spec: SessionSpec) -> Result<StartedAcp, EngineError> {
        self.for_target(spec.instance.as_ref())?
            .start_inner(spec)
            .await
            .map_err(|failure| failure.error)
    }

    /// [Self::start_acp], keeping what a probe needs when the start fails.
    pub(crate) async fn start_inner(&self, spec: SessionSpec) -> Result<StartedAcp, StartFailure> {
        self.start_inner_gated(spec, None).await
    }

    /// [Self::start_inner] for a session whose instructions carry GOAT memory (P0-01.8): a start
    /// the gate already refuses starts no process (NotAllowed(SEND_REFUSED)); the session/new,
    /// load or resume that carries the instructions (each retry too) is written only under a
    /// permit of `session_gate`, and the session keeps it for a first prompt that carries them.
    pub(crate) async fn start_inner_gated(
        &self,
        spec: SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
    ) -> Result<StartedAcp, StartFailure> {
        let launch = launch_for(self.flavor.as_ref(), &spec)?;
        let deadline = tokio::time::Instant::now() + self.timeouts.request;
        let candidates = launch.program_candidates();
        let candidates: Vec<PathBuf> = if self.only_looks() {
            goat2_engine_api::macos_asks::for_a_check(candidates).collect()
        } else {
            candidates.collect()
        };
        let alternatives = candidates.len() > 1;
        if alternatives && let Some(check) = self.credential_free_launch(&launch, &spec) {
            // Reuse a verified preflight winner when the ordered candidate prefix and scrubbed
            // launch environment are unchanged on disk, avoiding a double-spawn on every start.
            let cache_key = preflight_cache_key(self.flavor.driver(), &launch, &check, &candidates);
            if let Some(cached_program) = lookup_preflight_winner(cache_key, &candidates) {
                let mut result = self
                    .start_from_path(
                        &spec,
                        session_gate,
                        launch,
                        deadline,
                        std::iter::once(cached_program),
                    )
                    .await;
                if let Err(failure) = &mut result {
                    evict_preflight_winner(cache_key);
                    failure.retryable = false;
                }
                return result;
            }
            // Initialize with metadata only. Hand the real environment to one
            // verified program, once, even if its credentialed launch dies.
            let before_stamps = capture_candidates(&candidates);
            let run = Arc::new(crate::sign_in::SignInRun::new(
                crate::sign_in::SignInAction::Discover,
            ));
            let probe = self
                .clone()
                .for_text_generation()
                .with_sign_in(Arc::clone(&run));
            let checked = Box::pin(probe.start_from_path(
                &spec,
                session_gate.clone(),
                check,
                deadline,
                candidates.iter().cloned(),
            ))
            .await;
            let Some(program) = run.program.get() else {
                return checked;
            };
            store_preflight_winner(cache_key, &candidates, &before_stamps, program);
            let mut result = self
                .start_from_path(
                    &spec,
                    session_gate,
                    launch,
                    deadline,
                    std::iter::once(program.clone()),
                )
                .await;
            if let Err(failure) = &mut result {
                evict_preflight_winner(cache_key);
                failure.retryable = false;
            }
            return result;
        }
        self.start_from_path(
            &spec,
            session_gate,
            launch,
            deadline,
            candidates.into_iter(),
        )
        .await
    }

    /// Whether GOAT starts the agent only to look at it. A person asks for a session, a sign-in and a sign-out.
    fn only_looks(&self) -> bool {
        let looks = |run: &Arc<crate::sign_in::SignInRun>| {
            matches!(run.action(), crate::sign_in::SignInAction::Discover)
        };
        self.probe && !self.text_generation && self.sign_in.as_ref().is_none_or(looks)
    }

    /// When credentials or the GOAT bridge are present, a launch for metadata
    /// discovery cannot inherit those values or a fresh sign-in response.
    fn credential_free_launch(&self, launch: &Launch, spec: &SessionSpec) -> Option<Launch> {
        let mut sensitive = self.probe_config.sensitive_env.clone();
        if let Some(keys) = self
            .sign_in
            .as_ref()
            .and_then(|run| run.credential_names.get())
        {
            sensitive.extend(keys.iter().cloned());
        }
        let env = launch.child_environment().into_iter().collect();
        let clean = crate::probe::support::version_environment(&env, &sensitive);
        if spec.mcp.url.is_empty() && env.keys().all(|key| clean.contains_key(key)) {
            return None;
        }
        let mut check = launch.clone();
        check.remove_env([crate::process::REMOVE_INHERITED.to_owned()]);
        check.env_set = clean
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        Some(check)
    }

    async fn start_from_path(
        &self,
        spec: &SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
        launch: Launch,
        deadline: tokio::time::Instant,
        candidates: impl Iterator<Item = PathBuf>,
    ) -> Result<StartedAcp, StartFailure> {
        let mut candidates = candidates.peekable();
        let search_path = launch.program.file_name() == Some(launch.program.as_os_str());
        // Each candidate owns a fresh transport, process group and event stream. Only
        // initialize (client metadata) may have been sent when advancing to the next.
        while let Some(program) = candidates.next() {
            let mut attempt = launch.clone();
            attempt.program = program.clone();
            let mut result = self
                .start_candidate(spec, session_gate.clone(), attempt, deadline, search_path)
                .await;
            let Err(failure) = &mut result else {
                return result;
            };
            failure.program = Some(program);
            if !failure.try_next_program
                || candidates.peek().is_none()
                || tokio::time::Instant::now() >= deadline
            {
                return result;
            }
            if let Some(run) = &self.sign_in {
                run.discard_initialize_failure();
            }
        }
        Err(EngineError::Unavailable(launch.missing_program_message()).into())
    }

    async fn start_candidate(
        &self,
        spec: &SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
        mut launch: Launch,
        deadline: tokio::time::Instant,
        search_path: bool,
    ) -> Result<StartedAcp, StartFailure> {
        let flavor = Arc::clone(&self.flavor);
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        // A sign-in run keeps the inherited values that look secret out of its failures and
        // links (P2-B fix round 3).
        if let Some(run) = &self.sign_in {
            run.keep_launch_secrets(launch.child_environment());
        }
        let agent_env = AgentEnv {
            set: launch
                .env_set
                .iter()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            removed: launch
                .env_remove
                .iter()
                .map(|k| k.to_string_lossy().into_owned())
                .collect(),
            removed_prefixes: launch.env_remove_prefixes.clone(),
        };
        let mut extra_secrets: Vec<String> = spec
            .external_mcp_servers
            .iter()
            .flat_map(goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values)
            .map(str::to_owned)
            .collect();
        if !spec.mcp.bearer_token.is_empty() {
            extra_secrets.push(crate::mcp::authorization(spec));
            if spec.mcp.bearer_token.len() >= 8 {
                extra_secrets.push(spec.mcp.bearer_token.clone());
            }
        }
        if let Some(password) = spec
            .instance
            .as_ref()
            .and_then(|i| i.server_password.as_deref())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            extra_secrets.push(password.to_owned());
        }
        for (key, value) in &launch.env_set {
            if key == "ASIDE_API_TOKEN" {
                let val = value.to_string_lossy();
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    extra_secrets.push(trimmed.to_owned());
                }
            }
        }
        for (key, value) in launch.child_environment() {
            if key == "ASIDE_API_TOKEN" {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    extra_secrets.push(trimmed.to_owned());
                }
            }
        }
        extra_secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        extra_secrets.dedup();

        let tool_redaction = Arc::new(
            crate::tool_redaction::ToolRedaction::new(
                &spec.mcp.bearer_token,
                spec.instance.as_ref().and_then(|i| i.home.as_deref()),
            )
            .with_extra_secrets(extra_secrets.iter().map(String::as_str)),
        );
        let mut state = State::default();
        state.subagents.configure(
            spec.thread_id.clone(),
            flavor.driver(),
            spec.engine.provider_instance_id.as_str(),
        );
        state.subagents.set_redaction(Arc::clone(&tool_redaction));

        // v1 adapter.ts:368-382: a session's client terminals start from the agent's environment.
        let terminals =
            (!self.probe && !self.text_generation && self.strict_mcp_only_tools.is_none())
                .then(|| flavor.client_terminals())
                .flatten()
                .map(|options| {
                    let terminals = crate::client_terminals::ClientTerminals::new(
                        options,
                        spec.engine.cwd.clone(),
                        crate::client_terminals::TerminalEnvironment {
                            set: terminal_variables(&agent_env.set),
                            removed: agent_env.removed.clone(),
                            removed_prefixes: agent_env.removed_prefixes.clone(),
                        },
                    );
                    match self.tool_output_sink.clone() {
                        Some(sink) => terminals.with_output_files(
                            spec.thread_id.clone(),
                            sink,
                            Arc::clone(&tool_redaction),
                        ),
                        None => terminals,
                    }
                });
        let mut skill_read_roots = collect_skill_read_roots(&spec.skills);
        if let Some(threads) = self.threads_dir.as_ref().filter(|_| !self.text_generation) {
            // Resolved at each read, so the folder may come later.
            let thread = threads.join(spec.thread_id.as_str());
            skill_read_roots.push(goat2_engine_api::output_cap::spill_dir(&thread));
        }
        let extra_roots =
            writable_extra_roots(spec.engine.additional_workspace_roots.as_ref(), deadline).await;
        let shared = Arc::new(Shared {
            flavor: Arc::clone(&flavor),
            goat_turn: Mutex::default(),
            provider_instance_key: spec.engine.provider_instance_id.to_string(),
            thread_id: spec.thread_id.clone(),
            provider_instance_id: spec.engine.provider_instance_id.clone(),
            provider_catalog_epoch: spec.provider_catalog_epoch,
            events: events_tx,
            state: Mutex::new(state),
            wake_gate: Mutex::new(()),
            policy: Mutex::new(RuntimePolicy {
                runtime_mode: spec.engine.runtime_mode.clone(),
                cwd: Some(spec.engine.cwd.clone()),
                // Only the folders the person added: `RuntimePolicy.extra_roots` governs write
                // confinement in `AutoAcceptEdits` (`mutation_stays_in_workspace`). Host skill
                // roots are strictly read-only and live in `Shared.skill_read_roots` for
                // `fs/read_text_file` instead.
                extra_roots,
            }),
            session_id: OnceLock::new(),
            init: OnceLock::new(),
            conn: OnceLock::new(),
            child: tokio::sync::Mutex::new(None),
            pgid: OnceLock::new(),
            killer: OnceLock::new(),
            transport_failure: Mutex::new(None),
            closing: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            teardown_done: watch::channel(false).0,
            force_requested: AtomicBool::new(false),
            force_stop_notify: tokio::sync::Notify::new(),
            setup_mcp_servers: Mutex::new(Vec::new()),
            setup_additional_directories: Mutex::new(Vec::new()),
            loading_session: AtomicBool::new(false),
            any_turn_started: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            timeouts: self.timeouts.clone(),
            resolver: self.resolver.clone(),
            attachment_files: Mutex::new(Vec::new()),
            skill_read_roots,
            shutdown_tx: Mutex::new(None),
            advertised: watch::channel(0).0,
            mcp_over_acp: OnceLock::new(),
            probe: self.probe,
            suppress_instance_notifications: self.suppress_instance_notifications,
            text_generation: self.text_generation,
            url_auth: self.url_auth.clone(),
            url_auth_waits: Mutex::new(Vec::new()),
            last_stderr: Mutex::new(String::new()),
            last_exit: Mutex::new(None),
            agent_env,
            terminals,
            execute_grants: Mutex::new(ExecuteGrants::default()),
            deferred_finalize: self.deferred_finalize,
            background_command_hold: self.background_command_hold,
            idle_turn_settlement: (!self.probe)
                .then(|| {
                    self.idle_turn_settlement
                        .unwrap_or_else(|| flavor.idle_turn_settlement())
                })
                .flatten(),
            transcript_settlement: (!self.probe && !self.text_generation)
                .then(|| {
                    self.transcript_settlement
                        .unwrap_or_else(|| flavor.transcript_settlement())
                })
                .flatten(),
            subagent_idle_watch: (!self.probe && !self.text_generation)
                .then(|| {
                    self.subagent_idle_watch
                        .unwrap_or_else(|| flavor.subagent_idle_watch())
                })
                .flatten(),
            cwd: spec.engine.cwd.clone(),
            workspace_root: goat2_engine_api::tool_media::PinnedRoot::pin(std::path::Path::new(
                &spec.engine.cwd,
            )),
            program: launch.program.clone(),
            tool_redaction,
            extra_secrets: extra_secrets.clone(),
            launch_nonce: launch_nonce(),
            gated: Arc::default(),
            session_gate: session_gate.clone(),
            send_refused: AtomicBool::new(false),
            program_status_check: flavor.session_program_status_check(spec),
            strict_mcp_only_tools: self.strict_mcp_only_tools.clone(),
            fork_points: Arc::clone(&self.fork_points),
            idle_reclaimed: Arc::clone(&self.idle_reclaimed),
            held_requests: Arc::clone(&self.held_requests),
            read_interjects: Mutex::default(),
            desktop_control: self.desktop_control.clone(),
        });

        // Even a malformed response, client request or auth URL makes this an
        // agent interaction. Never replay it on a different executable.
        let interacted = Arc::new(AtomicBool::new(false));
        let stderr_hook = {
            let interacted = Arc::clone(&interacted);
            let weak = Arc::downgrade(&shared);
            let flavor = Arc::clone(&flavor);
            let sign_in = self.sign_in.clone();
            Arc::new(move |line: &str| {
                // A sign-in run watches for a sign-in link while `authenticate` runs.
                if let Some(run) = &sign_in {
                    run.stderr_line(line);
                }
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let event = flavor.stderr_line_with_secrets(line, &shared.extra_secrets);
                if event == StderrLine::Ignore {
                    if shared.init.get().is_none() {
                        let lower = line.to_ascii_lowercase();
                        if [
                            "authentication required",
                            "unauthorized",
                            "not logged in",
                            "not authenticated",
                            "login required",
                            "sign in required",
                            "invalid api key",
                        ]
                        .iter()
                        .any(|hint| lower.contains(hint))
                        {
                            interacted.store(true, Ordering::Relaxed);
                        }
                    }
                    return;
                }
                interacted.store(true, Ordering::Relaxed);
                match event {
                    StderrLine::Ignore => {}
                    StderrLine::AuthUrl(url) => shared.auth_required(Some(url), None),
                    StderrLine::Fail(message) => {
                        let safe =
                            crate::stderr::sanitize_error_text(&message, &shared.extra_secrets);
                        shared.fail_process(safe);
                    }
                    StderrLine::FailAndRetire(message) => {
                        let session_id = shared.session_id();
                        if !session_id.is_empty() {
                            shared.flavor.retire_session(&session_id);
                        }
                        let safe =
                            crate::stderr::sanitize_error_text(&message, &shared.extra_secrets);
                        shared.fail_process(safe);
                    }
                }
            }) as crate::process::StderrHook
        };
        // Wire the live session's GOAT MCP endpoint and `acp-mcp-call` launcher into the spawned
        // ACP process environment (never argv, never probes/text-gen/sign-in, and kept out of
        // `agent_env` / `ClientTerminals`).
        if !self.probe
            && !self.text_generation
            && self.sign_in.is_none()
            && !spec.mcp.url.is_empty()
        {
            let mut set_env = |key: &str, value: String| {
                launch.env_set.retain(|(k, _)| k != key);
                launch.env_set.push((key.into(), value.into()));
            };
            set_env(crate::mcp::BRIDGE_ENDPOINT_ENV, spec.mcp.url.clone());
            set_env(
                crate::mcp::BRIDGE_AUTHORIZATION_ENV,
                crate::mcp::authorization(spec),
            );
            if let Some(bridge) = self.mcp_bridge.as_ref()
                && bridge.args.is_empty()
            {
                set_env(
                    crate::mcp::BRIDGE_CALL_ENV,
                    bridge.program.to_string_lossy().into_owned(),
                );
            }
        }
        // The launch carries no memory; this only keeps a start the gate already refuses from
        // starting an agent (the permit is dropped right after the check).
        if let Some(gate) = &session_gate
            && gate.acquire().await.is_err()
        {
            return Err(StartFailure::new(refused(), None, events_rx));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(EngineError::StartFailed("ACP initialize timed out".into()).into());
        }
        // PERF-P1-07: a session's agent gets its own memory-limited scope; probes, text
        // generation and sign-in stay where the host is.
        if !self.probe && !self.text_generation && self.sign_in.is_none() {
            launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        }
        let mut child =
            ChildProcess::spawn_with_stderr_and_secrets(&launch, Some(stderr_hook), extra_secrets)
                .map_err(|e| {
                    let homes = crate::stderr::home_directories();
                    let mut failure = StartFailure::from(EngineError::Unavailable(
                        launch.spawn_error_message(&e, &homes),
                    ));
                    failure.try_next_program = true;
                    failure
                })?;
        // Commands the agent runs through terminal/create share its scope and budget, once the
        // agent is placed (in the background; the start does not wait for it).
        if let Some(terminals) = shared.terminals.clone() {
            let placement = child.memory_placement().watcher();
            tokio::spawn(async move {
                if let Some(scope) = placement.wait().await {
                    terminals.set_agent_scope(scope);
                }
            });
        }
        if let Ok(pgid) = i32::try_from(child.pid()) {
            let _ = shared.pgid.set(pgid);
        }
        let _ = shared.killer.set(child.killer());
        let stdin = child
            .take_stdin()
            .ok_or_else(|| EngineError::StartFailed("no stdin".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| EngineError::StartFailed("no stdout".into()))?;
        *shared.child.lock().await = Some(child);

        // Transport: newline-delimited JSON with the flavor looking at every stdout line first.
        // P0-01.8: one writer task owns stdin; gated requests wait there for their permit while
        // other lines keep going (crate::send_gate).
        let (writer_tx, writer_rx) = mpsc::unbounded_channel();
        let invalid_id_writer = writer_tx.clone();
        tokio::spawn(crate::send_gate::write_lines(
            stdin,
            writer_rx,
            Arc::clone(&shared.gated),
            self.write_hook.clone(),
        ));
        let outgoing = crate::send_gate::sink(writer_tx, Arc::clone(&shared.gated));
        let incoming = {
            let interacted = Arc::clone(&interacted);
            let weak = Arc::downgrade(&shared);
            let flavor = Arc::clone(&flavor);
            let reader = tokio::io::BufReader::new(stdout);
            futures::stream::unfold(reader, move |mut reader| {
                let interacted = Arc::clone(&interacted);
                let weak = weak.clone();
                let flavor = Arc::clone(&flavor);
                let invalid_id_writer = invalid_id_writer.clone();
                async move {
                    loop {
                        let line = match read_frame(&mut reader).await {
                            Ok(Some(line)) => line,
                            Ok(None) => return None,
                            Err(error) => {
                                if error.kind() == std::io::ErrorKind::InvalidData
                                    && let Some(shared) = weak.upgrade()
                                {
                                    *locked(&shared.transport_failure) = Some(error.to_string());
                                }
                                return Some((Err(error), reader));
                            }
                        };
                        let line = line.trim_end_matches(['\r', '\n']).to_owned();
                        if line.trim().is_empty() {
                            continue;
                        }
                        interacted.store(true, Ordering::Relaxed);
                        match flavor.stdout_line(&line) {
                            StdoutLine::Json => {
                                if line.trim_start().starts_with('{') {
                                    // Reject ACP v2 numeric JSON-RPC request IDs outside IEEE-754
                                    // safe-integer range before handler dispatch, returning -32600
                                    // (`Invalid Request`) with `id: null`.
                                    if let Some(shared) = weak.upgrade() {
                                        let enforce_v2_safe_ids = shared.init.get().map_or(
                                            flavor.offered_protocol_version() >= 2,
                                            |init| init.protocol_version >= 2,
                                        );
                                        if enforce_v2_safe_ids
                                            && wire_safety::check_inbound_v2_request_id(&line)
                                                == wire_safety::RequestIdCheck::UnsafeNumericId
                                        {
                                            let (ack, _written) = oneshot::channel();
                                            let _ = invalid_id_writer.send(
                                                crate::send_gate::Out::Plain {
                                                    line: wire_safety::invalid_request_id_error_line(),
                                                    ack,
                                                },
                                            );
                                            continue;
                                        }
                                        // Record `session/prompt` JSON-RPC responses in strict wire
                                        // order before subsequent `session/update` notifications run.
                                        if let Some((rpc_id, answer)) =
                                            probe_prompt_rpc_response(&line)
                                            && let Some(turn) =
                                                shared.state.lock().expect("state").turn.as_mut()
                                        {
                                            turn.note_prompt_response_by_rpc_id(&rpc_id, answer);
                                        }
                                    }
                                    return Some((Ok(line), reader));
                                }
                                // Not JSON-RPC (a log line): v1 drops these before decoding.
                            }
                            StdoutLine::Drop => {}
                            StdoutLine::AuthUrl(url) => {
                                if let Some(shared) = weak.upgrade() {
                                    shared.auth_required(Some(url), None);
                                }
                            }
                            StdoutLine::Fail(message) => {
                                if let Some(shared) = weak.upgrade() {
                                    *locked(&shared.transport_failure) = Some(message.clone());
                                }
                                return Some((Err(std::io::Error::other(message)), reader));
                            }
                        }
                    }
                }
            })
        };
        let transport = Lines::new(Box::pin(outgoing), Box::pin(incoming));

        let (conn_tx, conn_rx) = oneshot::channel::<Conn>();
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        *locked(&shared.shutdown_tx) = Some(shutdown_tx);
        let notif_shared = Arc::downgrade(&shared);
        let req_shared = Arc::downgrade(&shared);
        // Raw builder (no version guard): GOAT offers ACP v2 as GOAT 1 did and speaks whichever
        // version the agent answers; a `.v1()` connection rewrites `initialize` to version 1.
        let builder = agent_client_protocol::Builder::new(Client)
            .name("goat")
            .on_receive_notification(
                async move |message: UntypedMessage, _cx| {
                    if let Some(shared) = notif_shared.upgrade() {
                        let (method, params) = message.into_parts();
                        shared.on_notification(&method, params);
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |message: UntypedMessage, responder: ValueResponder, _cx| {
                    match req_shared.upgrade() {
                        Some(shared) => {
                            let (method, params) = message.into_parts();
                            shared.on_request(&method, params, responder);
                            Ok(())
                        }
                        None => responder
                            .respond_with_error(agent_client_protocol::Error::internal_error()),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            );
        let exit_shared = Arc::downgrade(&shared);
        tokio::spawn(async move {
            let result = builder
                .connect_with(transport, async move |cx: Conn| {
                    let _ = conn_tx.send(cx.clone());
                    tokio::select! {
                        _ = shutdown_rx => {}
                        _ = cx.incoming_closed() => {}
                    }
                    Ok(())
                })
                .await;
            if let Some(shared) = exit_shared.upgrade() {
                if shared.stopping.swap(true, Ordering::SeqCst) {
                    return;
                }
                if let Some(bridge) = shared.mcp_over_acp.get() {
                    bridge.dispose().await;
                }
                let stderr = match shared.child.lock().await.as_ref() {
                    Some(child) => {
                        child.wait_stderr_closed(Duration::from_secs(2)).await;
                        child.stderr_tail()
                    }
                    None => String::new(),
                };
                // Kept for a handshake that fails because of this exit (sanitized already).
                *locked(&shared.last_stderr) = stderr.clone();
                let exit_summary = if let Some(mut child) = shared.child.lock().await.take() {
                    Some(child.shutdown().await)
                } else {
                    None
                };
                let exit_label = exit_summary
                    .as_ref()
                    .and_then(|summary| summary.status)
                    .map(|status| status.to_string());
                *locked(&shared.last_exit) = exit_label.clone();
                let reason = match (result, exit_label) {
                    (Ok(()), Some(status)) => format!("the agent exited ({status})"),
                    (Ok(()), None) => "the agent closed its connection".to_owned(),
                    (Err(error), Some(status)) => {
                        format!("connection failed ({status}): {error}")
                    }
                    (Err(error), None) => format!("connection failed: {error}"),
                };
                let tail = stderr.lines().last().unwrap_or_default().to_owned();
                shared.on_exit(if tail.is_empty() {
                    reason
                } else {
                    format!("{reason} ({tail})")
                });
                shared.teardown_done.send_replace(true);
            }
        });
        let classify = |mut failure: StartFailure| {
            if shared.init.get().is_some() || tokio::time::Instant::now() >= deadline {
                failure.retryable = false;
                return failure;
            }
            if interacted.load(Ordering::Relaxed)
                || !shared
                    .transport_failure
                    .lock()
                    .is_ok_and(|failure| failure.is_none())
                || !shared
                    .killer
                    .get()
                    .is_some_and(|child| child.exited_before_signal())
            {
                return failure;
            }
            failure.try_next_program = true;
            // Do not append a failed PATH shim's stderr to the surfaced error. For
            // explicit agents retain the existing non-Node exit diagnostics.
            let cause = goat2_engine_api::cli::node_startup_cause(
                &shared.last_stderr.lock().unwrap_or_else(|e| e.into_inner()),
            );
            if search_path || cause.is_some() {
                let status = shared
                    .last_exit
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .unwrap_or_default();
                let mut message = format!("agent exited before initialize completed ({status})");
                if let Some(cause) = cause {
                    message.push('\n');
                    message.push_str(&cause);
                }
                failure.error = EngineError::StartFailed(message);
            }
            failure
        };
        let conn = match conn_rx.await {
            Ok(conn) => conn,
            Err(_) => {
                shared.stop("start failed".into()).await;
                let exit_status = locked(&shared.last_exit).clone();
                let tail = locked(&shared.last_stderr).clone();
                let detail = match exit_status {
                    Some(status) => {
                        format!("agent exited before initialize completed ({status})")
                    }
                    None => "ACP connection did not open".to_owned(),
                };
                let message = if tail.is_empty() {
                    detail
                } else {
                    format!("{detail}\n{tail}")
                };
                let failure = StartFailure::new(
                    EngineError::StartFailed(crate::stderr::redact_extra_secrets(
                        &message,
                        &shared.extra_secrets,
                    )),
                    None,
                    events_rx,
                )
                .retryable(true);
                return Err(classify(failure));
            }
        };
        let _ = shared.conn.set(conn);

        match self.handshake(&shared, spec, deadline).await {
            Ok(engine_ref) => Ok(StartedAcp {
                session: AcpSession {
                    shared: Arc::clone(&shared),
                },
                events: events_rx,
                engine_ref,
            }),
            Err(failure) => {
                shared.stop("start failed".into()).await;
                let start = StartFailure::new(failure.error, shared.init.get().cloned(), events_rx)
                    .retryable(failure.retryable);
                Err(classify(start))
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "startup_path_tests.rs"]
mod startup_path_tests;

/// The agent's variables for the commands it runs in GOAT's terminals. Only Devin uses them. XDG_DATA_HOME names the folder of the Devin
/// account's sign-in, and every program that follows it would keep its own data there. Commands keep the person's own value.
fn terminal_variables(agent: &[(String, String)]) -> Vec<(String, String)> {
    let own = |name: &str| goat2_engine_api::process::env_name_matches(name, "XDG_DATA_HOME");
    (agent.iter())
        .filter(|(name, _)| !own(name))
        .cloned()
        .collect()
}

#[cfg(test)]
mod terminal_variable_tests {
    use super::terminal_variables;

    #[test]
    fn a_command_does_not_get_the_folder_of_the_accounts_sign_in() {
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let agent = [
            pair("XDG_DATA_HOME", "/accounts/devin-b/data"),
            pair("PATH", "/bin"),
        ];
        assert_eq!(terminal_variables(&agent), [pair("PATH", "/bin")]);
    }
}
