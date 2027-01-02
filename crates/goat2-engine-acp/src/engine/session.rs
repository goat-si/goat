//! [AcpSession]: hard kill, turn start and the other controls behind [EngineSession].

use super::*;

impl AcpSession {
    /// The actual launch selected by the handshake, including a followed npm shim's spelling.
    pub(crate) fn launch_program(&self) -> &std::path::Path {
        &self.shared.program
    }

    /// Kill the agent's whole process group now, without the graceful stop (a bounded check ran
    /// out of time while it cleaned up). Needs no `child` lock: the connection's exit path can
    /// hold it while it waits for the agent's stderr to close.
    pub(crate) fn kill_now(&self) {
        if let Some(killer) = self.shared.killer.get() {
            killer.kill();
        }
    }

    /// Share the underlying session handle (used to restore probe state on cancellation).
    pub(crate) fn clone_session(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }

    /// What `initialize` reported.
    pub fn initialize_info(&self) -> InitializeInfo {
        self.shared.init.get().cloned().unwrap_or_default()
    }

    /// The session setup with the latest config options and modes.
    pub fn session_setup(&self) -> SessionSetup {
        let state = self.shared.state();
        let mut setup = state.setup.clone();
        setup.config_options = state.config_options.clone();
        setup.modes = state.modes.clone();
        setup
    }

    /// The latest `available_commands_update` list, if the agent sent one.
    pub fn available_commands(&self) -> Option<Vec<Value>> {
        self.shared.state().available_commands.clone()
    }

    /// Rewind an ACP v2 session to `cursor_id`, pruning post-cursor children/descendants or
    /// triggering full replay (`replayFrom: { type: "start" }`) on `-32602`.
    pub async fn rewind_session(&self, cursor_id: &str) -> Result<RewindOutcome, EngineError> {
        self.shared.rewind_session(cursor_id).await
    }

    /// Active background work items tracked on this session.
    pub fn active_background_work(&self) -> Vec<BackgroundWorkItem> {
        self.shared.active_background_work()
    }

    /// Fetch the current ACP quota snapshot via `quota/status` when advertised.
    pub async fn quota_status(&self) -> Result<Option<QuotaSnapshot>, EngineError> {
        self.shared.fetch_quota_status().await
    }

    /// Latest cached ACP quota snapshot from `quota/status` or `quota/status_update`.
    pub fn quota_snapshot(&self) -> Option<QuotaSnapshot> {
        self.shared.state().quota_snapshot.clone()
    }

    /// Backfill a subagent's working directory from `thread/read` without clobbering
    /// `reasoning_effort`.
    pub async fn backfill_subagent_cwd(
        &self,
        child_session_id: &str,
    ) -> Result<Option<String>, EngineError> {
        self.shared.backfill_subagent_cwd(child_session_id).await
    }

