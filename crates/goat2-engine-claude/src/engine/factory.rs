//! Driver options, [ClaudeEngineFactory] and its [EngineFactory] implementation, and per-instance launch options.

use super::*;
use goat2_engine_api::vault_fence::VaultFenceSupport;

/// Finds the saved file of an attachment (the host knows the thread folder).
pub type AttachmentResolver =
    Arc<dyn Fn(&ThreadId, &ChatAttachment) -> Option<PathBuf> + Send + Sync>;

/// Finds a thread's attachments folder (the host knows the thread folder).
pub type AttachmentsDir = Arc<dyn Fn(&ThreadId) -> Option<PathBuf> + Send + Sync>;

/// Driver options. Defaults carry v1's values.
#[derive(Clone)]
pub struct ClaudeEngineOptions {
    pub launch: LaunchOptions,
    /// v1 `CLAUDE_BOOT_TIMEOUT` (5 minutes).
    pub boot_timeout: Duration,
    /// v1 `CLAUDE_MCP_REGISTRATION_TIMEOUT` (90 seconds).
    pub mcp_registration_timeout: Duration,
    /// Deadline for `set_model`, `set_permission_mode` and `interrupt` answers (the Python SDK's
    /// 60 second default; the TS SDK has none).
    pub control_timeout: Duration,
    /// v1 `CLAUDE_STOP_CONFIRM_TIMEOUT_MS` (10 seconds): the deadline for the `interrupt` answer
    /// and, after the CLI is closed, for the stop to be confirmed.
    pub interrupt_settle_timeout: Duration,
    /// How long a steer waits for Claude's `command_lifecycle` acknowledgement.
    pub steer_ack_timeout: Duration,
    /// v1 `CLAUDE_GOAT_MCP_TOOL_TIMEOUT_MS` (65 minutes): GOAT's wait tools block up to an hour.
    pub mcp_tool_timeout_ms: u64,
    pub attachments: Option<AttachmentResolver>,
    /// Private root of the stable working-directory junctions used for a bracketed Windows
    /// project when PowerShell 7 is not on Claude's PATH (#5627). None keeps the pre-fix cwd.
    pub windows_cwd_link_root: Option<PathBuf>,
    /// The thread's attachments folder, readable by Claude through `--add-dir` (v1 passes
    /// `attachmentsDir` after the cwd, ClaudeAdapterV2.ts:737-743).
    pub attachments_dir: Option<AttachmentsDir>,
    /// Shared host-backed live eligibility policy for interactive CLI `ui_request` prompts.
    /// Defaults to empty (fail-closed) until attached via `EngineFactory::set_interactive_ui_policy`.
    pub interactive_ui_policy:
        Arc<std::sync::RwLock<Option<Arc<dyn goat2_engine_api::InteractiveUiPolicy>>>>,
    /// Bounded default timeout for bridged `ui_request` prompts (clamped to `<= 120s`).
    pub ui_request_timeout: Duration,
    /// Opt-in same-turn continuation using the `resumption-2026-10-08` beta header when a
    /// streaming turn stops on `pause_turn`, server timeout, or `max_tokens`.
    pub same_turn_resumption: bool,
    /// Test seam: called with the process generation and the raw line after a stdout line is
    /// received and before it is applied, so tests can hold a frame across a generation change.
    #[doc(hidden)]
    pub frame_hook: Option<FrameHook>,
    /// Test seam: called with each line after it is written to stdin and before the write is
    /// acknowledged, so tests can hold an acknowledgement while Claude's answer is read.
    #[doc(hidden)]
    pub write_hook: Option<WriteHook>,
    /// Test seam: overrides the Anthropic base URL used when verifying `api-key` and `setup-token`
    /// credentials so tests can verify against a local mock HTTP server.
    #[doc(hidden)]
    pub auth_verify_base_url: Option<String>,
}

/// See [ClaudeEngineOptions::write_hook].
pub type WriteHook = Arc<dyn Fn(&str) + Send + Sync>;

