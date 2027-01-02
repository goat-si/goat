//! The Codex engine factory: per-instance options, Codex home layout and the launch for one
//! `codex app-server`.

use super::fence::{self, Purpose};
use super::*;
use goat2_engine_api::vault_fence::ProgramFence;

/// Starts one `codex app-server` per thread.
#[derive(Clone, Default)]
pub struct CodexEngineFactory {
    pub options: CodexEngineOptions,
    warm: Option<Arc<prewarm::Reservation>>,
    auth: std::sync::Arc<crate::auth::AuthFlows>,
    /// The model endpoint each instance's last probe read when it leaves OpenAI
    /// ([goat2_engine_api::EngineFactory::model_route]).
    routes: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    /// Per-config-home hook config generations and salted `hookId` derivation (src/hooks.rs).
    hooks_generations: std::sync::Arc<crate::hooks::HooksGenerations>,
    /// Per-instance failure latch for native background pre-compaction (src/compaction.rs).
    async_compaction_latch: std::sync::Arc<crate::compaction::AsyncCompactionLatch>,
    /// One redemption of a limit reset per instance at a time (src/reset_credits.rs).
    reset_gates: std::sync::Arc<crate::reset_credits::RedemptionGates>,
    /// Per-instance `model_catalog_json` / models cache invalidated on client reconnect.
    model_catalog_cache: std::sync::Arc<crate::catalog_cache::ModelCatalogCache>,
}

impl CodexEngineFactory {
    pub fn new(options: CodexEngineOptions) -> Self {
        Self {
            options,
            warm: None,
            auth: Default::default(),
            routes: Default::default(),
            hooks_generations: Default::default(),
            async_compaction_latch: Default::default(),
            reset_gates: Default::default(),
            model_catalog_cache: Default::default(),
        }
    }

    /// Shared per-instance `model_catalog_json` / models cache (invalidated on client reconnect).
    pub fn model_catalog_cache(&self) -> &std::sync::Arc<crate::catalog_cache::ModelCatalogCache> {
        &self.model_catalog_cache
    }

    /// Shared grant coordinator (pending gateway OAuth logins + logout revocation epochs).
    pub fn grants(&self) -> &std::sync::Arc<crate::auth_hygiene::GrantCoordinator> {
        self.auth.grants()
    }

    /// A successful Codex refresh can clear a refused ChatGPT sign-in. An API key refusal needs a
    /// successful turn, replacement key or sign-out.
    async fn still_rejected(
        &self,
        probe: &goat2_contracts::ProviderProbeResult,
        target: &goat2_engine_api::ProviderTarget,
    ) -> bool {
        let instance = target.instance_id.as_str();
        if !self.auth.rejected.contains(instance) {
            return false;
        }
        let chatgpt = probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Authenticated
            && probe.auth.auth_type.as_deref() == Some("chatgpt");
        if !chatgpt {
            return true;
        }
        !self.auth.confirm_sign_in(&self.options, target).await
    }

    /// Start a typed [CodexSession] directly (used by callers invoking Codex-specific RPCs such as
    /// `thread/metadata/list` without downcasting an `EngineHandle`).
    pub async fn start_codex(
        &self,
        spec: SessionSpec,
    ) -> Result<
        (
            CodexSession,
            mpsc::UnboundedReceiver<EngineEvent>,
            EngineRef,
        ),
        EngineError,
    > {
        super::start::start_codex_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.auth.rejected),
            super::start::CodexOpenMode::Normal,
            Arc::clone(&self.hooks_generations),
            Arc::clone(&self.async_compaction_latch),
            Arc::clone(&self.model_catalog_cache),
            Arc::clone(&self.auth.grants),
            self.warm.clone(),
        )
        .await
    }
}

#[async_trait]
impl EngineFactory for CodexEngineFactory {
    fn prewarm_new_thread(&self, spec: &SessionSpec) -> Option<Arc<dyn EngineFactory>> {
        let home = crate::hooks::resolved_config_home(&self.options, spec.instance.as_ref());
        let warm = prewarm::Reservation::start(self, spec, self.hooks_generations.current(&home))?;
        Some(Arc::new(Self {
            warm: Some(warm),
            ..self.clone()
        }))
    }