    /// Live advertised Aside-native skills so the host skips redundant `<goat_skill>` body
    /// injection for them while still injecting non-Aside skills normally.
    pub(super) async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        const ASIDE_NATIVE_SKILL_WAIT: Duration = Duration::from_secs(4);
        if self.shared.flavor.engine_driver() != goat2_contracts::EngineDriver::Aside
            || self.shared.strict_mcp_only_tools.is_some()
        {
            return Ok(None);
        }
        if self.shared.state().available_commands.is_none()
            && !self.shared.exited.load(Ordering::SeqCst)
            && !self.shared.closing.load(Ordering::SeqCst)
            && self.shared.conn.get().is_some()
        {
            let mut advertised = self.shared.advertised.subscribe();
            let mut teardown = self.shared.teardown_done.subscribe();
            let _ = tokio::time::timeout(ASIDE_NATIVE_SKILL_WAIT, async {
                loop {
                    if self.shared.state().available_commands.is_some()
                        || *teardown.borrow()
                        || self.shared.exited.load(Ordering::SeqCst)
                        || self.shared.closing.load(Ordering::SeqCst)
                    {
                        break;
                    }
                    tokio::select! {
                        changed = advertised.changed() => {
                            if changed.is_err() {
                                break;
                            }
                        }
                        done = teardown.changed() => {
                            if done.is_err() || *teardown.borrow() {
                                break;
                            }
                        }
                    }
                }
            })
            .await;
        }
        let Some(commands) = self.available_commands() else {
            return Ok(None);
        };
        let advertised = crate::probe::registry::normalize_registry_commands(&commands);
        let mut seen = HashSet::new();
        let mut skills = Vec::new();
        for skill in advertised.skills {
            let lower = skill.name.to_ascii_lowercase();
            if lower.starts_with(goat2_contracts::GOAT_SKILL_NAME_PREFIX) {
                continue;
            }
            let path = PathBuf::from(skill.path);
            if seen.insert(skill.name.clone()) {
                skills.push(goat2_engine_api::NativeSkill {
                    name: skill.name,
                    path: path.clone(),
                    user_invocation_only: false,
                });
            }
            // Emit the ASCII-lowercased spelling too so mixed-case Aside skill names match
            // lowercase `$name` mentions in the host's exact-string exclusion check.
            if seen.insert(lower.clone()) {
                skills.push(goat2_engine_api::NativeSkill {
                    name: lower,
                    path,
                    user_invocation_only: false,
                });
            }
        }
        Ok(Some(Arc::new(goat2_engine_api::NativeSkillSnapshot(
            skills,
        ))))
    }

    /// Wait up to `models_grace` for a model catalog (when setup had none) and up to
    /// `commands_grace` for the command list, concurrently (v1 probe.ts:500-516).
    pub async fn wait_for_advertisements(&self, models_grace: Duration, commands_grace: Duration) {
        fn has_models(shared: &Shared) -> bool {
            let state = shared.state();
            state.setup.models.is_some()
                || crate::wire::find_model_config_option(&state.config_options).is_some()
        }
        fn has_commands(shared: &Shared) -> bool {
            shared.state().available_commands.is_some()
        }
        async fn until(shared: &Shared, grace: Duration, ready: fn(&Shared) -> bool) {
            let mut rx = shared.advertised.subscribe();
            if ready(shared) {
                return;
            }
            let _ = tokio::time::timeout(grace, async {
                while rx.changed().await.is_ok() {
                    if ready(shared) {
                        return;
                    }
                }
            })
            .await;
        }
        tokio::join!(
            until(&self.shared, models_grace, has_models),
            until(&self.shared, commands_grace, has_commands)
        );
    }

    /// v1 `AcpSessionRuntime.setConfigOption` (AcpSessionRuntime.ts:1023-1075): one config write
    /// as given, without the model-selection rules of [EngineSession::set_config] (model discovery
    /// writes the agent's own values, `default` included, modelDiscovery.ts:33-91).
    pub async fn set_config_option(&self, write: &ConfigWrite) -> Result<(), EngineError> {
        self.shared
            .write_config(write)
            .await
            .map_err(EngineError::Unavailable)
    }

    /// Ends a session made for one answer: tells the flavor ([AcpFlavor::session_was_one_off]), then
    /// `session/delete` when the agent advertises it (v1 probe.ts:493-498). Never for a thread's.
    pub async fn delete_session(&self, timeout: Duration) -> Result<(), EngineError> {
        let Some(session_id) = self.shared.session_id.get().cloned() else {
            return Ok(());
        };
        let (flavor, one_off) = (Arc::clone(&self.shared.flavor), session_id.clone());
        let _ = tokio::task::spawn_blocking(move || flavor.session_was_one_off(&one_off)).await;
        let init = self.shared.init.get().cloned().unwrap_or_default();
        if !init.session_delete {
            return Ok(());
        }
        self.shared
            .request(
                "session/delete",
                json!({ "sessionId": session_id }),
                timeout,
            )
            .await
            .map(|_| ())
            .map_err(|e| EngineError::Transport(e.to_string()))
    }

    /// Stops the agent of a session made for one answer and removes what it left on disk
    /// ([AcpFlavor::disposable_session_ended]). Never for a thread's.
    pub(crate) async fn end_disposable(&self, owner: &crate::disposable::DisposableOwner) {
        EngineSession::shutdown(self).await;
        let Some(session) = self.shared.session_id.get().cloned() else {
            return;
        };
        let (flavor, owner) = (Arc::clone(&self.shared.flavor), owner.clone());
        let _ = tokio::task::spawn_blocking(move || {
            flavor.disposable_session_ended(&session, &owner);
        })
        .await;
    }

    /// For a caller that stops waiting: kills the agent now and does the rest in the background.
    pub(crate) fn abandon_disposable(&self, owner: &crate::disposable::DisposableOwner) {
        self.kill_now();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (session, owner) = (self.clone_session(), owner.clone());
            runtime.spawn(async move { session.end_disposable(&owner).await });
        }
    }

    /// The capabilities negotiated with the started agent (v1 `negotiatedCapabilities`).
    pub fn negotiated_capabilities(&self) -> ProviderCapabilities {
        let init = self.shared.init.get().cloned().unwrap_or_default();
        let state = self.shared.state();
        let can_switch = crate::wire::find_model_config_option(&state.config_options).is_some()
            || state.setup.models.is_some();
        let (modes, _) =
            crate::registry::modes::mode_choices(state.modes.as_ref(), &state.config_options);
        let can_switch_mode = self.shared.flavor.writes_session_modes()
            && crate::capabilities::modes_can_be_switched(&modes);
        let has_mcp_transport =
            crate::mcp::builtin_mcp_transport(&init, self.shared.flavor.as_ref())
                != crate::mcp::BuiltinMcpTransport::None;
        let mut caps = crate::capabilities::negotiated_capabilities(
            &self.shared.flavor.capabilities(),
            &init,
            can_switch,
            can_switch_mode,
            self.shared.flavor.steers_with_prompt(&init)
                || self
                    .shared
                    .flavor
                    .steers_with_interject(&self.shared.session_id(), &init),
            has_mcp_transport,
        );
        if caps.threads.can_fork_thread && self.shared.flavor.forks_at_message(&init) {
            crate::capabilities::offer_turn_fork(&mut caps);
        }
        caps
    }
}

