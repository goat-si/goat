use super::*;

/// Host-backed storage for per-instance environment credentials saved by an in-app sign-in flow
/// (for example Claude `setup-token` / `api-key`, or ACP `env_var` methods).
/// Values are written privately and tagged separately from user-configured environment variables so
/// sign-out removes only GOAT-managed sign-in values and never overwrites user-set keys.
pub trait SignInEnvironmentStore: Send + Sync {
    /// Save `values` into `instance_id`'s private sign-in environment. Fails if any key is already
    /// set as a user-managed environment variable outside GOAT's sign-in store.
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String>;

    /// Remove only the environment variable names previously saved by GOAT sign-in for
    /// `instance_id`. Returns the removed variable names.
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String>;
}

/// Whether an interactive CLI `ui_request` control prompt may be bridged to the host UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractiveUiEligibility {
    /// Eligible owner-operated interactive thread with a live UI client.
    Allowed,
    /// Thread does not exist or its ownership cannot be verified.
    UnknownThread,
    /// Non-owner thread (bot, worker, subagent, side chat, or remotely launched thread).
    NonOwnerThread,
    /// Restricted capability ceiling or external/untrusted channel lineage.
    RestrictedOrExternal,
    /// Headless or non-interactive host with no live interactive UI surface.
    Headless,
}

impl InteractiveUiEligibility {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }

    pub fn reason_code(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::UnknownThread => "unknown_thread",
            Self::NonOwnerThread => "non_owner_thread",
            Self::RestrictedOrExternal => "restricted_or_external",
            Self::Headless => "headless",
        }
    }

    pub fn evaluate(
        is_owner_user_thread: bool,
        is_personal_unrestricted: bool,
        has_live_ui_client: bool,
    ) -> Self {
        if !is_owner_user_thread {
            Self::NonOwnerThread
        } else if !is_personal_unrestricted {
            Self::RestrictedOrExternal
        } else if !has_live_ui_client {
            Self::Headless
        } else {
            Self::Allowed
        }
    }

    pub fn evaluate_card(
        card: Option<&goat2_contracts::ThreadCard>,
        is_personal_unrestricted: bool,
        has_live_ui_client: bool,
    ) -> Self {
        let Some(c) = card else {
            return Self::UnknownThread;
        };
        let owner = c.kind == goat2_contracts::ThreadKind::User
            && c.parent.is_none()
            && c.launched_by.is_none()
            && c.bot_id.is_none()
            && c.side_chat_of.is_none();
        Self::evaluate(owner, is_personal_unrestricted, has_live_ui_client)
    }
}

/// One redemption of an earned rate-limit reset ([EngineFactory::consume_reset_credit]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumeResetCreditRequest {
    /// The provider's opaque id of the reset to redeem; None lets the provider pick the next one.
    pub credit_id: Option<String>,
    /// Names one attempt. A retry of the same attempt sends the same key, so it never spends twice.
    pub idempotency_key: String,
    /// The provider account the person saw the reset on. The driver redeems nothing when this is
    /// None, or the instance is signed in to another account or to one the provider does not name.
    pub expected_account_id: Option<String>,
}

/// What a redemption did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumeResetCreditOutcome {
    /// A reset was spent and the account's limits started over.
    Reset,
    /// No limit can be reset now; nothing was spent.
    NothingToReset,
    /// The account has no reset to spend.
    NoCredit,
    /// This attempt already spent its reset earlier.
    AlreadyRedeemed,
}

/// Host-backed live eligibility policy for interactive CLI `ui_request` prompts.
///
/// Drivers default to fail-closed when no policy is attached.
pub trait InteractiveUiPolicy: Send + Sync {
    fn check_thread(&self, thread_id: &ThreadId) -> InteractiveUiEligibility;
}