/// See [ClaudeEngineOptions::frame_hook].
pub type FrameHook = Arc<dyn Fn(u64, &str) + Send + Sync>;

impl Default for ClaudeEngineOptions {
    fn default() -> Self {
        Self {
            launch: LaunchOptions::default(),
            boot_timeout: Duration::from_secs(5 * 60),
            mcp_registration_timeout: Duration::from_secs(90),
            control_timeout: Duration::from_secs(60),
            interrupt_settle_timeout: Duration::from_secs(10),
            steer_ack_timeout: Duration::from_secs(10),
            mcp_tool_timeout_ms: 65 * 60 * 1000,
            attachments: None,
            windows_cwd_link_root: None,
            attachments_dir: None,
            interactive_ui_policy: Arc::new(std::sync::RwLock::new(None)),
            ui_request_timeout: ui_request::DEFAULT_UI_REQUEST_TIMEOUT,
            same_turn_resumption: false,
            frame_hook: None,
            write_hook: None,
            auth_verify_base_url: None,
        }
    }
}

impl std::fmt::Debug for ClaudeEngineOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeEngineOptions")
            .field("launch", &self.launch)
            .finish_non_exhaustive()
    }
}

/// Per-instance cached usage metadata populated by `get_usage` probes and live `rate_limit_event`
/// frames so concurrent sessions and probes merge cleanly without losing probed windows or
/// overwriting fresher live updates.
#[derive(Debug, Clone, Default)]
pub(super) struct CachedClaudeUsage {
    pub(super) names: usage::ClaudeScopedLimitNames,
    pub(super) windows: Vec<ProviderUsageWindow>,
    pub(super) last_live_ms: Option<i64>,
}

pub(super) type ClaudeUsageCache = Arc<Mutex<HashMap<String, CachedClaudeUsage>>>;
/// What the last authoritative probe of an instance said about its models.
#[derive(Debug, Default)]
pub(super) struct ProbedModels {
    /// Canonical slug to wire model (Bedrock and Vertex).
    pub(super) routes: BTreeMap<String, String>,
    /// Models that cannot run with thinking off ([crate::models::mandatory_thinking_models]).
    pub(super) mandatory_thinking: BTreeSet<String>,
}

pub(super) type ClaudeModelRoutes = Arc<Mutex<HashMap<String, ProbedModels>>>;

pub(super) fn resolve_instance_model_id(
    model_routes: &ClaudeModelRoutes,
    instance_id: &str,
    model_id: &str,
) -> String {
    model_routes
        .lock()
        .ok()
        .and_then(|map| {
            map.get(instance_id)
                .map(|probed| crate::models::resolve_routed_model(model_id, &probed.routes))
        })
        .unwrap_or_else(|| model_id.to_owned())
}

pub(super) fn apply_instance_model_route(
    model_routes: &ClaudeModelRoutes,
    instance_id: &str,
    model: &mut CompiledModel,
) {
    let mandatory = model_routes.lock().is_ok_and(|map| {
        map.get(instance_id).is_some_and(|probed| {
            crate::models::thinking_names(&model.api_model_id)
                .iter()
                .any(|name| probed.mandatory_thinking.contains(name))
        })
    });
    if mandatory {
        model.require_thinking();
    }
    model.api_model_id = resolve_instance_model_id(model_routes, instance_id, &model.api_model_id);
}

/// Starts one `claude` process per thread.
#[derive(Debug, Clone, Default)]
pub struct ClaudeEngineFactory {
    pub options: ClaudeEngineOptions,
    /// Running sign-ins, one per provider instance.
    auth: Arc<crate::auth::AuthFlows>,
    /// Probed scoped limit names and latest windows per provider instance.
    usage_cache: ClaudeUsageCache,
    /// Probed canonical-slug -> wire-model routes (Bedrock / Vertex) per provider instance.
    pub(super) model_routes: ClaudeModelRoutes,
    /// Per-instance failure latch for `precomputeCompactionEnabled` (src/pre_compaction.rs).
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
}

