//! [AcpEngineFactory]: its builder and probe helpers, and the [EngineFactory] impl.

use super::*;

impl AcpEngineFactory {
    pub fn new(flavor: Arc<dyn AcpFlavor>) -> Self {
        Self {
            flavor,
            resolver: None,
            tool_output_sink: None,
            threads_dir: None,
            timeouts: AcpTimeouts::default(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            mcp_bridge: McpBridgeCommand::locate(),
            probe: false,
            suppress_instance_notifications: false,
            text_generation: false,
            disposable: None,
            probe_config: Arc::default(),
            deferred_finalize: DEFERRED_FINALIZE_DEBOUNCE,
            background_command_hold: BACKGROUND_COMMAND_HOLD,
            idle_turn_settlement: None,
            transcript_settlement: None,
            subagent_idle_watch: None,
            advertisement_graces: (
                crate::probe::MODEL_ADVERTISEMENT_GRACE,
                crate::probe::COMMAND_ADVERTISEMENT_GRACE,
            ),
            url_auth: None,
            sign_in: None,
            write_hook: None,
            fork: None,
            fork_advertised: Arc::default(),
            turn_fork_advertised: Arc::default(),
            fork_points: Arc::default(),
            idle_reclaimed: Arc::default(),
            held_requests: Arc::default(),
            desktop_control: None,
            strict_mcp_only_tools: None,
        }
    }

    /// Call `hook` with every line right after it was written and flushed to the agent (tests).
    pub fn with_write_hook(mut self, hook: WriteHook) -> Self {
        self.write_hook = Some(hook);
        self
    }

    /// Return a clone whose disposable sessions keep eager sign-in (`probe = false`) while
    /// suppressing per-step instance notifications (e.g. `catalog_check` notifies once at the end).
    pub(crate) fn suppressing_instance_notifications(&self) -> Self {
        let mut copy = self.clone();
        copy.suppress_instance_notifications = true;
        copy
    }

    /// Run `run` right after `initialize` (v1 provider-acp-registry auth.ts: the sign-in runtime).
    pub fn with_sign_in(mut self, run: Arc<crate::sign_in::SignInRun>) -> Self {
        self.sign_in = Some(run);
        self
    }

    /// Probes hand an agent's URL sign-in to `handler` and answer the agent with its consent
    /// (v1 probe.ts:466-487). Sessions keep their own sign-in path.
    pub fn with_url_auth(mut self, handler: UrlAuthHandler) -> Self {
        self.url_auth = Some(handler);
        self
    }

    /// Use this debounce instead of [DEFERRED_FINALIZE_DEBOUNCE] (tests).
    pub fn with_deferred_finalize(mut self, debounce: Duration) -> Self {
        self.deferred_finalize = debounce;
        self
    }

    /// Use this hold instead of [BACKGROUND_COMMAND_HOLD] (tests).
    pub fn with_background_command_hold(mut self, hold: Duration) -> Self {
        self.background_command_hold = hold;
        self
    }

    /// Keep a journal of each session's open requests in `dir`, so a request the agent repeats after a
    /// host restart keeps its key. Clones of this factory share it.
    pub fn with_request_journals(self, dir: PathBuf) -> Self {
        self.held_requests.keep_journals_in(dir);
        self
    }

    /// Ask `probe` whether GOAT controls this desktop before the agent's own computer use is approved
    /// ([AcpFlavor::computer_use_arbitration]).
    pub fn with_desktop_control_probe(
        mut self,
        probe: crate::computer_use::DesktopControlProbe,
    ) -> Self {
        self.desktop_control = Some(probe);
        self
    }

    /// Override [AcpFlavor::idle_turn_settlement] (tests).
    pub fn with_idle_turn_settlement(mut self, policy: Option<IdleTurnSettlement>) -> Self {
        self.idle_turn_settlement = Some(policy);
        self
    }

    /// Override [AcpFlavor::transcript_settlement] (tests).
    pub fn with_transcript_settlement(
        mut self,
        policy: Option<TranscriptSettlementPolicy>,
    ) -> Self {
        self.transcript_settlement = Some(policy);
        self
    }

    /// Override [AcpFlavor::subagent_idle_watch] (tests).
    pub fn with_subagent_idle_watch(mut self, policy: Option<SubagentIdleWatch>) -> Self {
        self.subagent_idle_watch = Some(policy);
        self
    }

    /// Use these advertisement waits instead of v1's (tests: a wait far longer than the probe
    /// deadline shows the deadline bounds it, round 7 part 8a.3).
    pub fn with_advertisement_graces(mut self, models: Duration, commands: Duration) -> Self {
        self.advertisement_graces = (models, commands);
        self
    }

    /// The factory for provider probes (see [crate::probe]): session setup that answers
    /// "authentication required" fails instead of signing in.
    pub fn for_probe(mut self) -> Self {
        self.probe = true;
        self
    }

    /// Ephemeral read-only text generation (see [crate::text_generation]): never triggers
    /// interactive sign-in and immediately denies all permission, elicitation, and client tool
    /// requests.
    pub(crate) fn for_text_generation(mut self) -> Self {
        self.probe = true;
        self.text_generation = true;
        self
    }

    /// The session it starts is made for one answer: it is recorded as `owner`'s as soon as it has an
    /// id ([AcpFlavor::disposable_session_opened]).
    pub(crate) fn for_disposable(mut self, owner: &crate::disposable::DisposableOwner) -> Self {
        self.disposable = Some(owner.clone());
        self
    }

    /// Use this bridge command instead of [McpBridgeCommand::locate].
    pub fn with_mcp_bridge(mut self, bridge: McpBridgeCommand) -> Self {
        self.mcp_bridge = Some(bridge);
        self
    }

    /// No stdio bridge: agents that need it fail to start (tests of the fail-closed path).
    pub fn without_mcp_bridge(mut self) -> Self {
        self.mcp_bridge = None;
        self
    }

    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Where a session keeps the whole output of a command whose answer to the agent was cut.
    pub fn with_tool_output_sink(
        mut self,
        sink: goat2_engine_api::output_cap::ToolOutputSink,
    ) -> Self {
        self.tool_output_sink = Some(sink);
        self
    }

    /// Where the host keeps its thread folders (`threads/<id>`).
    pub fn with_threads_dir(mut self, dir: PathBuf) -> Self {
        self.threads_dir = Some(dir);
        self
    }

    pub fn with_timeouts(mut self, timeouts: AcpTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub fn flavor(&self) -> &Arc<dyn AcpFlavor> {
        &self.flavor
    }

    /// This factory as `target` runs it: the flavor's [AcpFlavor::with_target] (private home,
    /// per-instance credentials, Antigravity auth config), else this factory unchanged. Sessions
    /// and probes both go through it.
    pub fn for_target(
        &self,
        target: Option<&goat2_engine_api::ProviderTarget>,
    ) -> Result<std::borrow::Cow<'_, Self>, EngineError> {
        let Some(target) = target else {
            return Ok(std::borrow::Cow::Borrowed(self));
        };
        Ok(match self.flavor.with_target(target)? {
            Some(flavor) => {
                let mut factory = self.clone();
                factory.flavor = flavor;
                std::borrow::Cow::Owned(factory)
            }
            None => std::borrow::Cow::Borrowed(self),
        })
    }
}

#[async_trait]
impl EngineFactory for AcpEngineFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: the session's instructions go through `gate` wherever they are written (see
    /// [AcpEngineFactory::start_inner_gated]); the session keeps the gate for its first prompt
    /// and for a restart after a sign-in.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let factory = self.for_target(spec.instance.as_ref())?;
        let max_retries = if factory.probe || factory.sign_in.is_some() {
            0
        } else {
            factory.flavor.transient_open_retries()
        };
        let mut attempt = 0;
        loop {
            match factory.start_inner_gated(spec.clone(), gate.clone()).await {
                Ok(started) => {
                    return Ok(EngineHandle {
                        session: Box::new(started.session),
                        events: started.events,
                        engine_ref: started.engine_ref,
                    });
                }
                Err(failure) => {
                    // A refusal wrote nothing and is never retried here.
                    if is_refusal(&failure.error) {
                        return Err(failure.error);
                    }
                    let links = signin_links(failure.events);
                    if !links.is_empty()
                        && !factory.probe
                        && factory.strict_mcp_only_tools.is_none()
                    {
                        return Ok(SigninPending::handle(
                            factory.into_owned(),
                            spec,
                            gate,
                            failure.error,
                            links,
                        ));
                    }
                    if failure.retryable && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                    return Err(failure.error);
                }
            }
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut caps = self.flavor.capabilities();
        // Native fork only once this agent advertised one it can reopen (src/engine/fork.rs), and
        // a fork from a turn only once it also forks at its step messages: the turn's last
        // message names the turn to the agent.
        if self.fork_advertised.load(Ordering::SeqCst) {
            caps.threads.can_fork_thread = true;
        }
        if self.turn_fork_advertised.load(Ordering::SeqCst) {
            crate::capabilities::offer_turn_fork(&mut caps);
        }
        caps
    }