impl AcpSession {
    /// [EngineSession::start_turn]; P0-01.8: the session/prompt goes through `gate` (the turn's
    /// recalled memory, which also covers the session's policy), or through the session's own
    /// gate when the prompt carries the session's instructions as its preamble. A gated turn is
    /// answered once the writer wrote or refused its prompt: a refusal writes nothing, keeps the
    /// preamble for the next prompt and is Declined(SEND_REFUSED), never retried here.
    pub(super) async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_turn_stoppable(inputs, settings, gate, None, None)
            .await
    }

    /// [AcpSession::start_turn_with] for a start handed over by a wrapper (the sign-in session)
    /// that records the host's stop during the start in `stop`. It is read when this start marks
    /// itself in flight, under the state lock: a stop recorded before then stops it here, and a
    /// later one reaches it through [EngineSession::interrupt].
    /// When `goat_turn_override` is `Some(turn_id)`, it is installed atomically only after this
    /// start acquires `state.starting` and cleared automatically if the start does not succeed.
    pub(super) async fn start_turn_stoppable(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
        stop: Option<&AtomicBool>,
        goat_turn_override: Option<Option<String>>,
    ) -> TurnStartResult {
        let shared = &self.shared;
        if shared.exited.load(Ordering::SeqCst) || shared.closing.load(Ordering::SeqCst) {
            return TurnStartResult::Declined {
                reason: "the agent process has ended".into(),
            };
        }
        {
            let mut state = shared.state();
            if state.turn.is_some() || state.starting {
                return TurnStartResult::Declined {
                    reason: "a turn is already running".into(),
                };
            }
            state.starting = true;
            state.starting_stopped = stop.is_some_and(|stop| stop.load(Ordering::SeqCst));
        }
        let owns_goat_turn = goat_turn_override.is_some();
        if let Some(goat_turn) = goat_turn_override {
            *shared
                .goat_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = goat_turn;
        }
        let mut starting_guard = StartInFlight {
            shared,
            owns_goat_turn,
            committed: false,
        };
        if let Err(reason) = shared.apply_settings(settings).await {
            return TurnStartResult::Declined { reason };
        }
        let mut inputs = inputs;
        let replay_id = shared
            .flavor
            .prompt_replay_id(shared.thread_id.as_str(), &inputs);
        if let Some(first) = inputs.first_mut() {
            let context = PromptContext {
                cwd: shared.cwd.clone(),
                program: self.launch_program().to_owned(),
                launch_env: shared.agent_env.set.clone(),
            };
            first.text = shared
                .flavor
                .rewrite_user_text_for(std::mem::take(&mut first.text), &context)
                .await;
        }
        let (preamble, clarification) = {
            let state = shared.state();
            (
                state.preamble.clone(),
                state.idle_reclaim_clarification.clone(),
            )
        };
        let (blocks, sent_preamble, sent_clarification) = match shared
            .prompt_blocks_with_clarification(&inputs, preamble.clone(), clarification.clone())
        {
            Ok(prompt) => prompt,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        let gate = gate.or_else(|| sent_preamble.then(|| shared.session_gate.clone()).flatten());
        let transcript_baseline = if shared.transcript_settlement.is_some() {
            let flavor = Arc::clone(&shared.flavor);
            let session_id = shared.session_id();
            tokio::task::spawn_blocking(move || flavor.session_transcript_baseline(&session_id))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let preexisting_subagents = if shared.subagent_idle_watch.is_some() {
            let flavor = Arc::clone(&shared.flavor);
            let session_id = shared.session_id();
            tokio::task::spawn_blocking(move || flavor.known_subagent_sessions(&session_id))
                .await
                .unwrap_or_default()
        } else {
            HashSet::new()
        };
        let (turn_id, prompt_seq, turn_before, took_suppress_notice) = {
            let mut state = shared.state();
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "a turn is already running".into(),
                };
            }
            if state.starting_stopped {
                return TurnStartResult::Declined {
                    reason: "GOAT stopped this turn before its prompt was sent".into(),
                };
            }
            if !preexisting_subagents.is_empty() {
                state
                    .subagents
                    .record_preexisting_children(preexisting_subagents);
            }
            state.turn_counter += 1;
            state.prompt_counter += 1;
            state.stopped_wake_quarantine = false;
            state.drop_unresolved();
            let turn_id = turn_id_of(
                &shared.session_id(),
                &shared.launch_nonce,
                state.turn_counter,
            );
            let (settled_tx, _) = watch::channel(false);
            let projector = TurnProjector::new(
                shared.thread_id.clone(),
                shared.flavor.driver(),
                shared.session_id(),
                turn_id.clone(),
                state.ordinal,
            )
            .with_flavor(Arc::clone(&shared.flavor), shared.agent_env.set.clone());
            let projector = projector
                .with_redaction(Arc::clone(&shared.tool_redaction))
                .with_workspace(shared.cwd.as_str(), shared.workspace_root.clone());
            let outgoing_prompt = outgoing_v2_prompt(shared.init.get(), &blocks);
            let suppress_false_restart_notice =
                sent_clarification && state.pending_suppress_false_restart_notice;
            state.turn = Some(ActiveTurn {
                turn_id: turn_id.clone(),
                continuation: false,
                projector,
                prompt_seq: state.prompt_counter,
                interrupted: false,
                settled_tx,
                resend: shared_resend::ResendState::Ready(Box::new(shared_resend::Resend {
                    blocks: blocks.clone(),
                    gate: gate.clone(),
                    replay_id: replay_id.clone(),
                })),
                work_accepted: false,
                prompt_settled: None,
                finalize_generation: 0,
                last_deferred_update: std::time::Instant::now(),
                background_hold_armed: false,
                preserve_runtime: false,
                outgoing_prompt,
                consumed_prompt_message_id: None,
                consumed_prompt_without_id: false,
                prompt_idempotency_key: None,
                accept_fresh_message_id: false,
                schedule_tool_calls: HashSet::new(),
                schedule_settle_ready: false,
                background_command_tasks: HashSet::new(),
                unnamed_background_command_tasks: HashSet::new(),
                processed_task_kills: HashSet::new(),
                background_only_deferral: false,
                idle_generation: 0,
                idle_timer: None,
                transcript_baseline,
                transcript_settle_armed: false,
                transcript_generation: 0,
                transcript_timer: None,
                token_usage_emitted: false,
                pending_token_usage: None,
                prompt_aborts: Vec::new(),
                in_flight_prompts: BTreeSet::from([state.prompt_counter]),
                active_prompts: BTreeSet::from([state.prompt_counter]),
                succeeded_prompts: HashSet::new(),
                prompt_rpc_ids: HashMap::new(),
                steered_inputs: Vec::new(),
                permission_decline: None,
                last_message_id: None,
                steps: SteerSteps::for_flavor(shared.flavor.as_ref()),
            });
            let turn_before = shared.any_turn_started.swap(true, Ordering::SeqCst);
            if sent_preamble {
                state.preamble = None;
            }
            if sent_clarification {
                state.idle_reclaim_clarification = None;
                state.pending_suppress_false_restart_notice = false;
                state.suppress_false_restart_notice_turn_id =
                    suppress_false_restart_notice.then(|| turn_id.clone());
            }
            (
                turn_id,
                state.prompt_counter,
                turn_before,
                suppress_false_restart_notice,
            )
        };
        match shared
            .send_prompt(
                turn_id.clone(),
                prompt_seq,
                blocks,
                PromptDelivery {
                    gate,
                    run_id: settings.run_id.clone(),
                    replay_id,
                    again: false,
                },
            )
            .await
        {
            Ok(()) => {
                starting_guard.committed = true;
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
                TurnStartResult::Accepted { turn_id }
            }
            Err(not_sent) => {
                let mut state = shared.state();
                if state
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.turn_id == turn_id)
                {
                    state.turn = None;
                }
                match not_sent {
                    PromptNotSent::Failed(reason) => TurnStartResult::Unknown { reason },
                    // Nothing reached the agent: the session's preamble still goes in front of
                    // its next prompt, and replay before a first live prompt stays dropped.
                    not_written => {
                        if sent_preamble && state.preamble.is_none() {
                            state.preamble = preamble;
                        }
                        if sent_clarification && state.idle_reclaim_clarification.is_none() {
                            state.idle_reclaim_clarification = clarification;
                        }
                        if took_suppress_notice {
                            state.pending_suppress_false_restart_notice = true;
                            if state.suppress_false_restart_notice_turn_id.as_deref()
                                == Some(turn_id.as_str())
                            {
                                state.suppress_false_restart_notice_turn_id = None;
                            }
                        }
                        if !turn_before {
                            shared.any_turn_started.store(false, Ordering::SeqCst);
                        }
                        TurnStartResult::Declined {
                            reason: not_written.to_string(),
                        }
                    }
                }
            }
        }
    }
}

/// Clears [State::starting] when the start ends, whichever way it ends, and clears an owned
/// `goat_turn` override if the start was not accepted.
struct StartInFlight<'a> {
    shared: &'a Shared,
    owns_goat_turn: bool,
    committed: bool,
}

impl Drop for StartInFlight<'_> {
    fn drop(&mut self) {
        if self.owns_goat_turn && !self.committed {
            *self
                .shared
                .goat_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        }
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.starting = false;
        state.starting_stopped = false;
    }
}