impl ClaudeEngineFactory {
    pub fn new(options: ClaudeEngineOptions) -> Self {
        Self {
            options,
            auth: Arc::default(),
            usage_cache: Arc::default(),
            model_routes: Arc::default(),
            pre_compaction_latch: Arc::default(),
        }
    }

    /// Start a Claude session and return the concrete [ClaudeSession] handle alongside its event
    /// stream and [EngineRef], enabling callers inside `goat2-engine-claude` (or typed host hooks)
    /// to invoke Claude-specific non-chat controls (`stop_task`, `rewind_files`,
    /// `get_context_usage`, `set_proactivity_level`) and background-work idle protection checks.
    pub async fn start_claude_session(
        &self,
        spec: SessionSpec,
    ) -> Result<
        (
            ClaudeSession,
            mpsc::UnboundedReceiver<EngineEvent>,
            EngineRef,
        ),
        EngineError,
    > {
        start_session_parts(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            Arc::clone(&self.pre_compaction_latch),
            None,
        )
        .await
    }
}

#[async_trait]
impl EngineFactory for ClaudeEngineFactory {
    fn supports_plan_mode(&self, _: &str, _: &goat2_contracts::ProviderProbeResult) -> bool {
        true
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            Arc::clone(&self.pre_compaction_latch),
            None,
        )
        .await
    }

    /// P0-01.8: the gate covers every write of the session's instructions (the `initialize` of
    /// the first start and of each reopen; see [Inner::spawn]).
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            Arc::clone(&self.pre_compaction_latch),
            gate,
        )
        .await
    }

    fn supports_strict_mcp_session(&self) -> bool {
        !crate::text_generation::has_managed_mcp_config()
    }

    async fn start_strict_mcp_session(
        &self,
        mut spec: SessionSpec,
        allowed_goat_mcp_tools: Vec<String>,
    ) -> Result<EngineHandle, EngineError> {
        if crate::text_generation::has_managed_mcp_config() {
            return Err(EngineError::Unsupported(
                "managed-mcp.json prevents --strict-mcp-config".into(),
            ));
        }
        if allowed_goat_mcp_tools.is_empty() {
            return Err(EngineError::StartFailed(
                "strict_mcp_session requires at least one allowed tool".into(),
            ));
        }
        spec.external_mcp_servers.clear();
        spec.skills = goat2_engine_api::SessionSkills::default();
        spec.native_subagent_limit = Some(0);
        spec.engine.runtime_mode = goat2_contracts::RuntimeMode::ApprovalRequired;
        start_session_with_strict(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            Arc::clone(&self.pre_compaction_latch),
            None,
            allowed_goat_mcp_tools,
        )
        .await
    }

    fn supports_bot_api_confinement(&self) -> bool {
        // `--strict-mcp-config` does not apply when a managed MCP file is present, so this
        // driver cannot prove zero MCP servers and answers false. Same rule as strict sessions.
        !crate::text_generation::has_managed_mcp_config()
    }

    async fn start_bot_api_confined(
        &self,
        mut spec: SessionSpec,
    ) -> Result<EngineHandle, EngineError> {
        if crate::text_generation::has_managed_mcp_config() {
            return Err(EngineError::Unsupported(
                "managed-mcp.json prevents --strict-mcp-config".into(),
            ));
        }
        spec.external_mcp_servers.clear();
        spec.skills = goat2_engine_api::SessionSkills::default();
        spec.native_subagent_limit = Some(0);
        spec.prompt_suggestions = false;
        spec.engine.runtime_mode = goat2_contracts::RuntimeMode::ApprovalRequired;
        spec.engine.interaction_mode = None;
        start_session_bot_api(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            Arc::clone(&self.pre_compaction_latch),
            None,
        )
        .await
    }

    async fn remove_session(
        &self,
        removal: goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(&removal.target));
        let Some(config) = crate::launch::resolve_claude_config_dir(&launch.env, None) else {
            return Ok(goat2_engine_api::SessionRemoved::NotComparable);
        };
        tokio::task::spawn_blocking(move || crate::session_removal::remove(&config, &removal))
            .await
            .map_err(|e| EngineError::Transport(format!("removing the Claude session: {e}")))?
    }

    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        if session.driver != EngineDriver::ClaudeAgent {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        let (mut launch, _) = instance_launch(&self.options.launch, Some(target));
        for path in engine.additional_workspace_roots.iter().flatten() {
            launch
                .launch_args
                .extend(["--add-dir".to_owned(), path.clone()]);
        }
        let mut compiled = CompiledModel::compile(&engine.model_selection);
        apply_instance_model_route(
            &self.model_routes,
            target.instance_id.as_str(),
            &mut compiled,
        );
        let args = crate::launch::terminal_resume_args(
            &launch,
            &engine.cwd,
            &compiled,
            PermissionMode::for_modes(engine.runtime_mode.clone(), engine.interaction_mode.clone()),
            &session.id,
        )
        .map_err(EngineError::StartFailed)?;
        crate::probe::terminal_program(&mut launch).map_err(EngineError::StartFailed)?;
        let (program, mut leading) = crate::probe::command_parts(&launch)
            .map_err(|_| EngineError::StartFailed("Could not resolve Claude Code.".into()))?;
        leading.extend(args);
        let (removed, overrides) = crate::probe::cli_env(&launch);
        let env = std::env::vars_os()
            .chain(
                overrides
                    .into_iter()
                    .map(|(key, value)| (key.into(), value.into())),
            )
            .filter(|(key, _)| {
                !removed.contains(key)
                    && !crate::launch::REMOVED_ENV_PREFIXES
                        .iter()
                        .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
            })
            .collect();
        Ok(TerminalLaunch {
            program,
            args: leading,
            env,
            display_args: vec!["--resume".into(), session.id.clone()],
        })
    }

    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::claude_capabilities()
    }

    /// Claude `can_use_tool` approvals carry verified tool identity, redact screen tool payloads,
    /// and suppress `always_allow` caching for screen calls.
    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn checked_program(&self, target: &ProviderTarget) -> Option<std::path::PathBuf> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        crate::probe::first_program(&launch)
    }

    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe(&self.options.launch).await)
    }

    /// The instance's own binary, environment and Claude home: a second account's sign-in
    /// state is read from its home, not the shared one.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        Ok(crate::probe::probe(&launch).await)
    }

    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        Ok(crate::probe::probe_workspace(&launch, cwd).await)
    }

    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        let probe_started_ms = util::now_ms();
        let crate::probe::ClaudeFullProbe {
            probe,
            mut usage,
            scoped_limit_names: names,
            model_routes: routes,
            mandatory_thinking,
        } = crate::probe::probe_with_usage(&launch, &target.instance_id).await;
        if let Some(routes) = routes
            && let Ok(mut route_map) = self.model_routes.lock()
        {
            if routes.is_empty() && mandatory_thinking.is_empty() {
                route_map.remove(target.instance_id.as_str());
            } else {
                let probed = ProbedModels {
                    routes,
                    mandatory_thinking,
                };
                route_map.insert(target.instance_id.to_string(), probed);
            }
        }
        if let Ok(mut cache) = self.usage_cache.lock() {
            match &mut usage {
                ProbeUsageUpdate::Clear => {
                    cache.remove(target.instance_id.as_str());
                }
                ProbeUsageUpdate::Snapshot(snapshot) if snapshot.status.is_none() => {
                    let entry = cache.entry(target.instance_id.to_string()).or_default();
                    entry.names = names.unwrap_or_default();
                    if entry
                        .last_live_ms
                        .is_some_and(|live_ms| live_ms > probe_started_ms)
                    {
                        // Live events arrived while the probe was in flight: add any probed-only
                        // windows and backfill missing resets_at without clobbering live values.
                        for probed_window in &snapshot.windows {
                            if let Some(existing) =
                                entry.windows.iter_mut().find(|w| w.id == probed_window.id)
                            {
                                if existing.resets_at.is_none() {
                                    existing.resets_at = probed_window.resets_at.clone();
                                }
                                if existing.window_duration_mins.is_none() {
                                    existing.window_duration_mins =
                                        probed_window.window_duration_mins;
                                }
                            } else {
                                entry.windows.push(probed_window.clone());
                            }
                        }
                        usage::sort_usage_windows(&mut entry.windows);
                        snapshot.windows = entry.windows.clone();
                    } else {
                        entry.windows = snapshot.windows.clone();
                        usage::sort_usage_windows(&mut entry.windows);
                    }
                }
                _ => {}
            }
        }
        Ok(ProbeOutcome { probe, usage })
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        mut request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        request.model = resolve_instance_model_id(
            &self.model_routes,
            target.instance_id.as_str(),
            &request.model,
        );
        crate::text_generation::generate(&self.options, target, request).await
    }

    /// GOAT Artifacts P3: read off the `claude -p` launch [Self::generate_text] makes (`--tools ""`,
    /// `--strict-mcp-config` unless a managed MCP config exists, hooks off, empty private folder).
    fn text_completion_isolation(
        &self,
        _target: &ProviderTarget,
    ) -> Option<goat2_engine_api::TextCompletionIsolation> {
        Some(crate::text_generation::completion_isolation())
    }

    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        mut request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        request.model = resolve_instance_model_id(
            &self.model_routes,
            target.instance_id.as_str(),
            &request.model,
        );
        crate::text_generation::generate_isolated(&self.options, target, request).await
    }

    /// v1 Claude setup: GOAT signs in through the Claude CLI; it does not install it.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        goat2_contracts::ProviderSetup {
            can_authenticate: cfg!(any(unix, windows)),
            can_install: false,
            documentation_url: None,
        }
    }

    fn set_sign_in_environment_store(
        &self,
        store: Arc<dyn goat2_engine_api::SignInEnvironmentStore>,
    ) {
        self.auth.set_environment_store(store);
    }

    fn set_interactive_ui_policy(&self, policy: Arc<dyn goat2_engine_api::InteractiveUiPolicy>) {
        if let Ok(mut slot) = self.options.interactive_ui_policy.write() {
            *slot = Some(policy);
        }
    }

    async fn auth_methods(
        &self,
        _target: &ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        Ok(crate::auth::methods())
    }

    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: tokio::sync::mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        self.auth.start(launch, target, method_id, updates).await
    }

    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth
            .respond_with_verify_base(
                target,
                flow_id,
                interaction_id,
                response,
                self.options.auth_verify_base_url.as_deref(),
            )
            .await
    }

    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.complete(target, flow_id, callback_url).await
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.cancel(target, flow_id)
    }

    async fn auth_logout(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if let Ok(mut cache) = self.usage_cache.lock() {
            cache.remove(target.instance_id.as_str());
        }
        if let Ok(mut route_map) = self.model_routes.lock() {
            route_map.remove(target.instance_id.as_str());
        }
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        self.auth.logout(&launch, target).await
    }

    /// Claude's config folder. No system store is shared between two folders: Claude Code keeps the sign-in in the
    /// folder's .credentials.json, and on macOS in a Keychain item whose name carries a hash of CLAUDE_CONFIG_DIR.
    fn credential_home(&self, target: &ProviderTarget) -> Option<PathBuf> {
        const ELSEWHERE: [&str; 7] = [
            "CLAUDE_CONFIG_DIR",
            "HOME",
            "USERPROFILE",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
        ];
        if target.launch_sets(&ELSEWHERE) {
            return None;
        }
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        crate::launch::resolve_claude_config_dir(&launch.env, None).filter(|home| {
            goat2_engine_api::private_fs::is_unshared_file(&home.join(".credentials.json"))
        })
    }

    fn vault_fence_support(&self, target: &ProviderTarget) -> VaultFenceSupport {
        let has_own = crate::process::orphans::CLAUDE_CREDENTIAL_ENV;
        if cfg!(target_os = "macos") && !target.launch_sets(&has_own) {
            VaultFenceSupport::KeychainSignIn
        } else {
            VaultFenceSupport::Unsupported
        }
    }

    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        account_files::account_files(&self.options.launch, target)
    }
}