    fn supports_plan_mode(&self, _: &str, _: &goat2_contracts::ProviderProbeResult) -> bool {
        true
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.auth.rejected),
            super::start::CodexOpenMode::Normal,
            Arc::clone(&self.hooks_generations),
            Arc::clone(&self.async_compaction_latch),
            Arc::clone(&self.model_catalog_cache),
            Arc::clone(&self.auth.grants),
            self.warm.clone(),
        )
        .await
    }

    fn supports_strict_mcp_session(&self) -> bool {
        true
    }

    /// [super::skill_scope] verifies disabled skills again before opening the thread.
    fn enforces_skill_scope(&self) -> bool {
        true
    }

    async fn start_strict_mcp_session(
        &self,
        mut spec: SessionSpec,
        allowed_goat_mcp_tools: Vec<String>,
    ) -> Result<EngineHandle, EngineError> {
        if allowed_goat_mcp_tools.is_empty() {
            return Err(EngineError::StartFailed(
                "strict_mcp_session requires at least one allowed tool".into(),
            ));
        }
        spec.external_mcp_servers.clear();
        spec.skills = goat2_engine_api::SessionSkills::default();
        spec.native_subagent_limit = Some(0);
        spec.engine.runtime_mode = RuntimeMode::ApprovalRequired;
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.auth.rejected),
            super::start::CodexOpenMode::StrictMcp(allowed_goat_mcp_tools),
            Arc::clone(&self.hooks_generations),
            Arc::clone(&self.async_compaction_latch),
            Arc::clone(&self.model_catalog_cache),
            Arc::clone(&self.auth.grants),
            None,
        )
        .await
    }

    fn supports_bot_api_confinement(&self) -> bool {
        // Confined sessions omit GOAT MCP, disable user servers, tools and native subagents, and
        // require approval. The driver declines all provider requests.
        true
    }

    async fn start_bot_api_confined(
        &self,
        mut spec: SessionSpec,
    ) -> Result<EngineHandle, EngineError> {
        spec.external_mcp_servers.clear();
        spec.skills = goat2_engine_api::SessionSkills::default();
        spec.native_subagent_limit = Some(0);
        spec.prompt_suggestions = false;
        spec.engine.runtime_mode = RuntimeMode::ApprovalRequired;
        spec.engine.interaction_mode = None;
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.auth.rejected),
            super::start::CodexOpenMode::BotApiConfined,
            Arc::clone(&self.hooks_generations),
            Arc::clone(&self.async_compaction_latch),
            Arc::clone(&self.model_catalog_cache),
            Arc::clone(&self.auth.grants),
            None,
        )
        .await
    }

    /// `thread/fork` on a short-lived app-server of the target instance (src/engine/fork.rs).
    async fn fork(
        &self,
        spec: goat2_engine_api::NativeForkSpec,
    ) -> Result<goat2_contracts::EngineRef, EngineError> {
        super::fork::fork_thread(self.options.clone(), spec).await
    }

    async fn remove_session(
        &self,
        removal: goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        super::remove::remove_thread(self.options.clone(), removal).await
    }

    /// Keep instructions and memory out of thread/start and thread/resume.
    /// [CodexSession::start_turn_gated] protects the additionalContext sent on each turn.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// The start writes no memory (see [Self::send_gate_support]), so the gate is not used here:
    /// the host passes the session's memory policy again with every gated turn.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let _ = gate;
        self.start(spec).await
    }

    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        if session.driver != EngineDriver::Codex {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        runtime::validate_model_selection(&engine.model_selection)
            .map_err(|e| EngineError::NotAllowed(e.to_string()))?;
        let layout = instance_layout(&self.options, Some(target));
        if let Some(layout) = &layout {
            materialize(layout).map_err(EngineError::StartFailed)?;
        }
        let options = instance_options(&self.options, target.launch.as_ref());
        let launch = base_launch(&options, &options.program, PathBuf::new(), layout.as_ref());
        let env = std::env::vars_os()
            .chain(launch.env_set)
            .filter(|(key, _)| {
                !launch.env_remove.contains(key)
                    && !launch
                        .env_remove_prefixes
                        .iter()
                        .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
            })
            .collect();
        // The same configuration as GOAT's app-server: the overlay's marketplace override, then
        // the factory's and instance's config overrides, then the thread's runtime mode (sent
        // with every turn to the app-server), before the subcommand.
        let mut args: Vec<OsString> = layout
            .as_ref()
            .map(HomeLayout::launch_args)
            .unwrap_or_default();
        args.extend(config_overrides(&crate::launch_control::config_form(
            &options.extra_args,
            Path::new(&engine.cwd),
        )));
        args.extend(crate::runtime::terminal_overrides(
            engine.runtime_mode.clone(),
        ));
        if goat2_engine_api::service_tier_policy::is_priority_tier_disallowed_model(
            &engine.model_selection.model,
        ) {
            goat2_engine_api::service_tier_policy::strip_codex_fast_cli_os_args(&mut args);
            args.extend(["-c".into(), "service_tier=\"default\"".into()]);
        }
        for path in engine.additional_workspace_roots.iter().flatten() {
            args.extend(["--add-dir".into(), path.into()]);
        }
        args.extend(["resume".into(), session.id.clone().into()]);
        Ok(TerminalLaunch {
            program: launch.program,
            args,
            env,
            display_args: vec!["resume".into(), session.id.clone()],
        })
    }

    /// v1 `CodexProviderCapabilitiesV2` (src/capabilities.rs, compared whole by a test).
    fn capabilities(&self) -> crate::contract::ProviderCapabilities {
        crate::capabilities::codex_capabilities()
    }

    /// Codex MCP tool approvals carry verified server/tool identity and screen calls are redacted.
    fn screen_approval_identity(&self) -> bool {
        true
    }

    /// v1 `CodexTextGeneration` (src/text_generation.rs): one `codex exec` per call.
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        crate::text_generation::generate(&self.options, target, request).await
    }

    /// Read off the codex exec that [Self::generate_text_isolated] makes (src/text_generation.rs).
    fn text_completion_isolation(
        &self,
        target: &ProviderTarget,
    ) -> Option<goat2_engine_api::TextCompletionIsolation> {
        crate::text_generation::completion_isolation(&self.options, target)
    }

    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        crate::text_generation::generate_isolated(&self.options, target, request).await
    }

    async fn consume_reset_credit(
        &self,
        target: &ProviderTarget,
        req: goat2_engine_api::ConsumeResetCreditRequest,
    ) -> Result<goat2_engine_api::ConsumeResetCreditOutcome, EngineError> {
        crate::reset_credits::consume(&self.options, &self.reset_gates, target, req).await
    }

    async fn checked_program(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Option<std::path::PathBuf> {
        let options = instance_options(&self.options, target.launch.as_ref());
        crate::probe::resolve_binary(&options.program, &options).map(Into::into)
    }

    /// v1 `checkCodexProviderStatus` (src/probe.rs): install, version, sign-in and Codex's own
    /// model catalog, from a short-lived app-server.
    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe(&self.options).await)
    }

    /// [Self::probe] for one instance: its launch settings and its own Codex home (v1 probes each
    /// instance with its CODEX_HOME; a second account's sign-in differs from the first).
    async fn probe_instance(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let mut result = crate::probe::probe_instance(&self.options, target).await;
        if self.still_rejected(&result, target).await {
            crate::probe::mark_rejected(&mut result);
        }
        Ok(result)
    }

    async fn probe_workspace(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        cwd: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        crate::probe::probe_workspace(&self.options, target, cwd).await
    }

    async fn probe_instance_full(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        _options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        let (mut outcome, route) =
            crate::probe::probe_instance_full_route(&self.options, target).await;
        {
            let mut routes = self.routes.lock().unwrap_or_else(|p| p.into_inner());
            match route {
                Some(route) => routes.insert(target.instance_id.as_str().to_owned(), route),
                None => routes.remove(target.instance_id.as_str()),
            };
        }
        if self.still_rejected(&outcome.probe, target).await {
            crate::probe::mark_rejected(&mut outcome.probe);
            if outcome.probe.auth.status
                == goat2_contracts::ServerProviderAuthStatus::Unauthenticated
            {
                outcome.usage = goat2_engine_api::ProbeUsageUpdate::Clear;
            }
        }
        Ok(outcome)
    }

    fn model_route(&self, target: &goat2_engine_api::ProviderTarget) -> Option<String> {
        self.routes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(target.instance_id.as_str())
            .cloned()
    }

    /// GOAT signs in to Codex through Codex's own login (src/auth.rs); install comes later.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        goat2_contracts::ProviderSetup {
            can_authenticate: true,
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        Ok(self.auth.methods(&self.options, target).await)
    }

    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth
            .start(&self.options, target, method_id, updates)
            .await
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.cancel(&self.options, target, flow_id).await
    }

    async fn auth_logout(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.logout(&self.options, target).await
    }

    /// v1 provider.auth.respond: the API key for the api-key method's Credentials interaction.
    /// Codex has no browser or terminal interaction to answer.
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if !matches!(
            response,
            goat2_contracts::ProviderAuthResponse::Credentials { .. }
        ) {
            return Err(EngineError::Unsupported("auth_respond".into()));
        }
        self.auth
            .respond(target, flow_id, interaction_id, response)
            .await
    }

    /// v1 provider.auth.complete: the address the browser was sent back to after a ChatGPT browser
    /// sign-in, delivered to Codex's own login server on this machine.
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth
            .complete(&self.options, target, flow_id, callback_url)
            .await
    }

    /// The instance's CODEX_HOME: an instance with a private home shares the rest of the shared home but keeps its own
    /// auth.json. No system store is shared between two homes: with cli_auth_credentials_store set to keyring, Codex
    /// names the keyring entry after a hash of the canonical CODEX_HOME.
    fn credential_home(&self, target: &ProviderTarget) -> Option<PathBuf> {
        const ELSEWHERE: [&str; 6] = [
            "CODEX_HOME",
            "HOME",
            "USERPROFILE",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
        ];
        if target.launch_sets(&ELSEWHERE) {
            return None;
        }
        let home = match target.home {
            Some(_) => instance_layout(&self.options, Some(target))?
                .codex_home()?
                .to_path_buf(),
            None => crate::hooks::resolved_config_home(&self.options, Some(target)),
        };
        goat2_engine_api::private_fs::is_unshared_file(&home.join("auth.json")).then_some(home)
    }

    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        let system = Path::new(account_files::SYSTEM_FOLDER);
        account_files::account_files(&self.options, target, system)
    }

    fn vault_fence_support(
        &self,
        target: &ProviderTarget,
    ) -> goat2_engine_api::vault_fence::VaultFenceSupport {
        fence::support(&self.options, target)
    }

    fn codex_config_home(&self, target: &ProviderTarget) -> Option<PathBuf> {
        Some(crate::hooks::resolved_config_home(
            &self.options,
            Some(target),
        ))
    }

    async fn list_codex_hooks(
        &self,
        target: &ProviderTarget,
        cwds: &[String],
    ) -> Result<goat2_contracts::CodexHooksResult, EngineError> {
        crate::hooks::list_hooks(&self.options, target, cwds, &self.hooks_generations).await
    }

    async fn update_codex_hooks(
        &self,
        target: &ProviderTarget,
        cwds: &[String],
        updates: &[goat2_contracts::CodexHookStateUpdate],
    ) -> Result<goat2_contracts::CodexHooksResult, EngineError> {
        crate::hooks::update_hooks(
            &self.options,
            target,
            cwds,
            updates,
            &self.hooks_generations,
        )
        .await
    }
}

