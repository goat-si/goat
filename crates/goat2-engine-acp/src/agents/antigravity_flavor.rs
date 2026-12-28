use super::*;

impl AcpFlavor for Antigravity {
    fn remove_session(
        &self,
        removal: &goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        super::super::antigravity_removal::remove(&self.profile_key(), removal)
    }
    fn driver(&self) -> &str {
        "antigravity"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Antigravity
    }
    fn text_generation_prompt(&self, prompt: String) -> String {
        format!(
            "Use only the input below. Do not use tools, read or write files, run commands, or ask questions.\nReturn only the requested JSON object.\n\n{prompt}"
        )
    }
    /// Antigravity names GOAT tools in its approvals as `Run mcp_goat_<tool>?` or `MCP Tool <tool>`
    /// with `rawInput.ServerName/ToolName` (v1 AntigravityAcpSupport.ts:213-233, here
    /// antigravity_protocol::is_goat_mcp_request), both read by crate::mcp_tool::mcp_call.
    fn screen_approval_identity(&self) -> bool {
        true
    }
    fn capabilities(&self) -> ProviderCapabilities {
        let mut c = acp_base_capabilities();
        c.sessions.supports_model_switch_in_session = true;
        c.sessions.supports_runtime_mode_switch_in_session = true;
        c.tools.supports_mcp_tools = true;
        super::antigravity_subagent::declare_capabilities(&mut c);
        // `session/resume` or `session/load` goes on with the same conversation.
        c.turns.supports_native_resume = Some(true);
        c
    }
    /// v1 `buildAntigravityAcpSpawnInput` (antigravityAuthSupport.ts:513-554) with the credential
    /// source of the configured method; a configuration the method cannot use refuses to start
    /// (v1 `antigravityAuthConfigIssue`, AntigravityDriver.ts:666-672).
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        self.build_launch(spec)
    }
    /// v1 `clientCapabilities` (AntigravityAcpSupport.ts:164-172): reads unless the runtime is the
    /// qualified release; never writes (advertising writes swaps diff edits for whole files).
    fn client_capabilities(&self) -> ClientCaps {
        ClientCaps {
            read_text_file: !antigravity_prompt::is_qualified_release(self.runtime_version()),
            write_text_file: false,
            terminal: false,
        }
    }
    /// v1 drops a runtime's session state with the runtime (AntigravityAdapterV2.ts:168-172): the
    /// factory-shared flavor forgets the session's repairs when its process ends (round 7 part 5a.2).
    fn release_runtime(&self, session_id: &str) {
        self.locked_sessions().remove(session_id);
    }
    /// The program cannot delete a session, so a mark beside its conversations hands this one to the
    /// storage cleanup. A mark that cannot be written only leaves the session to the slower check.
    fn session_was_one_off(&self, session_id: &str) {
        let is_id = session_id.len() == 36
            && session_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-');
        let Some(launch) = self.launch.as_ref().filter(|_| is_id) else {
            return;
        };
        let marks = launch
            .profile
            .acp_directory
            .join(goat2_engine_api::ONE_OFF_SESSIONS_DIR);
        // Only beside a profile that exists: create_dir, not create_dir_all.
        let _ = std::fs::create_dir(&marks);
        // A mark that names its owner stays as it is.
        let _ = antigravity_disposable::create_private(&marks.join(session_id), b"");
    }
    fn disposable_session_opened(
        &self,
        session_id: &str,
        owner: &crate::disposable::DisposableOwner,
    ) {
        antigravity_disposable::opened(&self.profile_key(), session_id, owner);
    }
    fn disposable_session_ended(
        &self,
        session_id: &str,
        owner: &crate::disposable::DisposableOwner,
    ) {
        let profile = self.profile_key();
        antigravity_disposable::ended(&profile, session_id, owner);
        antigravity_disposable::sweep_in_background(&profile, self.unused_temp_folders());
    }
    fn import_fork_source(
        &self,
        session_id: &str,
    ) -> Result<Option<Box<dyn std::any::Any + Send>>, &'static str> {
        let copy = antigravity_fork_source::import(
            &self.accounts.known_profiles(),
            &self.profile_key(),
            session_id,
        )?;
        Ok(copy.map(|copy| Box::new(copy) as Box<dyn std::any::Any + Send>))
    }
    /// A second account's profile lives in the instance's private home (v1 keeps one profile per
    /// instance, `instance_directories`; GOAT 2's host owns the folder): the same runtime, the
    /// profile prepared there (0700 folders, `settings.json` naming the sign-in method) and its
    /// temp inside it. Without a resolved launch there is no profile to move.
    fn with_home(
        &self,
        home: &std::path::Path,
    ) -> Result<Option<std::sync::Arc<dyn AcpFlavor>>, EngineError> {
        let Some(launch) = &self.launch else {
            return Ok(None);
        };
        let profile = AntigravityProfile {
            user_home: launch.profile.user_home.clone(),
            goat1_homes: launch.profile.goat1_homes.clone(),
            ..AntigravityProfile::new(home, launch.profile.browser_command.clone())
        };
        let mut isolated_auth = self.auth.clone();
        isolated_auth.credential_storage =
            antigravity_auth::AntigravityCredentialStorage::IsolatedProfile;
        profile
            .prepare(&isolated_auth)
            .map_err(|message| EngineError::Unavailable(message.to_owned()))?;
        // Best effort as in v1 (antigravityAuthSupport.ts:299-307); this crate has no log, and
        // the instance's default profile reports its failures through the host.
        let _not_linked = profile.link_user_files();
        Ok(Some(std::sync::Arc::new(Antigravity {
            auth: isolated_auth,
            launch: Some(AntigravityLaunch {
                profile,
                runtime_temp_directory: None,
                ..launch.clone()
            }),
            default_model: self.default_model.clone(),
            attachments_dir: self.attachments_dir.clone(),
            sessions: AntigravitySessions::default(),
            accounts: self.accounts.clone(),
            auth_resolver: self.auth_resolver.clone(),
            custom_binary: self.custom_binary,
            extra_instance: true,
            retired_sessions: self.retired_sessions.clone(),
        })))
    }
    fn with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<std::sync::Arc<dyn AcpFlavor>>, EngineError> {
        self.build_with_target(target)
    }
    fn session_started(&self, setup: &SessionSetup, resumed: bool, agent_version: Option<&str>) {
        self.accounts
            .session_started(&self.profile_key(), setup, resumed, agent_version);
    }
    fn session_started_with_logout(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        self.accounts.session_started_with_logout(
            &self.profile_key(),
            setup,
            resumed,
            agent_version,
            can_logout,
        );
    }
    fn session_started_for_instance(
        &self,
        instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        let before = self.observed_account();
        self.session_started_with_logout(setup, resumed, agent_version, can_logout);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn session_started_with_init(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        self.accounts.session_started_with_capabilities(
            &self.profile_key(),
            setup,
            resumed,
            init.agent_version.as_deref(),
            init.auth_logout,
            PromptMedia {
                embedded_context: init.prompt_embedded_context,
                audio: init.prompt_audio,
            },
        );
    }
    fn session_started_for_instance_with_init(
        &self,
        instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        let before = self.observed_account();
        self.session_started_with_init(setup, resumed, init);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn config_options_updated(&self, options: &[Value]) {
        self.accounts
            .config_options_updated(&self.profile_key(), options);
    }
    fn config_options_updated_for_instance(&self, instance_id: &str, options: &[Value]) {
        let before = self.observed_account();
        self.config_options_updated(options);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn available_commands_updated(&self, instance_id: &str, commands: &[Value]) {
        self.accounts
            .set_commands(&self.profile_key(), instance_id, commands);
    }
    fn sign_in_required(&self) {
        self.accounts.sign_in_required(&self.profile_key());
    }
    fn sign_in_required_for_instance(&self, instance_id: &str) {
        let before = self.observed_account();
        self.sign_in_required();
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn observed_account(&self) -> Option<ObservedAccount> {
        self.accounts.observed(&self.profile_key())
    }
    fn antigravity_accounts(&self) -> Option<AntigravityAccounts> {
        Some(self.accounts.clone())
    }
    fn antigravity_auth_config(&self) -> Option<AntigravityAuthConfig> {
        Some(self.effective_auth())
    }
    fn antigravity_credential_storage(&self) -> antigravity_auth::AntigravityCredentialStorage {
        self.effective_auth().credential_storage
    }
    fn antigravity_user_home(&self) -> Option<PathBuf> {
        self.launch
            .as_ref()
            .and_then(|l| l.profile.user_home.clone())
    }
    fn session_program_status_check(
        &self,
        _spec: &SessionSpec,
    ) -> Option<std::sync::Arc<dyn Fn() -> goat2_engine_api::ProgramStatus + Send + Sync>> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return None;
        }
        let accounts = self.accounts.clone();
        let started_generation = accounts.account_generation(&profile);
        Some(std::sync::Arc::new(move || {
            if accounts.account_generation(&profile) != started_generation {
                goat2_engine_api::ProgramStatus::Stale
            } else {
                goat2_engine_api::ProgramStatus::Current
            }
        }))
    }
    fn account_profile(&self) -> PathBuf {
        self.profile_key()
    }
    /// agy offloads a tool's image to its brain folder and leaves the path in the result
    /// (antigravity_media). For verified `image-generator` subagent calls, also inspect the
    /// host-observed child session folder recorded under `.system_generated/subagents/`.
    fn tool_result_images(&self, session_id: &str, tool: &ToolState) -> Vec<Value> {
        let profile = self.profile_key();
        let child_session = crate::agents::antigravity_media::image_generator_subagent_role(tool)
            .and_then(|role| {
                crate::agents::antigravity_transcript::find_child_session_by_role(
                    &profile, session_id, &role,
                )
            });
        let mut sessions = vec![session_id];
        if let Some(child) = child_session.as_deref()
            && !child.eq_ignore_ascii_case(session_id)
        {
            sessions.push(child);
        }
        crate::agents::antigravity_media::tool_result_images_for_sessions(
            &profile,
            &sessions,
            &[tool.raw_output.as_ref(), tool.content.as_ref()],
        )
    }
    fn find_subagent_session(&self, parent_session: &str, role: &str) -> Option<String> {
        crate::agents::antigravity_transcript::find_child_session_by_role(
            &self.profile_key(),
            parent_session,
            role,
        )
    }
    /// G25 2C: the child's `transcript.jsonl` in this instance's own profile.
    fn subagent_transcript(
        &self,
        child: &str,
        scrub: crate::agents::antigravity_transcript::Scrub<'_>,
    ) -> Option<crate::agents::antigravity_transcript::SubagentTranscript> {
        let path =
            crate::agents::antigravity_transcript::transcript_path(&self.profile_key(), child)?;
        crate::agents::antigravity_transcript::read_transcript_with(&path, scrub).ok()
    }
    /// v1 `runtimeIncompatibility` (AntigravityDriver.ts:346-371, 408-427): a resolved runtime
    /// older than 1.5.1 only serves allowlisted editors. The compatibility advisory of the
    /// installer is not carried.
    fn initialize_refusal(&self, init: &InitializeInfo) -> Option<String> {
        let launch = self.launch.as_ref()?;
        let installation = &launch.installation;
        let version = init.agent_version.as_deref()?;
        if serves_goat(version) {
            return None;
        }
        let action = if installation.managed {
            "Update it in Antigravity setup".to_owned()
        } else {
            // The refusal becomes the run's failure reason in the thread log: a home path is
            // written as ~ (round 7 part 5a.1; v1 AntigravityDriver.ts:408-427 prints it whole).
            let mut homes = crate::stderr::home_directories();
            if let Some(env) = &launch.base_env {
                homes.extend(
                    ["HOME", "USERPROFILE"]
                        .iter()
                        .filter_map(|name| env.get(*name).cloned()),
                );
            }
            format!(
                "Update the Antigravity executable at {}",
                crate::probe::support::redact_home(
                    &installation.executable_path.display().to_string(),
                    &homes
                )
            )
        };
        let (major, minor, patch) = OPEN_MODEL_ACCESS_RELEASE;
        Some(format!(
            "Antigravity {version} only serves allowlisted editors, not GOAT. {action} to {major}.{minor}.{patch} or newer, then retry."
        ))
    }
    fn auth_policy(&self) -> AuthPolicy {
        AuthPolicy::Eager {
            method_id: self.auth.auth_method.id().to_owned(),
        }
    }
    fn auth_failure(&self, code: i32, message: &str) -> AuthFailure {
        if antigravity_auth::is_sign_in_required(code, message) {
            AuthFailure::SignIn(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.to_owned())
        } else {
            AuthFailure::Plain
        }
    }
    /// v1 `preferResumeSession`: loading history replays tool calls.
    fn resume_method(&self) -> Option<ResumeMethod> {
        Some(ResumeMethod::Resume)
    }
    /// 1.6.3 stops an MCP server that needs more than about 5 s and answers the setup all the same.
    fn may_open_without_mcp_tools(&self) -> bool {
        true
    }
    /// v1 `antigravitySessionMeta` (:132-145), plus disabling Antigravity's native `schedule` tool
    /// so in-process timers/crons cannot hold `session/prompt` open past assistant reply end and
    /// starve GOAT's async message queue.
    fn session_meta(
        &self,
        init: &InitializeInfo,
        instructions: Option<&str>,
    ) -> Option<Map<String, Value>> {
        let mut antigravity = Map::new();
        let mut disabled_tools = Vec::new();
        if writes_run_workflow_skill(init.agent_version.as_deref()) {
            disabled_tools.push("run_workflow");
        }
        disabled_tools.push("schedule");
        antigravity.insert("disabledTools".into(), json!(disabled_tools));
        // Newer agy loads client MCP servers lazily through `call_mcp_tool`, without their tool
        // schemas, and models then send goat_call without its `path`. GOAT's server is small:
        // ask for its schemas up front. `_meta` is ACP's extension point, so an agent that does not
        // know the key is expected to ignore it.
        antigravity.insert("eagerMcpServers".into(), json!([crate::mcp::SERVER_NAME]));
        if let Some(append) = instructions
            && appends_system_prompt(init)
        {
            antigravity.insert("systemPrompt".into(), json!({ "append": append }));
        }
        let mut meta = Map::new();
        meta.insert("antigravity".into(), Value::Object(antigravity));
        Some(meta)
    }
    fn instructions_in_session_meta(&self, init: &InitializeInfo) -> bool {
        appends_system_prompt(init)
    }
    fn supports_strict_mcp_session(&self) -> bool {
        true
    }
    fn strict_mcp_disabled_tools(&self) -> &'static [&'static str] {
        &[
            "read_file",
            "write_file",
            "edit_file",
            "run_command",
            "manage_task",
            "search_web",
            "run_workflow",
            "schedule",
            "define_subagent",
            "invoke_subagent",
            "manage_subagents",
            "send_message",
            "ask_question",
            "update_steps",
            "swarm",
            "list_resources",
            "read_resource",
        ]
    }
    /// v1 `antigravitySteersWithPrompt` (:105-110).
    fn steers_with_prompt(&self, init: &InitializeInfo) -> bool {
        parse_version(init.agent_version.as_deref()).is_some_and(|v| v >= PROMPT_STEERING_RELEASE)
    }
    /// `agy` reports `usage_update` when a model step completes.
    fn reply_ends_with_usage_update(&self) -> bool {
        true
    }
    /// `agy` scans entire `session/prompt` text blocks for known slash commands (`/goal`,
    /// `/compact`, `/swarm`, etc.), even inside untrusted `<remote_reports>` or fenced blocks.
    /// Defuse matching tokens outside `EngineInput::verified_authored_range()` so untrusted text
    /// cannot hijack the session while preserving user-authored slash commands verbatim.
    fn defuses_untrusted_slash_commands(&self) -> bool {
        true
    }
    fn untrusted_slash_command_fallbacks(&self) -> &'static [&'static str] {
        &[
            "goal", "compact", "schedule", "browser", "plan", "grill-me", "teamwork", "learn",
            "boost", "swarm", "usage", "help", "btw", "diff", "clear", "reset", "artifact",
        ]
    }
    /// Tear down the `agy` process immediately after an interrupt so wedged in-flight turns cannot
    /// poison subsequent prompts; the next turn resumes cleanly via `session/resume`.
    fn restart_after_interrupt(&self) -> bool {
        true
    }
    /// Tight cancel grace for Antigravity: allow responsive `agy` soft-cancel within 1.5 s,
    /// then abort the local prompt and hard-teardown the wedged process group immediately.
    fn cancel_grace(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_millis(1_500))
    }
    /// Bounded 1-retry budget against transient startup/stale-process lockouts when opening `agy`.
    fn transient_open_retries(&self) -> usize {
        1
    }
    /// Retire poisoned Antigravity processes after internal `-32603` prompt errors so the next
    /// turn respawns a clean session instead of staying trapped. Sign-in errors keep the session
    /// alive long enough for the raised `AuthRequired` notice to stay open instead of being
    /// immediately closed by `drop_session`.
    fn restart_after_prompt_error(&self, error: &crate::flavor::PromptError) -> bool {
        if let Some(plan) = crate::agents::antigravity_recovery::classify_prompt_error(error) {
            return plan.restart_process;
        }
        error.code == -32603 && !antigravity_auth::is_sign_in_required(error.code, &error.message)
    }
    fn format_prompt_error_override(
        &self,
        error: &crate::flavor::PromptError,
        extra_secrets: &[String],
    ) -> Option<String> {
        crate::agents::antigravity_recovery::classify_prompt_error_with_secrets(
            error,
            extra_secrets,
        )
        .and_then(|plan| plan.user_message)
    }
    fn retire_session_after_prompt_error(&self, error: &crate::flavor::PromptError) -> bool {
        crate::agents::antigravity_recovery::classify_prompt_error(error)
            .is_some_and(|plan| plan.retire_session)
    }
    /// None is an answer too: a full model or a passing 401 comes with the words and the status of a
    /// used-up quota or an ended sign-in.
    fn reads_account_failures(&self) -> bool {
        true
    }
    fn prompt_usage_limit(
        &self,
        error: &crate::flavor::PromptError,
        extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        let plan = crate::agents::antigravity_recovery::classify_prompt_error_with_secrets(
            error,
            extra_secrets,
        )?;
        match plan.failure {
            crate::agents::antigravity_recovery::AntigravityMidTurnFailure::QuotaExhausted {
                message,
                ..
            } => Some((
                plan.user_message.unwrap_or(message),
                plan.usage_limit_reset_at,
            )),
            _ => None,
        }
    }
    fn answer_usage_limit(&self, answer: &str) -> Option<(String, Option<String>)> {
        crate::agents::antigravity_recovery::answer::usage_limit(answer)
    }
    fn answer_failure(&self, answer: &str) -> Option<String> {
        antigravity_recovery::answer::service_failure(answer)
    }
    fn retire_session(&self, session_id: &str) {
        self.retired_sessions.retire(session_id);
    }
    fn is_session_retired(&self, session_id: &str) -> bool {
        self.retired_sessions.is_retired(session_id)
    }
    fn prompt_replay_id(
        &self,
        thread: &str,
        inputs: &[goat2_engine_api::EngineInput],
    ) -> Option<String> {
        Some(antigravity_recovery::history::replay_id(thread, inputs))
    }
    fn prompt_answered(&self, replay_id: &str) {
        self.retired_sessions.message_answered(replay_id);
    }
    fn replayed_prompt_message(
        &self,
        error: &crate::flavor::PromptError,
        replay_id: &str,
    ) -> Option<String> {
        let plan = antigravity_recovery::classify_prompt_error_for(error, Some(replay_id), &[])?;
        match plan.failure {
            antigravity_recovery::AntigravityMidTurnFailure::ContextOverflow {
                replay_id: Some(id),
            } if self.retired_sessions.has_overflowed(&id) => {
                Some(antigravity_recovery::history::replay_message())
            }
            _ => None,
        }
    }
    fn prompt_retired(&self, error: &crate::flavor::PromptError, replay_id: &str) {
        if let Some(antigravity_recovery::AntigravityMidTurnFailure::ContextOverflow {
            replay_id: Some(id),
        }) = antigravity_recovery::classify_prompt_error_for(error, Some(replay_id), &[])
            .map(|plan| plan.failure)
        {
            self.retired_sessions.message_overflowed(&id);
        }
    }
    fn is_prompt_auth_error(&self, error: &crate::flavor::PromptError) -> Option<String> {
        antigravity_auth::is_sign_in_required(error.code, &error.message)
            .then(|| ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.to_owned())
    }
    /// v1 `transformSessionUpdate` then the adapter's read repair and `update_steps` plans
    /// (AntigravityAdapterV2.ts:199-205), then the native command fields.
    fn normalize_update(&self, params: Value) -> Value {
        let params = antigravity_protocol::normalize_session_update(params);
        let session = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let is_child_tool = params
            .get("update")
            .and_then(antigravity_subagent::subagent_tool_session)
            .is_some_and(|child| !child.eq_ignore_ascii_case(&session));
        let repaired = self.with_session(&session, |s| {
            let params = s.reads.repair(params);
            if is_child_tool {
                Some(params)
            } else {
                s.plans.apply(params)
            }
        });
        match repaired {
            Some(params) => antigravity_protocol::normalize_tool_command(params),
            // Dropped: an update_steps call without steps.
            None => json!({}),
        }
    }
    fn stdout_line(&self, line: &str) -> StdoutLine {
        antigravity_auth::stdout_line(line)
    }
    /// v1 `extractSubagentUpdate` (AntigravityAdapterV2.ts:117-141, 314).
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        antigravity_subagent::subagent_update(tool)
    }
    fn is_provisional_subagent_tool(&self, tool: &ToolState) -> bool {
        antigravity_subagent::provisional_swarm_add(tool)
    }
    fn subagent_batch(
        &self,
        tool: &ToolState,
        update: &SubagentUpdate,
    ) -> Option<(crate::flavor::SubagentBatch, Vec<SubagentUpdate>)> {
        antigravity_subagent::subagent_batch(tool, update)
    }
    /// v1 `subagentsIdleOnTurnCompletion: true` (AntigravityAdapterV2.ts:257), mapped to
    /// `TurnItemStatus::Completed` in GOAT 2 so host/store/UI treat settled subagents as terminal.
    fn subagents_complete_on_turn_completion(&self) -> bool {
        true
    }
    fn subagent_tool_session(&self, update: &Value) -> Option<String> {
        antigravity_subagent::subagent_tool_session(update)
    }
    /// agy 1.5 subagents never report an end on the wire: a child reports with `send_message`
    /// and goes idle (`SubagentState` is only `ALIVE`/`KILLED` in the 1.5.28 binary). Without
    /// this watch a child stayed "Working" until the parent's whole turn ended (owner report
    /// 2026-12-11: 49 minutes after the child had answered).
    fn subagent_idle_watch(&self) -> Option<crate::flavor::SubagentIdleWatch> {
        Some(crate::flavor::SubagentIdleWatch {
            poll_interval: crate::agents::antigravity_transcript::CHILD_IDLE_POLL_INTERVAL,
            quiet: crate::agents::antigravity_transcript::CHILD_IDLE_QUIET,
        })
    }
    fn subagent_child_idle(
        &self,
        parent_session: &str,
        child_session: &str,
        scrub: &dyn Fn(&str) -> String,
    ) -> Option<crate::flavor::ChildIdle> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return None;
        }
        // A child its parent stopped (`manage_subagents` kill) only has its record marked: its
        // own transcript may end anywhere, even in a line cut off mid-write.
        use crate::agents::antigravity_transcript::{SwarmState, swarm_state};
        let state = swarm_state(&profile, parent_session, child_session);
        if matches!(state, Some(SwarmState::Killed))
            || crate::agents::antigravity_transcript::child_killed(
                &profile,
                parent_session,
                child_session,
            )
        {
            return Some(crate::flavor::ChildIdle {
                final_response: None,
                model: None,
                step_offset: u64::MAX,
                stopped: true,
                permanent_stop: true,
            });
        }
        let idle = crate::agents::antigravity_transcript::child_idle_for_parent(
            &profile,
            parent_session,
            child_session,
            scrub,
        )?;
        (idle.stopped || !matches!(state, Some(SwarmState::Working))).then_some(idle)
    }
    fn known_subagent_sessions(&self, parent_session: &str) -> std::collections::HashSet<String> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return std::collections::HashSet::new();
        }
        crate::agents::antigravity_transcript::list_subagent_sessions(&profile, parent_session)
    }
    fn resolve_subagent_children(
        &self,
        parent_session: &str,
        unbound: &[crate::flavor::UnboundSubagent],
        excluded: &std::collections::HashSet<String>,
    ) -> Vec<(String, String)> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return Vec::new();
        }
        crate::agents::antigravity_transcript::resolve_subagent_children(
            &profile,
            parent_session,
            unbound,
            excluded,
        )
    }
    fn forks_at_message(&self, init: &InitializeInfo) -> bool {
        parse_version(init.agent_version.as_deref()).is_some_and(|v| v >= MESSAGE_FORK_RELEASE)
    }
    fn fork_at_message_meta(&self, message_id: &str) -> Option<Value> {
        let message_id = message_id.trim();
        (!message_id.is_empty())
            .then(|| json!({"jetbrains": {"air": {"fork": {"messageId": message_id}}}}))
    }
    fn subagent_report(&self, tool: &ToolState, caller_session: &str) -> Option<String> {
        antigravity_subagent::subagent_report(tool, caller_session)
    }
    fn subagent_message_recipients(&self, tool: &ToolState) -> Vec<String> {
        antigravity_subagent::message_recipients(tool)
    }
    fn subagent_child_record_len(&self, child_session: &str) -> Option<u64> {
        crate::agents::antigravity_transcript::child_record_len(&self.profile_key(), child_session)
    }
    fn idle_turn_settlement(&self) -> Option<IdleTurnSettlement> {
        Some(IdleTurnSettlement {
            after_schedule: IDLE_SETTLE_AFTER_SCHEDULE,
            after_silence: IDLE_SETTLE_AFTER_SILENCE,
        })
    }
    fn transcript_settlement(&self) -> Option<TranscriptSettlementPolicy> {
        Some(crate::agents::antigravity_transcript::default_settlement_policy())
    }
    fn session_transcript_baseline(
        &self,
        session_id: &str,
    ) -> Option<crate::agents::antigravity_transcript::TranscriptBaseline> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty()
            || !crate::agents::antigravity_transcript::is_valid_session_id(session_id)
        {
            return None;
        }
        Some(crate::agents::antigravity_transcript::read_session_baseline(&profile, session_id))
    }
    fn inspect_session_transcript(
        &self,
        session_id: &str,
        baseline: crate::agents::antigravity_transcript::TranscriptBaseline,
    ) -> Option<crate::agents::antigravity_transcript::TranscriptTurnState> {
        crate::agents::antigravity_transcript::inspect_session_turn(
            &self.profile_key(),
            session_id,
            baseline,
        )
    }
    fn is_turn_holding_schedule_tool(&self, tool: &ToolState) -> bool {
        antigravity_protocol::is_native_schedule_tool(tool)
    }
    fn background_command_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::background_command_task_id(tool)
    }
    fn cleared_background_command_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::cleared_background_command_task_id(tool)
    }
    fn ended_background_command_tasks(&self, text: &str) -> Vec<(String, BackgroundStatus)> {
        antigravity_protocol::ended_background_command_tasks(text)
    }
    /// v1 #3823 (GOAT 1 #3822): a `run_command` handed to a native background task keeps the
    /// run open after `end_turn` until the task reports (the driver holds it for background
    /// work on every flavor; subagents keep their own end, so finalize is not deferred for them).
    fn background_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::background_task_id(tool)
    }
    fn background_task_completions(&self, tool: &ToolState) -> Vec<BackgroundMutation> {
        antigravity_protocol::background_task_completions(tool)
    }
    /// v1 #3823: a task report after the run ended asks for a continuation.
    fn is_wake_notification(&self, params: &Value) -> bool {
        antigravity_protocol::is_background_task_wake_notification(params)
    }
    fn stderr_line(&self, line: &str) -> StderrLine {
        self.stderr_line_with_secrets(line, &[])
    }
    fn stderr_line_with_secrets(&self, line: &str, extra_secrets: &[String]) -> StderrLine {
        match antigravity_auth::stderr_line(line) {
            StderrLine::Ignore => {
                crate::agents::antigravity_recovery::classify_stderr_line_with_secrets(
                    line,
                    extra_secrets,
                )
            }
            StderrLine::Fail(msg) => {
                if crate::agents::antigravity_recovery::is_corrupted_thinking_signature_text(line) {
                    StderrLine::FailAndRetire(
                        "Antigravity hit a corrupted thinking signature in this session. The poisoned session was retired; send your message again to continue in a fresh session."
                            .to_owned(),
                    )
                } else if let Some(message) =
                    antigravity_recovery::history::fatal_line_message(line)
                {
                    StderrLine::FailAndRetire(message.to_owned())
                } else {
                    use antigravity_recovery::service_failures::fatal_line_message;
                    StderrLine::Fail(fatal_line_message(line, extra_secrets).unwrap_or(msg))
                }
            }
            other => other,
        }
    }
    fn permission_disposition(&self, policy: &RuntimePolicy, request: &Value) -> Disposition {
        antigravity_protocol::permission_disposition(policy, request)
    }
    fn permission_request_action(&self, request: &Value) -> Option<ExtRequest> {
        antigravity_protocol::permission_question(request)
    }
    fn approval_options(&self, request: &Value) -> Vec<goat2_contracts::ApprovalOption> {
        antigravity_protocol::approval_options(request)
    }
    /// v1 `extractElicitationForm` (AntigravityAdapterV2.ts:312).
    fn extract_elicitation_form(&self, params: &Value) -> Option<NativeElicitationForm> {
        antigravity_protocol::elicitation_form(params)
    }
    /// v1 `sessionModeForPolicy` = `antigravityPermissionMode`; the `agy` CLI maps it onto its own
    /// modes (AntigravityDriver.ts:441-450).
    fn session_mode_for(&self, mode: RuntimeMode, modes: Option<&ModeState>) -> Option<String> {
        let permission = permission_mode(mode);
        Some(if self.is_cli() {
            cli_session_mode(permission, modes)
        } else {
            permission.to_owned()
        })
    }
    /// v1 `runtime.setMode(policyMode)` (adapter.ts:6114-6116).
    fn mode_write(&self, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
        match self.session_mode_for(mode, context.modes) {
            Some(mode_id) => runtime_set_mode(&mode_id, context),
            None => ModeWrite::Keep,
        }
    }
    /// v1 `applyAntigravityAcpModelSelection` (:311-354) and the option loop: an explicit model is
    /// written even over a cold resume's default; "default" picks the configured default when the
    /// session offers it; an old family id is passed through unlisted; then the options that
    /// depend on the model (thinking level), against the options the model write returned.
    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        let options = &setup.config_options;
        let model = selection.model.trim();
        let explicit =
            !model.is_empty() && model != ANTIGRAVITY_DEFAULT_MODEL && model != "default";
        let option = model_option(options);
        if let Some(option) = option {
            let config_id = config_option_id(option).unwrap_or("model");
            let current = option
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let listed = |value: &str| select_values(option).iter().any(|(v, _)| v == value);
            let resolved = if explicit {
                Some(model.to_owned())
            } else {
                match &self.default_model {
                    Some(default)
                        if listed(default) || legacy_family(options, default).is_some() =>
                    {
                        Some(default.clone())
                    }
                    _ => current.clone(),
                }
            };
            let mut writes = Vec::new();
            if let Some(resolved) = resolved
                && (explicit || Some(&resolved) != current.as_ref())
            {
                if !listed(&resolved) && legacy_family(options, &resolved).is_some() {
                    writes.push(ConfigWrite::new(config_id, resolved).allow_unlisted());
                } else if !listed(&resolved) {
                    return ModelWrite::Unavailable {
                        message: format!(
                            "Antigravity model '{resolved}' is unavailable for this Google account. Select an available model."
                        ),
                    };
                } else {
                    writes.push(ConfigWrite::new(config_id, resolved));
                }
            }
            writes.extend(selection_option_writes(selection, options, &[]));
            return if writes.is_empty() {
                ModelWrite::Keep
            } else {
                ModelWrite::ConfigOptions(writes)
            };
        }
        let dependent_writes = selection_option_writes(selection, options, &[]);
        if let Some(models) = &setup.models {
            let listed = |value: &str| models.available.iter().any(|(id, _, _)| id == value);
            let resolved = if explicit {
                Some(model.to_owned())
            } else {
                match &self.default_model {
                    Some(default) if listed(default) => Some(default.clone()),
                    _ => None,
                }
            };
            if let Some(resolved) = resolved {
                if !models.available.is_empty() && !listed(&resolved) {
                    return ModelWrite::Unavailable {
                        message: format!(
                            "Antigravity model '{resolved}' is unavailable for this Google account. Select an available model."
                        ),
                    };
                }
                if explicit || resolved != models.current_model_id {
                    let set_model = ModelWrite::SetModel {
                        model_id: resolved,
                        meta: None,
                    };
                    return if dependent_writes.is_empty() {
                        set_model
                    } else {
                        ModelWrite::Sequence(vec![
                            set_model,
                            ModelWrite::ConfigOptions(dependent_writes),
                        ])
                    };
                }
            }
        }
        if dependent_writes.is_empty() {
            ModelWrite::Keep
        } else {
            ModelWrite::ConfigOptions(dependent_writes)
        }
    }
    fn supports_image_prompts(&self, _init: &InitializeInfo) -> bool {
        true
    }
    /// v1 `clientFileSystem.readTextFile` (AntigravityAdapterV2.ts:154-155, 176-196, 294-302,
    /// #48738): the thread's folder, added workspace folders (`extra_roots`), and the attachments
    /// (each attached file, not its folder: GOAT 2's `blobs/` also holds message bodies and tool
    /// output); a served read completes its tool call.
    fn read_text_file(
        &self,
        request: &Value,
        cwd: Option<&str>,
        extra_roots: &[PathBuf],
        attachments: &[PathBuf],
    ) -> Option<ClientRead> {
        let roots = client_file_roots(
            cwd,
            extra_roots,
            self.attachments_dir.as_deref(),
            attachments,
        );
        let response = antigravity_files::read_client_text_file(&roots, request);
        let session = request
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let path = request
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let served = self.with_session(&session, |s| s.reads.attempted(path, response.is_ok()));
        let events = served
            .map(|tool_call_id| {
                FlavorEvent::SessionUpdate(json!({
                    "sessionId": session,
                    "update": {"sessionUpdate": "tool_call_update", "toolCallId": tool_call_id, "status": "completed"}
                }))
            })
            .into_iter()
            .collect();
        Some(ClientRead { response, events })
    }
    fn prompt_sent(&self, session_id: &str) {
        self.with_session(session_id, |s| s.reads.reset());
    }
    fn builtin_mcp_meta(&self) -> Option<serde_json::Map<String, Value>> {
        let mut antigravity = serde_json::Map::new();
        antigravity.insert("forceAllToolsEager".into(), Value::Bool(true));
        let mut meta = serde_json::Map::new();
        meta.insert("antigravity".into(), Value::Object(antigravity));
        Some(meta)
    }
    fn prompt_attachment_blocks(
        &self,
        init: &InitializeInfo,
        config_options: &[Value],
        models: Option<&crate::wire::ModelState>,
        attachments: &[PromptAttachment<'_>],
    ) -> Option<Result<Vec<Value>, String>> {
        let current = model_option(config_options)
            .and_then(|option| {
                let id = option.get("currentValue")?.as_str()?;
                let name = select_values(option)
                    .into_iter()
                    .find(|(value, _)| value == id)
                    .map(|(_, name)| name);
                Some((id.to_owned(), name))
            })
            .or_else(|| {
                let models = models?;
                let id = models.current_model_id.trim();
                if id.is_empty() {
                    return None;
                }
                let name = models
                    .available
                    .iter()
                    .find(|(value, _, _)| value == id)
                    .map(|(_, name, _)| name.clone());
                Some((id.to_owned(), name))
            });
        Some(antigravity_prompt::attachment_blocks(
            init,
            current
                .as_ref()
                .map(|(id, name)| (id.as_str(), name.as_deref())),
            attachments,
            cfg!(windows),
        ))
    }
}