/// Launch options for a provider instance: its launch spec over the driver's options, then its
/// Claude home as `CLAUDE_CONFIG_DIR` (v1 `makeClaudeEnvironment`, ClaudeHome.ts:33-46: a set
/// home beats an inherited `CLAUDE_CONFIG_DIR`; `HOME` is left alone so macOS Keychain sign-in
/// keeps working). The home is the one the person set for the instance (`shared_home`, v1
/// `homePath`), else the host's private folder for a non-default instance (`home`); with
/// neither, the environment decides. Returns whether the home came from the target, whose path
/// is then kept out of every message the driver hands out (host rule: home paths are never
/// stored or logged).
pub fn instance_launch(
    base: &LaunchOptions,
    target: Option<&ProviderTarget>,
) -> (LaunchOptions, bool) {
    let mut launch = base.clone();
    let Some(target) = target else {
        return (launch, false);
    };
    launch.account = Some(target.instance_id.as_str().to_owned());
    if let Some(spec) = &target.launch {
        if let Some(binary) = &spec.binary {
            launch.binary = binary.clone();
        }
        launch.launch_args.extend(spec.args.iter().cloned());
        launch
            .env
            .extend(spec.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let home = [&target.shared_home, &target.home]
        .into_iter()
        .flatten()
        .find(|path| !path.as_os_str().is_empty());
    match home {
        Some(home) => {
            launch.env.push((
                "CLAUDE_CONFIG_DIR".to_string(),
                home.to_string_lossy().into_owned(),
            ));
            (launch, true)
        }
        None => (launch, false),
    }
}

#[cfg(test)]
mod credential_home_tests {
    use std::path::Path;

    use super::*;

    fn target(shared: Option<&Path>, home: Option<&Path>) -> ProviderTarget {
        ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("claude-work"),
            launch: None,
            home: home.map(Path::to_path_buf),
            shared_home: shared.map(Path::to_path_buf),
            server_url: None,
            server_password: None,
        }
    }

    #[test]
    fn a_sign_in_lives_in_the_folder_claude_runs_with() {
        let dir = tempfile::tempdir().unwrap();
        let (default, shared, own) = (
            dir.path().join("default"),
            dir.path().join("shared"),
            dir.path().join("own"),
        );
        for home in [&default, &shared, &own] {
            std::fs::create_dir(home).unwrap();
        }
        let mut options = ClaudeEngineOptions::default();
        options.launch.env.push((
            "CLAUDE_CONFIG_DIR".into(),
            default.to_string_lossy().into_owned(),
        ));
        let factory = ClaudeEngineFactory::new(options);
        // The folder a person set wins over the private one, as at a launch.
        let both = target(Some(&shared), Some(&own));
        assert_eq!(factory.credential_home(&both), Some(shared));
        let private = target(None, Some(&own));
        assert_eq!(factory.credential_home(&private), Some(own.clone()));
        assert_eq!(factory.credential_home(&target(None, None)), Some(default));

        for name in ["HOME", "CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN"] {
            let mut elsewhere = private.clone();
            elsewhere.launch = Some(goat2_engine_api::LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: [(name.to_owned(), "x".to_owned())].into(),
            });
            assert_eq!(factory.credential_home(&elsewhere), None, "{name}");
        }
        #[cfg(unix)]
        {
            std::fs::write(dir.path().join("elsewhere.json"), "{}").unwrap();
            std::os::unix::fs::symlink(
                dir.path().join("elsewhere.json"),
                own.join(".credentials.json"),
            )
            .unwrap();
            assert_eq!(factory.credential_home(&private), None, "a linked file");
        }
    }
}