/// Forward config overrides and feature toggles before the CLI subcommand. Leave app-server flags
/// with the engine.
pub fn config_overrides(args: &[OsString]) -> Vec<OsString> {
    const WITH_VALUE: [&str; 4] = ["-c", "--config", "--enable", "--disable"];
    let mut out = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.to_string_lossy();
        if WITH_VALUE.contains(&text.as_ref()) {
            if let Some(value) = words.next() {
                out.extend([word.clone(), value.clone()]);
            }
        } else if WITH_VALUE[1..]
            .iter()
            .any(|flag| text.starts_with(&format!("{flag}=")))
            || (text.starts_with("-c") && !text.starts_with("--") && text.len() > 2)
        {
            out.push(word.clone());
        }
    }
    out
}

/// Prepend home arguments so explicit launch overrides win. Set CODEX_HOME last.
pub(crate) fn base_launch(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: PathBuf,
    layout: Option<&HomeLayout>,
) -> Launch {
    let mut launch = Launch::new(program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["OPENAI_API_KEY", "CODEX_API_KEY"]);
    for arg in ["app-server", "-c", "thread_unload_delay_secs=0"] {
        launch = launch.arg(arg);
    }
    if let Some(layout) = layout {
        launch.args.extend(layout.launch_args());
    }
    launch.args.extend(crate::launch_control::config_form(
        &options.extra_args,
        &cwd,
    ));
    launch.cwd = Some(cwd);
    launch.kill_grace = options.kill_grace;
    // v1 codexAppServerEnvironment: the originator first, the supplied environment may override.
    launch.env_set.push((
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE".into(),
        CODEX_ORIGINATOR.into(),
    ));
    launch.env_set.extend(options.env_set.iter().cloned());
    if let Some(layout) = layout {
        layout.push_env(&mut launch.env_set);
    }
    launch.state_dirs = crate::log_files::state_dirs(options, layout, &launch.env_set);
    launch
}