    /// session/fork on a short-lived agent of the target instance (src/engine/fork.rs).
    async fn fork(
        &self,
        spec: goat2_engine_api::NativeForkSpec,
    ) -> Result<goat2_contracts::EngineRef, EngineError> {
        self.fork_native(spec).await
    }

    async fn remove_session(
        &self,
        removal: goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        let flavor = self.for_target(Some(&removal.target))?.flavor.clone();
        tokio::task::spawn_blocking(move || flavor.remove_session(&removal))
            .await
            .map_err(|e| EngineError::Transport(format!("removing the session: {e}")))?
    }

    fn screen_approval_identity(&self) -> bool {
        self.flavor.screen_approval_identity()
    }

    fn supports_strict_mcp_session(&self) -> bool {
        self.flavor.supports_strict_mcp_session()
    }

    async fn start_strict_mcp_session(
        &self,
        mut spec: SessionSpec,
        allowed_goat_mcp_tools: Vec<String>,
    ) -> Result<EngineHandle, EngineError> {
        if !self.flavor.supports_strict_mcp_session() {
            return Err(EngineError::Unsupported(
                "strict_mcp_session not supported by this ACP flavor".into(),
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
        let mut strict_factory = self.clone();
        strict_factory.suppress_instance_notifications = true;
        strict_factory.strict_mcp_only_tools = Some(allowed_goat_mcp_tools);
        strict_factory.start_gated(spec, None).await
    }

    /// The flavor's interactive CLI ([AcpFlavor::terminal_resume]) with the instance's launch
    /// program and environment (crate::terminal).
    fn terminal_resume(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        session: &goat2_contracts::EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        let factory = self.for_target(Some(target))?;
        crate::terminal::launch(factory.flavor.as_ref(), target, session, engine)
    }

    async fn checked_program(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Option<std::path::PathBuf> {
        crate::probe::checked_program(self, target)
    }

    /// v1's status check for the flavor's driver kind (see [crate::probe::probe_provider]): Grok
    /// and fx read their CLIs, Antigravity resolves its runtime without starting it, registry
    /// agents open a probe session. Failures are reported in the result, as v1 snapshots do.
    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe_provider(self).await)
    }

    /// [Self::probe] for one instance: its launch settings apply over the factory's probe launch
    /// as `SessionSpec.launch` applies to sessions, and its home goes through
    /// [AcpEngineFactory::for_target] as a session's does (see [crate::probe::probe_instance]).
    async fn probe_instance(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        crate::probe::probe_instance(self, target).await
    }

    /// [Self::probe_instance] with the probe's options: a refresh with
    /// `refresh_models` makes Antigravity check its model catalog again (see
    /// [crate::probe::probe_instance_with]).
    async fn probe_instance_with(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        crate::probe::probe_instance_with(self, target, options).await
    }

    async fn probe_instance_full(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        crate::probe::probe_instance_full(self, target, options).await
    }

    /// The flavor's `$` skills for `cwd` ([AcpFlavor::workspace_skills], e.g. fx's v1
    /// `discoverFxSkills`), read off the runtime. A flavor without workspace discovery answers
    /// `Unsupported`, so the host keeps the machine inventory. Slash commands stay the machine's.
    async fn probe_workspace(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        cwd: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        let flavor = self.for_target(Some(target))?.flavor.clone();
        let target = target.clone();
        let cwd = std::path::PathBuf::from(cwd);
        let skills = tokio::task::spawn_blocking(move || flavor.workspace_skills(&target, &cwd))
            .await
            .map_err(|error| {
                EngineError::Unavailable(format!("workspace skill discovery: {error}"))
            })?
            .ok_or_else(|| EngineError::Unsupported("probe_workspace".into()))?;
        Ok(goat2_engine_api::WorkspaceProbeResult {
            slash_commands: None,
            slash_commands_pending: false,
            skills: Some(skills),
            checked_at: crate::probe::checked_at_now(),
        })
    }

    async fn generate_text(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        crate::text_generation::generate(self, target, request).await
    }

    /// Antigravity and Grok sign in from provider settings (v1 `makeAntigravityAuth`,
    /// `makeGrokAuth`); other flavors keep the trait's refusal.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::setup();
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::setup();
        }
        goat2_contracts::ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::methods_for_target(self, target);
        }
        if self.flavor.grok_auth().is_some() {
            return Ok(crate::agents::grok_sign_in::methods());
        }
        Err(EngineError::Unsupported("auth_methods".into()))
    }

    async fn auth_start(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::start(self, target, updates);
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::start(self, target, method_id, updates);
        }
        Err(EngineError::Unsupported("auth_start".into()))
    }

    async fn auth_respond(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::respond(
                self,
                target,
                flow_id,
                interaction_id,
                response,
            );
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::respond(
                self,
                target,
                flow_id,
                interaction_id,
                response,
            );
        }
        Err(EngineError::Unsupported("auth_respond".into()))
    }

    async fn auth_complete(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::complete(self, target, flow_id, callback_url)
                .await;
        }
        Err(EngineError::Unsupported("auth_complete".into()))
    }

    async fn auth_cancel(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::cancel(self, target, flow_id);
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::cancel(self, target, flow_id);
        }
        Err(EngineError::Unsupported("auth_cancel".into()))
    }

    async fn auth_logout(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::logout(self, target).await;
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::logout(self, target);
        }
        Err(EngineError::Unsupported("auth_logout".into()))
    }
}