/// Starts engine processes. One process per thread.
#[async_trait]
pub trait EngineFactory: Send + Sync + 'static {
    /// Attach the host's private sign-in environment store for drivers that support in-app
    /// credential/token methods (Claude, etc.). Default is a no-op.
    fn set_sign_in_environment_store(&self, _store: std::sync::Arc<dyn SignInEnvironmentStore>) {}
    /// Attach the host's live interactive UI eligibility policy for drivers that bridge CLI
    /// `ui_request` control prompts. Default is a no-op (fail-closed).
    fn set_interactive_ui_policy(&self, _policy: std::sync::Arc<dyn InteractiveUiPolicy>) {}
    /// Optional single-start factory. Only an admitted new user thread may overlap a
    /// bare process launch with session preparation. No protocol writes before start.
    fn prewarm_new_thread(&self, _spec: &SessionSpec) -> Option<std::sync::Arc<dyn EngineFactory>> {
        None
    }

    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError>;
    /// B-13: whether [Self::cache_keepwarm_ping] and [Self::cache_expiry_compact] work for this
    /// driver. The host offers the bot cache policy only when one engine says so. Default false.
    fn supports_cache_keepwarm(&self) -> bool {
        false
    }
    /// B-13 1-hour prompt-cache keepwarm: one request that re-reads the cached prompt prefix of
    /// the conversation `engine_ref` names, with zero user text and zero tools, never added to
    /// that conversation (a forked or side request), so the provider keeps its cache warm. The
    /// host calls it only between turns, for a subscription sign-in with the 1-hour cache. A
    /// driver must never start a turn, run a tool or change the conversation's history for it.
    /// Default `EngineError::Unsupported` (the host then stops the window as
    /// `engine_unsupported`).
    async fn cache_keepwarm_ping(
        &self,
        engine_ref: &goat2_contracts::EngineRef,
    ) -> Result<CacheKeepwarmUsage, EngineError> {
        let _ = engine_ref;
        Err(EngineError::Unsupported("cache keepwarm ping".into()))
    }
    /// B-13 expiry compaction: compacts the stored conversation `engine_ref` names once, outside
    /// any turn and without a message in the thread, before its 1-hour cache expires. Called only
    /// between turns. Default `EngineError::Unsupported`.
    async fn cache_expiry_compact(
        &self,
        engine_ref: &goat2_contracts::EngineRef,
    ) -> Result<(), EngineError> {
        let _ = engine_ref;
        Err(EngineError::Unsupported("cache expiry compaction".into()))
    }
    /// Whether [Self::start_gated] passes the session's instructions through its gate. Default
    /// false: the gate would be ignored (fails open), so the host passes none and relies on its
    /// own check before the call. A driver flips this only together with its override.
    fn send_gate_support(&self) -> bool {
        false
    }
    /// [Self::start] for a session whose instructions carry GOAT memory: the driver passes the
    /// write of those instructions (launch arguments, `thread/start`, `session/new`, ...)
    /// through `gate` ([SendGate]). The default ignores the gate (a driver that has not adopted it
    /// relies on the host's own check before the call).
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let _ = gate;
        self.start(spec).await
    }
    /// Fork a native thread without starting a session or sending input. `Unsupported` guarantees
    /// no native thread was created and no turn or input was sent, so fallback is safe. Every
    /// other error may leave the outcome uncertain.
    async fn fork(&self, spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
        let _ = spec;
        Err(EngineError::Unsupported("fork".into()))
    }
    /// Remove one session from the engine's own store, unless it holds a turn GOAT did not start.
    /// The host stopped the session first. An error leaves the outcome open, and the call can be
    /// repeated.
    async fn remove_session(
        &self,
        removal: crate::SessionRemoval,
    ) -> Result<crate::SessionRemoved, EngineError> {
        let _ = removal;
        Ok(crate::SessionRemoved::Unsupported)
    }
    /// Prepare the interactive CLI for an already-owned native session, without starting it.
    /// `engine` is the thread's engine settings, so the CLI resumes with the configuration GOAT's
    /// engine runs with. May touch the file system (an instance home): call it off the runtime.
    fn terminal_resume(
        &self,
        _target: &ProviderTarget,
        _session: &EngineRef,
        _engine: &EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        Err(EngineError::Unsupported("terminal_resume".into()))
    }
    /// v1 capability flags for this driver kind; the host chooses steer vs interrupt-restart and
    /// whether to call [EngineSession::set_config] from them.
    fn capabilities(&self) -> ProviderCapabilities;
    /// Whether the provider instance the probe belongs to supports the interaction-mode control. One
    /// factory can serve several instances whose agents differ. A factory that wraps another one has to
    /// forward it.
    fn supports_plan_mode(&self, _instance_id: &str, _probe: &ProviderProbeResult) -> bool {
        false
    }
    /// Every approval this driver raises for a GOAT tool names its target tool (server, tool, call
    /// id) from sources the driver checked against each other, or is refused; an approval no source
    /// routes to an MCP tool at all shows no tool and is never a screen approval. So the host may
    /// let its sessions run screen cells.
    ///
    /// The host queries this trait method directly (rather than maintaining a hardcoded driver
    /// allowlist) across all engines (Codex, Claude, ACP including Antigravity/Grok/fx/registry,
    /// Pi/OmO, OpenCode and Muse). Defaults to `false` (fail-closed) for unknown or
    /// third-party factories until they enforce verified, scrubbed screen approval identity
    /// (P2-B, docs/gaps/acp-screen-identity.md). A factory that serves several agents must answer
    /// for the agent it starts (e.g. the ACP factory is built per agent flavor; helper factories
    /// answer per `EngineDriver`). Read once per start: a running session keeps its token.
    fn screen_approval_identity(&self) -> bool {
        false
    }
    /// Whether this driver can start sessions of `target` behind the Vault fence ([crate::vault_fence]). The host asks
    /// before each start and sends [SessionSpec::vault_fence] only after `Supported`. A factory that wraps another one
    /// has to forward it. May read the account's files, so call it off the runtime.
    fn vault_fence_support(
        &self,
        target: &ProviderTarget,
    ) -> crate::vault_fence::VaultFenceSupport {
        let _ = target;
        crate::vault_fence::VaultFenceSupport::default()
    }
    /// Every folder and file the account's program reads its settings from, before anything starts. A session without the
    /// Vault fence needs all of them unchanged, because settings can name commands. Makes no folder and starts nothing. Reads
    /// files, so call it off the runtime.
    ///
    /// An error is a reason for a person, as a clause without a path. Then the account does not start without the fence. That
    /// is the default as well, for a driver that nobody has looked at.
    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<crate::vault_fence::AccountFiles, String> {
        let _ = target;
        Err(crate::vault_fence::FILES_UNKNOWN.into())
    }
    /// The program that a check of `target` starts first. None when it starts none, or when the driver cannot say. Starts nothing.
    async fn checked_program(&self, target: &ProviderTarget) -> Option<PathBuf> {
        let _ = target;
        None
    }
    /// Install, version, sign-in state and models, without starting a session. The host probes
    /// every registered provider through this, without knowing the driver crate.
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Err(EngineError::Unsupported("probe".into()))
    }
    /// [Self::probe] for one provider instance (its launch settings and home: a second
    /// account's sign-in state differs from the first). The host probes every instance through
    /// this, the default one included. Default: [Self::probe].
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = target;
        self.probe().await
    }
    /// Discover cwd-specific inventories. Unsupported drivers retain machine inventories.
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        let _ = (target, cwd);
        Err(EngineError::Unsupported("probe_workspace".into()))
    }
    /// [Self::probe_instance] with what the person asked of this check ([ProbeOptions]). The
    /// host probes through this, so a driver that honours an option overrides it; one without
    /// such a need keeps the default, which ignores the options and calls
    /// [Self::probe_instance].
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = options;
        self.probe_instance(target).await
    }

    /// [Self::probe_instance_with] plus an optional usage-limits update ([ProbeUsageUpdate]).
    /// Strictly additive: the default delegates to [Self::probe_instance_with] and reports
    /// [ProbeUsageUpdate::Unchanged], so existing drivers keep working unchanged.
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let probe = self.probe_instance_with(target, options).await?;
        Ok(ProbeOutcome {
            probe,
            usage: ProbeUsageUpdate::Unchanged,
        })
    }

    /// The model endpoint this instance routes through when it is not the provider's own service
    /// (a local model proxy or a gateway): the base URL the last probe of `target` read, or None
    /// when it uses the provider's default route, has not been probed, or the driver cannot tell.
    /// The host checks that the endpoint answers and reports it as route health (P1 backlog
    /// 2026-12-03: a worker's model proxy did not come back after a reboot while the provider
    /// still looked ready). Default: None.
    fn model_route(&self, target: &ProviderTarget) -> Option<String> {
        let _ = target;
        None
    }

    /// One-shot structured text generation with a provider instance (v1 `ProviderInstance
    /// .textGeneration`, apps/server/src/textGeneration/*): the model answers `request.prompt` with
    /// one JSON value matching `request.output_schema`, outside any thread and without tools that
    /// act. The host uses it for thread titles (P5-T). A driver without it answers
    /// [EngineError::Unsupported].
    ///
    /// Rules for every driver:
    /// - The driver returns the parsed JSON value. The host validates it against
    ///   `output_schema` before using it (v1 decodes with the schema); a driver that also
    ///   validates may say so, but the host never relies on it.
    /// - An error never quotes the prompt, the model's raw output or `cwd`: it is fixed text;
    ///   provider stderr (which can echo the prompt) goes, scrubbed, only to the host's local
    ///   diagnostics log, which the error may name by id.
    /// - Dropping the returned future ends the work: the provider process (group) is killed and
    ///   any temporary files are removed.
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let _ = (target, request);
        Err(EngineError::Unsupported("generate_text".into()))
    }

    /// What [Self::generate_text] for `target` can reach, derived from the launch the driver
    /// would make now (GOAT Artifacts P3 `IsolatedTextCompletion`). An artifact's AI bridge runs
    /// only on a driver that answers `Some` with no tools, no MCP servers, no file or shell access
    /// and no hooks, in a private empty working directory ([TextCompletionIsolation::is_tool_free]).
    /// Default `None`: the driver proves nothing, so the bridge refuses it.
    fn text_completion_isolation(
        &self,
        target: &ProviderTarget,
    ) -> Option<TextCompletionIsolation> {
        let _ = target;
        None
    }

    /// [Self::generate_text] for the Artifacts AI bridge (P3): the driver derives
    /// [TextCompletionIsolation] again from the exact launch it is about to make and refuses with
    /// [EngineError::Unsupported], before starting anything, when that launch is not tool-free (so a
    /// proof given at admission cannot go stale before the call). Default: unsupported.
    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let _ = (target, request);
        Err(EngineError::Unsupported("generate_text_isolated".into()))
    }

    /// Redeem one earned reset of the instance's plan limits. This spends something of the
    /// person's account, so it runs only on their explicit request, and a driver checks the
    /// signed-in account ([ConsumeResetCreditRequest::expected_account_id]) before it sends
    /// anything. Unsupported means nothing was sent or the provider does not know the call. Any
    /// other error leaves the outcome open: the caller repeats it with the same key.
    async fn consume_reset_credit(
        &self,
        target: &ProviderTarget,
        req: ConsumeResetCreditRequest,
    ) -> Result<ConsumeResetCreditOutcome, EngineError> {
        let _ = (target, req);
        Err(EngineError::Unsupported("consume_reset_credit".into()))
    }

    /// Whether this driver enforces a strictly isolated MCP-only sandbox session via
    /// [Self::start_strict_mcp_session]: zero built-in shell/fs/read/web/subagent tools,
    /// zero user/global MCP servers, zero `launchArgs` permission escalation, and pre-approval
    /// restricted exclusively to `allowed_goat_mcp_tools` on `spec.mcp`. Defaults to `false`
    /// (fail-closed).
    fn supports_strict_mcp_session(&self) -> bool {
        false
    }

    /// Whether this driver loads only the skills a session's [crate::SkillScope] allows (B-14):
    /// it reads the skills its engine would load and starts the session with the others off,
    /// and refuses to start when it cannot prove that. Defaults to `false` (fail-closed: the
    /// host refuses a bot's work with narrowed skills on such a driver).
    fn enforces_skill_scope(&self) -> bool {
        false
    }

    /// Starts a strictly isolated MCP-only session exposing ONLY `allowed_goat_mcp_tools` on
    /// `spec.mcp` (used by background Agentic Dreaming). Drivers that do not enforce strict
    /// MCP-only isolation fail closed with [EngineError::Unsupported].
    async fn start_strict_mcp_session(
        &self,
        spec: SessionSpec,
        allowed_goat_mcp_tools: Vec<String>,
    ) -> Result<EngineHandle, EngineError> {
        let _ = (spec, allowed_goat_mcp_tools);
        Err(EngineError::Unsupported("strict_mcp_session".into()))
    }

    /// B-08: whether this driver runs a bot API confined session through
    /// [Self::start_bot_api_confined]. Defaults to `false` (fail-closed): the host then refuses the
    /// external API turn (`403 engine_confinement_unsupported`) before anything starts.
    fn supports_bot_api_confinement(&self) -> bool {
        false
    }

    /// B-08: starts (or resumes, when `spec.resume` is set) the session of a thread fenced
    /// with `ExecutionFence::BotApiConfined`. Contract for every driver that answers
    /// [Self::supports_bot_api_confinement] with `true`:
    /// - zero tools: no built-in shell, file, patch, web, browser or image tools, no native
    ///   subagents, no hooks, no plugins or connectors, no skills;
    /// - zero MCP servers: not GOAT's own servers, not `spec.external_mcp_servers`, not the
    ///   person's user or global servers;
    /// - approval-required whatever `spec.engine.runtime_mode` says, and every approval, permission,
    ///   elicitation or tool request the provider still raises is declined by the driver itself;
    /// - the working directory is `spec.engine.cwd` (the host passes an empty scratch folder).
    ///
    /// A driver that cannot prove all of this for the launch it is about to make answers
    /// [EngineError::Unsupported] before starting anything.
    async fn start_bot_api_confined(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        let _ = spec;
        Err(EngineError::Unsupported("bot_api_confined".into()))
    }

    // Provider sign-in and install (v1 providerAuth.* / providerInstall.*, provider wire). The
    // driver owns the provider-specific steps; the host routes commands, shows the latest state
    // on the provider entry and re-probes after a success. Stream rule for every flow: the
    // returned value is the state at start; every later phase change goes on `updates`; the
    // driver drops the sender after a terminal phase (succeeded, failed, cancelled). The host
    // never invents phases, except that a success it still checks for a second entry of one account
    // shows as verifying, and drops a flow on restart (v1 marks it failed). An
    // `authorizationUrl` stays in host memory and on the providers frame, never in a log.

    /// v1 provider setup flags: whether GOAT can sign in to or install this provider.
    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }
    /// The sign-in methods the provider offers for this instance.
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        let _ = target;
        Err(EngineError::Unsupported("auth_methods".into()))
    }
    /// Start a sign-in. Every state returned or sent carries `target.instance_id`. Each start
    /// returns a new `flow_id`: the host tells flows apart by it (an older flow's late update
    /// never touches the new one), and `auth_respond` answers must carry the same id.
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, method_id, updates);
        Err(EngineError::Unsupported("auth_start".into()))
    }
    /// Answer what a running sign-in flow waits for (v1 `provider.auth.respond`): the
    /// `ProviderAuthInteraction` with id `interaction_id` on flow `flow_id`, e.g. an API key
    /// for `Credentials`. Stream rule as for [Self::auth_start]: the returned value is the state
    /// after the answer; later phases go on the flow's `updates` from its start. A kind the
    /// driver does not use is refused with `Unsupported`.
    ///
    /// Credential values and terminal data are secrets: the host passes them straight through
    /// and drops them; a driver never logs them, stores them outside the provider's own
    /// credential store, or echoes them in a state, event or error.
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id, interaction_id, response);
        Err(EngineError::Unsupported("auth_respond".into()))
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id);
        Err(EngineError::Unsupported("auth_cancel".into()))
    }
    /// Finish a browser sign-in of flow `flow_id` whose interaction `accepts_callback` with the
    /// address the browser was sent back to (v1 `provider.auth.complete`). The address carries the
    /// sign-in code: a secret, as for [Self::auth_respond]. Stream rule as for [Self::auth_respond].
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id, callback_url);
        Err(EngineError::Unsupported("auth_complete".into()))
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let _ = target;
        Err(EngineError::Unsupported("auth_logout".into()))
    }
    /// The folder that alone decides which sign-in `target` uses, so that signing out there cannot
    /// sign out an instance whose folder is another one. None when the sign-in may be shared or its
    /// place is not known (a system credential store, a launch environment that names another home
    /// or a token): the host then never signs the instance out by itself.
    fn credential_home(&self, target: &ProviderTarget) -> Option<std::path::PathBuf> {
        let _ = target;
        None
    }
    /// Install or update the provider. Each start returns a new `operation_id`, which the host
    /// uses to tell operations apart (per driver: `ProviderInstallState.driver` is this
    /// factory's kind).
    async fn install_start(
        &self,
        launch: Option<&LaunchSpec>,
        updates: mpsc::UnboundedSender<ProviderInstallState>,
    ) -> Result<ProviderInstallState, EngineError> {
        let _ = (launch, updates);
        Err(EngineError::Unsupported("install_start".into()))
    }
    async fn install_cancel(
        &self,
        operation_id: &str,
    ) -> Result<ProviderInstallState, EngineError> {
        let _ = operation_id;
        Err(EngineError::Unsupported("install_cancel".into()))
    }
    /// Resolved canonical Codex config-home directory for `target` (shared across AuthOverlay
    /// instances whose `config.toml` symlinks to the shared home). Returns `None` for non-Codex
    /// drivers.
    fn codex_config_home(&self, _target: &ProviderTarget) -> Option<std::path::PathBuf> {
        None
    }
    /// List discovered Codex lifecycle hooks for `target` and `cwds` without exposing raw hook
    /// keys or private provider-home paths.
    async fn list_codex_hooks(
        &self,
        target: &ProviderTarget,
        cwds: &[String],
    ) -> Result<goat2_contracts::CodexHooksResult, EngineError> {
        let _ = (target, cwds);
        Err(EngineError::Unsupported("codex_hooks".into()))
    }
    /// Atomically verify and apply Codex hook trust/enablement updates for `target` and `cwds`.
    /// On `CodexHooksStatus::Ok`, advances the config-home hook generation so idle sessions
    /// sharing that `config.toml` report [`ProgramStatus::Stale`].
    async fn update_codex_hooks(
        &self,
        target: &ProviderTarget,
        cwds: &[String],
        updates: &[goat2_contracts::CodexHookStateUpdate],
    ) -> Result<goat2_contracts::CodexHooksResult, EngineError> {
        let _ = (target, cwds, updates);
        Err(EngineError::Unsupported("codex_hooks".into()))
    }
}