/// The factory's options for one provider instance: its binary, and its arguments and
/// environment after the factory's (v1 `codexAppServerArgs` puts the instance's launch arguments
/// after GOAT's own).
pub(crate) fn instance_options(
    options: &CodexEngineOptions,
    launch: Option<&LaunchSpec>,
) -> CodexEngineOptions {
    let mut out = options.clone();
    if let Some(launch) = launch {
        if let Some(binary) = &launch.binary {
            out.program = binary.clone();
        }
        out.extra_args
            .extend(launch.args.iter().map(OsString::from));
        out.env_set.extend(
            launch
                .env
                .iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        );
    }
    #[cfg(windows)]
    if launch.is_none_or(|spec| spec.binary.is_none()) {
        crate::windows_program::use_installed_fallback(
            &mut out,
            &goat2_engine_api::windows_installs::host_std_folders(),
            crate::windows_program::standalone_install,
            crate::windows_program::registered_desktop_root,
        );
    }
    out
}

/// Resolve the shared home from the target, factory, host or `~/.codex` in that order. Leave the
/// default instance unchanged when neither home is specified.
pub(crate) fn instance_layout(
    options: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
) -> Option<HomeLayout> {
    let target = target?;
    if target.home.is_none() && target.shared_home.is_none() {
        return None;
    }
    let env = |name: &str| {
        options
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| PathBuf::from(v))
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty())
    };
    let shared = target.shared_home.clone().or_else(|| env("CODEX_HOME"));
    // Windows usually has no HOME (PC1's host runs without one): the profile folder, as Codex's
    // own home lookup uses there; empty would put `.codex` under the host's working folder.
    let user_home = env("HOME")
        .or_else(|| env("USERPROFILE"))
        .unwrap_or_default();
    Some(home_layout::resolve(
        shared.as_deref(),
        target.home.as_deref(),
        &user_home,
    ))
}

/// v1 materializes the instance's home before it starts or probes it (CodexAdapterV2.ts:598-608,
/// CodexDriver.ts:310); the message names no path (home paths are never shown or logged).
pub(crate) fn materialize(layout: &HomeLayout) -> Result<(), String> {
    layout
        .materialize()
        .map(|_| ())
        .map_err(|e| format!("Failed to materialize the Codex shadow home: {e}."))
}

/// The launch for one session: the instance's home ([instance_layout], from the factory's own
/// settings so an instance's environment cannot move the shared home) and options
/// ([instance_options]) through [base_launch], with the redactor for its private home.
pub(super) fn launch_for(
    own: &CodexEngineOptions,
    spec: &SessionSpec,
    purpose: Purpose,
) -> Result<(Launch, Redactor), EngineError> {
    let layout = instance_layout(own, spec.instance.as_ref());
    if let Some(layout) = &layout {
        materialize(layout).map_err(EngineError::StartFailed)?;
    }
    // After the layout, so the home exists and its canonical spelling is known too.
    // Attach redactable external MCP secrets before open_thread so diagnostic_ref, redact_error,
    // and redact_event scrub opaque MCP secrets from the very first RPC.
    let redact = Redactor::for_layout(layout.as_ref()).with_extra_secrets(
        spec.external_mcp_servers
            .iter()
            .flat_map(goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values)
            .map(str::to_owned),
    );
    let mut options = own.clone();
    options.env_set.extend(
        spec.skills
            .safe_env()
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    let options = instance_options(&options, spec.launch());
    let mut launch = base_launch(
        &options,
        &options.program,
        PathBuf::from(&spec.engine.cwd),
        layout.as_ref(),
    );
    if goat2_engine_api::service_tier_policy::is_priority_tier_disallowed_model(
        &spec.engine.model_selection.model,
    ) {
        goat2_engine_api::service_tier_policy::strip_codex_fast_cli_os_args(&mut launch.args);
    }
    match &spec.vault_fence {
        Some(request) => launch.fence = ProgramFence::Session(request.clone()),
        None => fence::set(&mut launch, own, spec.instance.as_ref(), purpose)
            .map_err(EngineError::StartFailed)?,
    }
    Ok((launch, redact))
}

#[cfg(test)]
mod originator_tests {
    use super::*;

    #[test]
    fn app_server_sends_the_goat2_originator() {
        assert_eq!(CODEX_ORIGINATOR, "goat2");
        let launch = base_launch(
            &CodexEngineOptions::default(),
            Path::new("codex"),
            PathBuf::from("/workspace"),
            None,
        );
        assert!(launch.env_set.iter().any(|(key, value)| {
            key == "CODEX_INTERNAL_ORIGINATOR_OVERRIDE" && value == "goat2"
        }));
    }
}

#[cfg(test)]
mod credential_home_tests {
    use super::*;

    #[test]
    fn a_sign_in_lives_in_the_private_home_and_not_in_the_shared_one() {
        let root =
            std::env::temp_dir().join(format!("goat2-codex-cred-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let (shared, own) = (root.join("shared"), root.join("own"));
        for home in [&shared, &own] {
            std::fs::create_dir(home).unwrap();
        }
        let options = CodexEngineOptions {
            env_set: vec![("CODEX_HOME".into(), shared.clone().into_os_string())],
            ..CodexEngineOptions::default()
        };
        let factory = CodexEngineFactory::new(options);
        let target = |home: Option<&Path>| ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex-work"),
            launch: None,
            home: home.map(Path::to_path_buf),
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let private = target(Some(&own));
        assert_eq!(factory.credential_home(&private), Some(own.clone()));
        let default = target(None);
        assert_eq!(factory.credential_home(&default), Some(shared.clone()));

        for name in ["CODEX_HOME", "OPENAI_API_KEY"] {
            let mut elsewhere = private.clone();
            elsewhere.launch = Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: [(name.to_owned(), "x".to_owned())].into(),
            });
            assert_eq!(factory.credential_home(&elsewhere), None, "{name}");
        }
        #[cfg(unix)]
        {
            std::fs::write(shared.join("auth.json"), "{}").unwrap();
            std::fs::hard_link(shared.join("auth.json"), own.join("auth.json")).unwrap();
            assert_eq!(
                factory.credential_home(&private),
                None,
                "one file, two homes"
            );
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
